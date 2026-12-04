//! File reads, saves and stats over one SFTP session, following the local
//! steps of `file` where SFTP v3 allows it.

use std::collections::VecDeque;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};

use querion_core::Rope;
use querion_editor::Encoding;
use querion_editor::hex::HEX_LIMIT;
use querion_remote::{Attrs, Entry, OpenFlags, Reply, Request, Status, StatusCode};

use super::client::{Session, Ticket, bytes, unexpected};
use crate::file::{self, BOM, Loaded, ReadAs, SaveError, Stamp};

const TEMP_TRIES: u32 = 100;

fn not_regular() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

fn attrs_of(reply: Reply) -> io::Result<Attrs> {
    match reply {
        Reply::Attrs(attrs) => Ok(attrs),
        other => Err(unexpected(other)),
    }
}

/// `stat` of `path`, symlinks followed.
pub(crate) fn stat(session: &Session, path: &Path) -> io::Result<Attrs> {
    attrs_of(session.call(&Request::Stat { path: bytes(path) })?)
}

/// `stat` of every path, pipelined, in order.
pub(crate) fn stat_many(session: &Session, paths: &[PathBuf]) -> Vec<io::Result<Attrs>> {
    let tickets: Vec<io::Result<Ticket>> = paths
        .iter()
        .map(|path| session.send(&Request::Stat { path: bytes(path) }))
        .collect();
    tickets
        .into_iter()
        .map(|ticket| attrs_of(ticket?.wait()?))
        .collect()
}

fn handle_of(reply: Reply) -> io::Result<Vec<u8>> {
    match reply {
        Reply::Handle(handle) => Ok(handle),
        other => Err(unexpected(other)),
    }
}

fn open(session: &Session, path: &Path, flags: OpenFlags, attrs: Attrs) -> io::Result<Vec<u8>> {
    handle_of(session.call(&Request::Open {
        path: bytes(path),
        flags,
        attrs,
    })?)
}

fn close(session: &Session, handle: Vec<u8>) -> io::Result<()> {
    session.send(&Request::Close { handle })?.ok()
}

/// The whole content of the open `handle`, read with up to `IN_FLIGHT`
/// pipelined reads; short reads are read again from where they ended.
fn read_all(session: &Session, handle: &[u8], size: u64) -> io::Result<Vec<u8>> {
    let chunk = u64::from(session.read_size);
    let mut data = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    let mut queue: VecDeque<(u64, Ticket)> = VecDeque::new();
    let mut next = 0;
    let mut eof = false;
    let request = |offset: u64| Request::Read {
        handle: handle.to_vec(),
        offset,
        len: session.read_size,
    };
    loop {
        while !eof && queue.len() < super::client::IN_FLIGHT && (next < size || queue.is_empty()) {
            queue.push_back((next, session.send(&request(next))?));
            next += chunk;
        }
        let Some((offset, ticket)) = queue.pop_front() else {
            return Ok(data);
        };
        match ticket.wait()? {
            Reply::Data(bytes) => {
                if offset != data.len() as u64 {
                    continue;
                }
                let got = bytes.len() as u64;
                data.extend_from_slice(&bytes);
                if got < chunk {
                    for (_, ticket) in queue.drain(..) {
                        ticket.wait().ok();
                    }
                    next = data.len() as u64;
                }
            }
            Reply::Status(Status {
                code: StatusCode::Eof,
                ..
            }) => {
                if offset <= data.len() as u64 {
                    eof = true;
                }
            }
            other => {
                for (_, ticket) in queue.drain(..) {
                    ticket.wait().ok();
                }
                return Err(unexpected(other));
            }
        }
    }
}

/// The bytes of the regular file at `path` and its attributes.
pub(crate) fn read_bytes(session: &Session, path: &Path) -> io::Result<(Vec<u8>, Attrs)> {
    if !stat(session, path)?.is_regular() {
        return Err(not_regular());
    }
    let handle = open(session, path, OpenFlags::READ, Attrs::default())?;
    let result = attrs_of(session.call(&Request::Fstat {
        handle: handle.clone(),
    })?)
    .and_then(|attrs| {
        if !attrs.is_regular() {
            return Err(not_regular());
        }
        let bytes = read_all(session, &handle, attrs.size.unwrap_or(0))?;
        Ok((bytes, attrs))
    });
    close(session, handle).ok();
    result
}

/// Reads a regular file whole and decodes it as `file::read` does; no
/// stale temps are looked for.
pub(crate) fn read(session: &Session, path: &Path, read_as: ReadAs) -> io::Result<Loaded> {
    let (bytes, attrs) = read_bytes(session, path)?;
    let len = bytes.len() as u64;
    let (text, too_large) = file::decode(Cursor::new(bytes), len, read_as, HEX_LIMIT)?;
    Ok(Loaded {
        file: text,
        stamp: Stamp::of_attrs(&attrs),
        stale: Vec::new(),
        too_large,
    })
}

/// The entries of the directory at `path`, without `.` and `..`.
pub(crate) fn read_dir(session: &Session, path: &Path) -> io::Result<Vec<Entry>> {
    let handle = handle_of(session.call(&Request::Opendir { path: bytes(path) })?)?;
    let mut entries = Vec::new();
    let result = loop {
        match session.call(&Request::Readdir {
            handle: handle.clone(),
        }) {
            Ok(Reply::Name(names)) => entries.extend(
                names
                    .into_iter()
                    .filter(|entry| entry.name != b"." && entry.name != b".."),
            ),
            Ok(Reply::Status(Status {
                code: StatusCode::Eof,
                ..
            })) => break Ok(entries),
            Ok(other) => break Err(unexpected(other)),
            Err(err) => break Err(err),
        }
    };
    close(session, handle).ok();
    result
}

/// The nearest of `dir` and its ancestors holding `.git`, else `dir`;
/// the stats are pipelined.
pub(crate) fn project_root(session: &Session, dir: &Path) -> PathBuf {
    let ancestors: Vec<&Path> = dir.ancestors().collect();
    let gits: Vec<PathBuf> = ancestors.iter().map(|a| a.join(".git")).collect();
    let found = stat_many(session, &gits);
    ancestors
        .iter()
        .zip(found)
        .find(|(_, found)| found.is_ok())
        .map_or_else(|| dir.to_path_buf(), |(ancestor, _)| ancestor.to_path_buf())
}

fn missing(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound
}

/// The canonical path of the file, or of its directory joined with its
/// name when it does not exist yet.
fn resolve(session: &Session, path: &Path) -> io::Result<PathBuf> {
    match session.realpath(path) {
        Ok(real) if stat(session, &real).is_ok() => Ok(real),
        Ok(_) => resolve_new(session, path),
        Err(err) if missing(&err) => resolve_new(session, path),
        Err(err) => Err(err),
    }
}

fn resolve_new(session: &Session, path: &Path) -> io::Result<PathBuf> {
    if session
        .call(&Request::Lstat { path: bytes(path) })
        .is_ok_and(|reply| matches!(reply, Reply::Attrs(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the symbolic link points to no file",
        ));
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let parent = path.parent().unwrap_or_else(|| Path::new("/"));
    Ok(session.realpath(parent)?.join(name))
}

/// As `file::save` over SFTP: `expected` `None` means no file; `force`
/// writes whatever is there.
pub(crate) fn save(
    session: &Session,
    path: &Path,
    (text, encoding): (&Rope, Encoding),
    expected: Option<Stamp>,
    force: bool,
) -> Result<Stamp, SaveError> {
    let target = resolve(session, path)?;
    let current = match stat(session, &target) {
        Ok(attrs) => Some(attrs),
        Err(err) if missing(&err) => None,
        Err(err) => return Err(err.into()),
    };
    if !force && current.as_ref().map(Stamp::of_attrs) != expected {
        return Err(SaveError::Changed);
    }
    let Some(attrs) = current else {
        return Ok(replace(session, &target, text, encoding, None)?);
    };
    if !attrs.is_regular() {
        return Err(not_regular().into());
    }
    if !session.extensions.posix_rename {
        return Ok(in_place(session, &target, text, encoding)?);
    }
    match replace(session, &target, text, encoding, Some(&attrs)) {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            Ok(in_place(session, &target, text, encoding)?)
        }
        result => Ok(result?),
    }
}

/// Temp file and rename over `target`; `attrs` are the old file's.
fn replace(
    session: &Session,
    target: &Path,
    text: &Rope,
    encoding: Encoding,
    attrs: Option<&Attrs>,
) -> io::Result<Stamp> {
    let mode = if attrs.is_some() { 0o600 } else { 0o666 };
    let (temp, handle) = create_temp(session, target, mode)?;
    let filled = fill(session, &handle, text, encoding, attrs);
    let closed = close(session, handle);
    let renamed = filled.and(closed).and_then(|()| {
        session
            .send(&Request::PosixRename {
                from: bytes(&temp),
                to: bytes(target),
            })?
            .ok()
    });
    if let Err(err) = renamed {
        session.send(&Request::Remove { path: bytes(&temp) }).ok();
        return Err(err);
    }
    Ok(Stamp::of_attrs(&stat(session, target)?))
}

fn fill(
    session: &Session,
    handle: &[u8],
    text: &Rope,
    encoding: Encoding,
    attrs: Option<&Attrs>,
) -> io::Result<()> {
    write_text(session, handle, text, encoding)?;
    if let Some(attrs) = attrs {
        keep_owner(session, handle, attrs)?;
        if let Some(mode) = attrs.permissions {
            session
                .send(&Request::Fsetstat {
                    handle: handle.to_vec(),
                    attrs: Attrs::mode(mode & 0o7777),
                })?
                .ok()?;
        }
    }
    if session.extensions.fsync {
        session
            .send(&Request::Fsync {
                handle: handle.to_vec(),
            })?
            .ok()?;
    }
    Ok(())
}

/// Owner and group first, then the group alone with the temp's own
/// owner; when neither may be set the file stays the connecting user's.
fn keep_owner(session: &Session, handle: &[u8], attrs: &Attrs) -> io::Result<()> {
    let Some((uid, gid)) = attrs.uid_gid else {
        return Ok(());
    };
    let set = |uid_gid| {
        session
            .send(&Request::Fsetstat {
                handle: handle.to_vec(),
                attrs: Attrs {
                    uid_gid: Some(uid_gid),
                    ..Attrs::default()
                },
            })?
            .ok()
    };
    if set((uid, gid)).is_ok() {
        return Ok(());
    }
    let own = attrs_of(session.call(&Request::Fstat {
        handle: handle.to_vec(),
    })?)?;
    if let Some((own_uid, _)) = own.uid_gid {
        set((own_uid, gid)).ok();
    }
    Ok(())
}

/// Writes the byte order mark and the text in chunks, pipelined.
fn write_text(session: &Session, handle: &[u8], text: &Rope, encoding: Encoding) -> io::Result<()> {
    let size = session.write_size as usize;
    let mut tickets = VecDeque::new();
    let mut offset = 0u64;
    let mut buffer = Vec::with_capacity(size);
    let mut first = None;
    let mut flush = |buffer: &mut Vec<u8>, tickets: &mut VecDeque<Ticket>| -> io::Result<()> {
        if buffer.is_empty() {
            return Ok(());
        }
        let data = std::mem::replace(buffer, Vec::with_capacity(size));
        let len = data.len() as u64;
        if tickets.len() >= super::client::IN_FLIGHT
            && let Some(ticket) = tickets.pop_front()
            && let Err(err) = Ticket::ok(ticket)
        {
            first.get_or_insert(err);
        }
        tickets.push_back(session.send(&Request::Write {
            handle: handle.to_vec(),
            offset,
            data,
        })?);
        offset += len;
        Ok(())
    };
    if encoding == Encoding::Utf8Bom {
        buffer.extend_from_slice(BOM);
    }
    for chunk in text.chunks() {
        let mut bytes = chunk.as_bytes();
        while !bytes.is_empty() {
            let room = size - buffer.len();
            let (now, rest) = bytes.split_at(room.min(bytes.len()));
            buffer.extend_from_slice(now);
            bytes = rest;
            if buffer.len() == size {
                flush(&mut buffer, &mut tickets)?;
            }
        }
    }
    flush(&mut buffer, &mut tickets)?;
    for ticket in tickets {
        if let Err(err) = ticket.ok() {
            first.get_or_insert(err);
        }
    }
    first.map_or(Ok(()), Err)
}

/// Overwrites `target` itself. As locally, the text goes to a temp copy
/// first when the directory allows one, kept if the overwrite fails.
fn in_place(
    session: &Session,
    target: &Path,
    text: &Rope,
    encoding: Encoding,
) -> io::Result<Stamp> {
    let copy = match create_temp(session, target, 0o600) {
        Ok((temp, handle)) => {
            let filled = fill(session, &handle, text, encoding, None);
            let closed = close(session, handle);
            if let Err(err) = filled.and(closed) {
                session.send(&Request::Remove { path: bytes(&temp) }).ok();
                return Err(err);
            }
            Some(temp)
        }
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => None,
        Err(err) => return Err(err),
    };
    let handle = open(
        session,
        target,
        OpenFlags::WRITE.with(OpenFlags::TRUNC),
        Attrs::default(),
    )?;
    let filled = fill(session, &handle, text, encoding, None);
    let closed = close(session, handle);
    filled.and(closed)?;
    if let Some(temp) = copy {
        session.send(&Request::Remove { path: bytes(&temp) }).ok();
    }
    Ok(Stamp::of_attrs(&stat(session, target)?))
}

/// `.<name>.querion-<pid>-<n>` next to `target`, created new with `mode`;
/// SFTP v3 reports an existing name as a plain failure, so any failure
/// but a denial tries the next number.
fn create_temp(session: &Session, target: &Path, mode: u32) -> io::Result<(PathBuf, Vec<u8>)> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = target.parent().unwrap_or_else(|| Path::new("/"));
    let name = target
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    let mut last = None;
    for _ in 0..TEMP_TRIES {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{name}.querion-{}-{n}", process::id()));
        let flags = OpenFlags::WRITE
            .with(OpenFlags::CREAT)
            .with(OpenFlags::EXCL);
        match open(session, &temp, flags, Attrs::mode(mode)) {
            Ok(handle) => return Ok((temp, handle)),
            Err(err) if err.kind() == io::ErrorKind::Other => last = Some(err),
            Err(err) => return Err(err),
        }
    }
    Err(last.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::AlreadyExists, "no free temporary file name")
    }))
}

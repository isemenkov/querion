use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};

use glyph_core::{ChangeSet, Edit, Rope};
use glyph_editor::hex::{self, HEX_LIMIT};
use glyph_editor::{Encoding, FileText, ReadOnly};

pub(crate) const BOM: &[u8] = b"\xEF\xBB\xBF";
/// Bytes looked at for a byte order mark and a NUL.
pub(crate) const HEAD: usize = 8 * 1024;
const WRITE_BUFFER: usize = 64 * 1024;
const TEMP_TRIES: u32 = 100;

/// What identifies one state of a file. Locally `ctime` cannot be set
/// from user space, so it catches rewrites that restore size and mtime;
/// `ino` catches a file renamed over the old one. Over SFTP v3 only the
/// size, whole-second mtime, owner and mode are known. A local stamp never
/// equals a remote one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stamp {
    Local {
        dev: u64,
        ino: u64,
        len: u64,
        mtime: i128,
        ctime: i128,
    },
    Remote {
        len: u64,
        mtime: u32,
        uid_gid: Option<(u32, u32)>,
        mode: u32,
    },
}

impl Stamp {
    /// The file's size in bytes.
    pub(crate) const fn len(&self) -> u64 {
        match self {
            Self::Local { len, .. } | Self::Remote { len, .. } => *len,
        }
    }

    pub(crate) fn of(meta: &Metadata) -> Self {
        let nanos = |secs: i64, nsecs: i64| i128::from(secs) * 1_000_000_000 + i128::from(nsecs);
        Self::Local {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.size(),
            mtime: nanos(meta.mtime(), meta.mtime_nsec()),
            ctime: nanos(meta.ctime(), meta.ctime_nsec()),
        }
    }

    /// The stamp of a file's SFTP attributes.
    pub(crate) fn of_attrs(attrs: &glyph_remote::Attrs) -> Self {
        Self::Remote {
            len: attrs.size.unwrap_or(0),
            mtime: attrs.times.map_or(0, |(_, mtime)| mtime),
            uid_gid: attrs.uid_gid,
            mode: attrs.permissions.unwrap_or(0),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Loaded {
    pub(crate) file: FileText,
    pub(crate) stamp: Stamp,
    /// Names of temp files an interrupted save left beside the file.
    pub(crate) stale: Vec<String>,
    /// The file was to be shown as its hex dump but is over the limit,
    /// so it is text.
    pub(crate) too_large: bool,
}

/// How a read shows the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadAs {
    Text,
    /// The hex dump for a file a NUL in the head marks binary, else text.
    BinaryAsHex,
    Hex,
}

impl ReadAs {
    /// For opening a file: binary files as dumps while the experiment
    /// `hex` is on.
    pub(crate) fn opening(hex_on: bool) -> Self {
        if hex_on {
            Self::BinaryAsHex
        } else {
            Self::Text
        }
    }

    /// For reading a document's file again: as it shows it now.
    pub(crate) fn again(read_only: Option<ReadOnly>) -> Self {
        if read_only == Some(ReadOnly::Hex) {
            Self::Hex
        } else {
            Self::Text
        }
    }
}

/// Reads a regular file. As text it loses its byte order mark; invalid
/// UTF-8 is decoded lossily and a NUL in the head marks the file binary,
/// both read-only. As a hex dump, up to `HEX_LIMIT` bytes, it is
/// read-only `Hex`; a larger file is text with `too_large`.
///
/// # Errors
///
/// As the file system reports them; `InvalidInput` for anything but a
/// regular file, checked before opening so a FIFO cannot block.
pub(crate) fn read(path: &Path, read_as: ReadAs) -> io::Result<Loaded> {
    read_limited(path, read_as, HEX_LIMIT)
}

fn read_limited(path: &Path, read_as: ReadAs, limit: u64) -> io::Result<Loaded> {
    regular(&fs::metadata(path)?)?;
    let file = File::open(path)?;
    let meta = file.metadata()?;
    regular(&meta)?;
    let (file, too_large) = decode(file, meta.len(), read_as, limit)?;
    Ok(Loaded {
        file,
        stamp: Stamp::of(&meta),
        stale: stale_temps(path),
        too_large,
    })
}

/// The text of a file of `len` bytes read from `file`, as `read` shows
/// it, and whether it was too large for the dump.
pub(crate) fn decode<R: Read + Seek>(
    mut file: R,
    len: u64,
    read_as: ReadAs,
    limit: u64,
) -> io::Result<(FileText, bool)> {
    let mut head = Vec::with_capacity(HEAD);
    (&mut file).take(HEAD as u64).read_to_end(&mut head)?;
    let binary = head.contains(&0);
    let hex = match read_as {
        ReadAs::Text => false,
        ReadAs::BinaryAsHex => binary,
        ReadAs::Hex => true,
    };
    let mut too_large = hex && len > limit;
    if hex && !too_large {
        let mut bytes = head;
        let rest = (limit + 1).saturating_sub(bytes.len() as u64);
        (&mut file).take(rest).read_to_end(&mut bytes)?;
        if bytes.len() as u64 <= limit {
            return Ok((
                FileText {
                    text: hex::dump(&bytes),
                    encoding: Encoding::Utf8,
                    read_only: Some(ReadOnly::Hex),
                },
                false,
            ));
        }
        too_large = true;
        bytes.truncate(HEAD);
        bytes.shrink_to_fit();
        head = bytes;
        file.seek(SeekFrom::Start(head.len() as u64))?;
    }
    let bom = head.starts_with(BOM);
    let skip = if bom { BOM.len() } else { 0 };
    let (text, valid) = match Rope::from_reader((&head[skip..]).chain(&mut file)) {
        Ok(text) => (text, true),
        Err(err) if err.kind() == io::ErrorKind::InvalidData => (lossy(&mut file)?, false),
        Err(err) => return Err(err),
    };
    let read_only = match (binary, valid) {
        (true, _) => Some(ReadOnly::Binary),
        (false, false) => Some(ReadOnly::InvalidUtf8),
        (false, true) => None,
    };
    let file = FileText {
        text,
        encoding: if bom {
            Encoding::Utf8Bom
        } else {
            Encoding::Utf8
        },
        read_only,
    };
    Ok((file, too_large))
}

/// The temp files `.<name>.glyph-<pid>-<n>` beside the file at `path`
/// whose process is gone, sorted. Only the file's name and `/proc` are
/// looked at; a pid from another PID namespace may read as gone.
pub(crate) fn stale_temps(path: &Path) -> Vec<String> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let name = name.to_string_lossy();
    let own = process::id();
    let mut stale: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let temp = entry.file_name();
            let pid = temp_pid(name.as_bytes(), temp.as_bytes())?;
            let gone = pid != own && !Path::new(&format!("/proc/{pid}")).exists();
            gone.then(|| temp.to_string_lossy().into_owned())
        })
        .collect();
    stale.sort();
    stale
}

/// The pid in `temp` when it is a save temp name for the file `name`, as
/// `create_temp` makes them.
fn temp_pid(name: &[u8], temp: &[u8]) -> Option<u32> {
    let rest = temp
        .strip_prefix(b".")?
        .strip_prefix(name)?
        .strip_prefix(b".glyph-")?;
    let digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    let dash = rest.iter().position(|&b| b == b'-')?;
    let (pid, n) = (&rest[..dash], &rest[dash + 1..]);
    if !digits(pid) || !digits(n) {
        return None;
    }
    std::str::from_utf8(pid).ok()?.parse().ok()
}

/// The whole file again with U+FFFD for invalid sequences.
fn lossy(file: &mut (impl Read + Seek)) -> io::Result<Rope> {
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let start = if bytes.starts_with(BOM) { BOM.len() } else { 0 };
    Ok(Rope::from_str(&String::from_utf8_lossy(&bytes[start..])))
}

pub(crate) fn regular(meta: &Metadata) -> io::Result<()> {
    if meta.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ))
    }
}

/// The change from `old` to `new` as one replace of everything between
/// their common prefix and common suffix.
pub(crate) fn diff(old: &Rope, new: &Rope) -> ChangeSet {
    let prefix = common_prefix(old, new);
    let longest = old.len_bytes().min(new.len_bytes()) - prefix;
    let suffix = common_suffix(old, new).min(longest);
    let from = old.byte_to_char(prefix);
    let old_to = ceil_char(old, old.len_bytes() - suffix);
    let new_to = ceil_char(new, new.len_bytes() - suffix);
    if from == old_to && from == new_to {
        return ChangeSet::identity(old.len_chars());
    }
    let text = new.slice(from..new_to).to_string();
    ChangeSet::from_edits(old.len_chars(), [Edit::replace(from, old_to, text)])
        .unwrap_or_else(|_| unreachable!("one edit inside the text"))
}

/// The char index at or after `byte`.
fn ceil_char(text: &Rope, byte: usize) -> usize {
    let char = text.byte_to_char(byte);
    if text.char_to_byte(char) == byte {
        char
    } else {
        char + 1
    }
}

fn common_prefix(a: &Rope, b: &Rope) -> usize {
    let mut a = a.chunks().map(str::as_bytes);
    let mut b = b.chunks().map(str::as_bytes);
    let (mut x, mut y): (&[u8], &[u8]) = (&[], &[]);
    let mut same = 0;
    loop {
        if x.is_empty() {
            match a.next() {
                Some(chunk) => x = chunk,
                None => return same,
            }
            continue;
        }
        if y.is_empty() {
            match b.next() {
                Some(chunk) => y = chunk,
                None => return same,
            }
            continue;
        }
        let len = x.len().min(y.len());
        let equal = x[..len]
            .iter()
            .zip(&y[..len])
            .take_while(|(p, q)| p == q)
            .count();
        same += equal;
        if equal < len {
            return same;
        }
        x = &x[len..];
        y = &y[len..];
    }
}

fn common_suffix(a: &Rope, b: &Rope) -> usize {
    let (mut a, ..) = a.chunks_at_byte(a.len_bytes());
    let (mut b, ..) = b.chunks_at_byte(b.len_bytes());
    let (mut x, mut y): (&[u8], &[u8]) = (&[], &[]);
    let mut same = 0;
    loop {
        if x.is_empty() {
            match a.prev() {
                Some(chunk) => x = chunk.as_bytes(),
                None => return same,
            }
            continue;
        }
        if y.is_empty() {
            match b.prev() {
                Some(chunk) => y = chunk.as_bytes(),
                None => return same,
            }
            continue;
        }
        let len = x.len().min(y.len());
        let (xs, ys) = (&x[x.len() - len..], &y[y.len() - len..]);
        let equal = xs
            .iter()
            .rev()
            .zip(ys.iter().rev())
            .take_while(|(p, q)| p == q)
            .count();
        same += equal;
        if equal < len {
            return same;
        }
        x = &x[..x.len() - len];
        y = &y[..y.len() - len];
    }
}

#[derive(Debug)]
pub(crate) enum SaveError {
    /// The file on disk is not the one the document was read from or last
    /// saved to; nothing was written.
    Changed,
    Io(io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed => f.write_str("the file changed on disk"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl From<io::Error> for SaveError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Writes `text` to `path` if the file there still has the `expected`
/// stamp (`None`: no file). A symlink is followed and its target replaced.
/// The new text goes to a temporary file in the target's directory,
/// which takes the owner and mode of the old file and is renamed over
/// it, with the file and the directory synced. A file with other hard
/// links, or in a directory Glyph cannot write, is overwritten in place
/// instead. Returns the stamp of the file written.
///
/// # Errors
///
/// `Changed` when the stamp differs; `Io` otherwise. A temporary file is
/// removed on failure.
pub(crate) fn save(
    path: &Path,
    text: &Rope,
    encoding: Encoding,
    expected: Option<Stamp>,
) -> Result<Stamp, SaveError> {
    save_checked(path, text, encoding, Expect::Stamp(expected))
}

/// `save` whatever file is at `path` now.
///
/// # Errors
///
/// `Io`.
pub(crate) fn save_over(path: &Path, text: &Rope, encoding: Encoding) -> Result<Stamp, SaveError> {
    save_checked(path, text, encoding, Expect::Any)
}

/// What the file at a save's target must be.
#[derive(Debug, Clone, Copy)]
enum Expect {
    /// The one with this stamp; `None`: no file.
    Stamp(Option<Stamp>),
    Any,
}

fn save_checked(
    path: &Path,
    text: &Rope,
    encoding: Encoding,
    expected: Expect,
) -> Result<Stamp, SaveError> {
    let target = resolve(path)?;
    let current = match fs::metadata(&target) {
        Ok(meta) => Some(meta),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    if let Expect::Stamp(expected) = expected
        && current.as_ref().map(Stamp::of) != expected
    {
        return Err(SaveError::Changed);
    }
    let Some(meta) = current else {
        return Ok(replace(&target, text, encoding, None)?);
    };
    regular(&meta)?;
    if meta.nlink() > 1 {
        return Ok(in_place(&target, text, encoding)?);
    }
    match replace(&target, text, encoding, Some(&meta)) {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            Ok(in_place(&target, text, encoding)?)
        }
        result => Ok(result?),
    }
}

/// The canonical path of the file, or of its directory joined with its
/// name when it does not exist yet.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    match fs::canonicalize(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if fs::symlink_metadata(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the symbolic link points to no file",
                ));
            }
            let name = path
                .file_name()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
            let parent = path.parent().unwrap_or_else(|| Path::new("/"));
            Ok(fs::canonicalize(parent)?.join(name))
        }
        result => result,
    }
}

/// Temp file and rename over `target`; `meta` is the file being replaced.
fn replace(
    target: &Path,
    text: &Rope,
    encoding: Encoding,
    meta: Option<&Metadata>,
) -> io::Result<Stamp> {
    let mode = if meta.is_some() { 0o600 } else { 0o666 };
    let (temp, file) = create_temp(target, mode)?;
    let renamed = fill(&file, text, encoding, meta).and_then(|()| fs::rename(&temp, target));
    if let Err(err) = renamed {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    if let Some(dir) = target.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(Stamp::of(&file.metadata()?))
}

fn fill(file: &File, text: &Rope, encoding: Encoding, meta: Option<&Metadata>) -> io::Result<()> {
    write_text(file, text, encoding)?;
    if let Some(meta) = meta {
        keep_owner(file, meta)?;
        file.set_permissions(Permissions::from_mode(meta.mode() & 0o7777))?;
    }
    file.sync_all()
}

/// Overwrites `target` itself, keeping its inode, links, owner and mode.
/// The new text is first synced to a temporary file when the directory
/// allows one, so it survives a crash during the overwrite; that copy
/// stays if the overwrite fails.
fn in_place(target: &Path, text: &Rope, encoding: Encoding) -> io::Result<Stamp> {
    let copy = match create_temp(target, 0o600) {
        Ok((temp, file)) => {
            if let Err(err) = fill(&file, text, encoding, None) {
                let _ = fs::remove_file(&temp);
                return Err(err);
            }
            Some(temp)
        }
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => None,
        Err(err) => return Err(err),
    };
    let file = OpenOptions::new().write(true).truncate(true).open(target)?;
    fill(&file, text, encoding, None)?;
    if let Some(temp) = copy {
        let _ = fs::remove_file(temp);
    }
    Ok(Stamp::of(&file.metadata()?))
}

/// `.<name>.glyph-<pid>-<n>` next to `target`, created new with `mode`
/// (less the umask).
fn create_temp(target: &Path, mode: u32) -> io::Result<(PathBuf, File)> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = target.parent().unwrap_or_else(|| Path::new("/"));
    let name = target
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    for _ in 0..TEMP_TRIES {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{name}.glyph-{}-{n}", process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temp)
        {
            Ok(file) => return Ok((temp, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free temporary file name",
    ))
}

pub(crate) fn write_text(file: &File, text: &Rope, encoding: Encoding) -> io::Result<()> {
    let mut out = BufWriter::with_capacity(WRITE_BUFFER, file);
    if encoding == Encoding::Utf8Bom {
        out.write_all(BOM)?;
    }
    for chunk in text.chunks() {
        out.write_all(chunk.as_bytes())?;
    }
    out.flush()
}

/// Owner first: `chown` clears the set-id bits, so the mode goes after it.
/// Without the right to give the file away the group alone is tried, and
/// if that fails too the new file stays Glyph's.
fn keep_owner(file: &File, meta: &Metadata) -> io::Result<()> {
    let denied = |err: &io::Error| err.kind() == io::ErrorKind::PermissionDenied;
    match fchown(file, Some(meta.uid()), Some(meta.gid())) {
        Err(err) if denied(&err) => match fchown(file, None, Some(meta.gid())) {
            Err(err) if denied(&err) => Ok(()),
            result => result,
        },
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;
    use std::time::{Duration, SystemTime};

    use proptest::prelude::*;

    use super::*;
    use crate::test_dir::TestDir;

    fn write(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap_or_else(|err| panic!("{err}"));
    }

    fn load(dir: &TestDir, bytes: &[u8]) -> FileText {
        let path = dir.path().join("f");
        write(&path, bytes);
        read(&path, ReadAs::Text)
            .unwrap_or_else(|err| panic!("{err}"))
            .file
    }

    fn stamp(path: &Path) -> Stamp {
        Stamp::of(&fs::metadata(path).unwrap_or_else(|err| panic!("{err}")))
    }

    fn bytes(path: &Path) -> Vec<u8> {
        fs::read(path).unwrap_or_else(|err| panic!("{err}"))
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).map_or(0, |meta| meta.permissions().mode() & 0o7777)
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap_or_else(|err| panic!("{err}"))
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn save_ok(path: &Path, text: &str, expected: Option<Stamp>) -> Stamp {
        save(path, &Rope::from_str(text), Encoding::Utf8, expected)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn umask_mode(dir: &TestDir) -> u32 {
        let probe = dir.path().join("probe");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o666)
            .open(&probe);
        assert!(file.is_ok());
        let mode = mode(&probe);
        let _ = fs::remove_file(probe);
        mode
    }

    #[test]
    fn decodes_plain_text() {
        let dir = TestDir::new("read");
        for (bytes, text) in [
            (&b""[..], ""),
            (b"abc\n", "abc\n"),
            ("é中👩‍💻".as_bytes(), "é中👩‍💻"),
            (b"a\r\nb\nc\r", "a\r\nb\nc\r"),
        ] {
            let file = load(&dir, bytes);
            assert_eq!(file.text, text);
            assert_eq!(file.encoding, Encoding::Utf8);
            assert_eq!(file.read_only, None);
        }
    }

    #[test]
    fn strips_the_bom() {
        let dir = TestDir::new("read");
        for (bytes, text) in [(&b"\xEF\xBB\xBF"[..], ""), (b"\xEF\xBB\xBFa\r\n", "a\r\n")] {
            let file = load(&dir, bytes);
            assert_eq!(file.text, text);
            assert_eq!(file.encoding, Encoding::Utf8Bom);
            assert_eq!(file.read_only, None);
        }
    }

    #[test]
    fn a_nul_in_the_head_is_binary() {
        let dir = TestDir::new("read");
        let file = load(&dir, b"ab\0cd");
        assert_eq!(file.read_only, Some(ReadOnly::Binary));
        assert_eq!(file.text, "ab\0cd");
        let mut late = vec![b'a'; HEAD];
        late.push(0);
        assert_eq!(load(&dir, &late).read_only, None);
        let mut edge = vec![b'a'; HEAD - 1];
        edge.push(0);
        assert_eq!(load(&dir, &edge).read_only, Some(ReadOnly::Binary));
        assert_eq!(load(&dir, b"\xFF\0").read_only, Some(ReadOnly::Binary));
    }

    #[test]
    fn invalid_utf8_is_read_only_and_lossy() {
        let dir = TestDir::new("read");
        let mut across = vec![b'a'; HEAD - 1];
        across.extend_from_slice(b"\xC3\xC3");
        for (bytes, text) in [
            (b"\xFFab".to_vec(), "\u{fffd}ab".to_owned()),
            (b"ab\xE2\x82".to_vec(), "ab\u{fffd}".to_owned()),
            (b"\xEF\xBB\xBFa\xFF".to_vec(), "a\u{fffd}".to_owned()),
            (across, format!("{}\u{fffd}\u{fffd}", "a".repeat(HEAD - 1))),
        ] {
            let file = load(&dir, &bytes);
            assert_eq!(file.read_only, Some(ReadOnly::InvalidUtf8));
            assert_eq!(file.text, text.as_str());
        }
    }

    #[test]
    fn a_sequence_split_by_the_head_is_valid() {
        let dir = TestDir::new("read");
        for offset in 1..4 {
            let mut bytes = vec![b'a'; HEAD - offset];
            bytes.extend_from_slice("👩".as_bytes());
            bytes.extend_from_slice(b"z");
            let file = load(&dir, &bytes);
            assert_eq!(file.read_only, None, "{offset}");
            assert_eq!(file.text.len_bytes(), bytes.len());
        }
    }

    fn load_as(dir: &TestDir, bytes: &[u8], read_as: ReadAs, limit: u64) -> Loaded {
        let path = dir.path().join("f");
        write(&path, bytes);
        read_limited(&path, read_as, limit).unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn binary_files_open_as_their_dump_when_asked() {
        let dir = TestDir::new("read");
        let elf = b"\x7fELF\0\x01";
        let loaded = load_as(&dir, elf, ReadAs::BinaryAsHex, HEX_LIMIT);
        assert_eq!(loaded.file.read_only, Some(ReadOnly::Hex));
        assert_eq!(loaded.file.text, hex::dump(elf));
        assert!(!loaded.too_large);
        assert_eq!(loaded.stamp, stamp(&dir.path().join("f")));
        let text = load_as(&dir, elf, ReadAs::Text, HEX_LIMIT);
        assert_eq!(text.file.read_only, Some(ReadOnly::Binary));
        assert_eq!(text.file.text, "\u{7f}ELF\0\u{1}");
    }

    #[test]
    fn only_a_nul_makes_a_dump_on_open() {
        let dir = TestDir::new("read");
        let invalid = load_as(&dir, b"a\xffb", ReadAs::BinaryAsHex, HEX_LIMIT);
        assert_eq!(invalid.file.read_only, Some(ReadOnly::InvalidUtf8));
        assert_eq!(invalid.file.text, "a\u{fffd}b");
        let text = load_as(&dir, b"abc\n", ReadAs::BinaryAsHex, HEX_LIMIT);
        assert_eq!(text.file.read_only, None);
        assert_eq!(text.file.text, "abc\n");
    }

    #[test]
    fn files_over_the_limit_are_text() {
        let dir = TestDir::new("read");
        let at = vec![0; 100];
        let dumped = load_as(&dir, &at, ReadAs::BinaryAsHex, 100);
        assert_eq!(dumped.file.read_only, Some(ReadOnly::Hex));
        assert_eq!(dumped.file.text.len_lines(), 8);
        let over = vec![0; 101];
        for read_as in [ReadAs::BinaryAsHex, ReadAs::Hex] {
            let text = load_as(&dir, &over, read_as, 100);
            assert!(text.too_large);
            assert_eq!(text.file.read_only, Some(ReadOnly::Binary));
            assert_eq!(text.file.text, "\0".repeat(101));
        }
        let mut long = vec![b'a'; HEAD + 50];
        long[0] = 0;
        let text = load_as(&dir, &long, ReadAs::Hex, 100);
        assert!(text.too_large);
        assert_eq!(text.file.text.len_bytes(), HEAD + 50);
    }

    #[test]
    fn a_text_file_is_dumped_when_forced() {
        let dir = TestDir::new("read");
        let text = load_as(&dir, b"abc\n", ReadAs::Hex, HEX_LIMIT);
        assert_eq!(text.file.read_only, Some(ReadOnly::Hex));
        assert_eq!(text.file.text, hex::dump(b"abc\n"));
        let bom = load_as(&dir, b"\xEF\xBB\xBFa", ReadAs::Hex, HEX_LIMIT);
        assert_eq!(bom.file.text, hex::dump(b"\xEF\xBB\xBFa"));
        assert_eq!(bom.file.encoding, Encoding::Utf8);
        let empty = load_as(&dir, b"", ReadAs::Hex, HEX_LIMIT);
        assert_eq!(empty.file.text, "");
        assert_eq!(empty.file.read_only, Some(ReadOnly::Hex));
    }

    #[test]
    fn a_file_over_hex_limit_is_text() {
        let dir = TestDir::new("read");
        let path = dir.path().join("f");
        let file = File::create(&path).unwrap_or_else(|err| panic!("{err}"));
        file.set_len(HEX_LIMIT + 1)
            .unwrap_or_else(|err| panic!("{err}"));
        let over = read(&path, ReadAs::BinaryAsHex).unwrap_or_else(|err| panic!("{err}"));
        assert!(over.too_large);
        assert_eq!(over.file.read_only, Some(ReadOnly::Binary));
    }

    #[test]
    fn read_as_follows_the_document() {
        assert_eq!(ReadAs::opening(true), ReadAs::BinaryAsHex);
        assert_eq!(ReadAs::opening(false), ReadAs::Text);
        assert_eq!(ReadAs::again(Some(ReadOnly::Hex)), ReadAs::Hex);
        for read_only in [None, Some(ReadOnly::Binary), Some(ReadOnly::InvalidUtf8)] {
            assert_eq!(ReadAs::again(read_only), ReadAs::Text);
        }
    }

    #[test]
    fn the_stamp_is_the_files() {
        let dir = TestDir::new("read");
        let path = dir.path().join("f");
        write(&path, b"abc");
        let loaded = read(&path, ReadAs::Text).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(loaded.stamp, stamp(&path));
    }

    #[test]
    fn refuses_what_is_not_a_regular_file() {
        let dir = TestDir::new("read");
        let err = read(dir.path(), ReadAs::Text).err().map(|err| err.kind());
        assert_eq!(err, Some(io::ErrorKind::InvalidInput));
        let fifo = dir.path().join("fifo");
        let made = Command::new("mkfifo").arg(&fifo).status();
        assert!(made.is_ok_and(|status| status.success()));
        let err = read(&fifo, ReadAs::Text).err().map(|err| err.to_string());
        assert_eq!(err.as_deref(), Some("not a regular file"));
        let missing = read(&dir.path().join("missing"), ReadAs::Text)
            .err()
            .map(|err| err.kind());
        assert_eq!(missing, Some(io::ErrorKind::NotFound));
    }

    #[test]
    fn temp_names_are_parsed() {
        assert_eq!(temp_pid(b"a.txt", b".a.txt.glyph-12-0"), Some(12));
        assert_eq!(
            temp_pid(b"a.txt", b".a.txt.glyph-4294967295-77"),
            Some(u32::MAX)
        );
        for other in [
            &b"a.txt"[..],
            b".a.txt",
            b".a.txt.glyph-",
            b".a.txt.glyph-12",
            b".a.txt.glyph-12-",
            b".a.txt.glyph--1",
            b".a.txt.glyph-+1-0",
            b".a.txt.glyph-1-x",
            b".b.txt.glyph-12-0",
            b".a.txt.glyph-99999999999-0",
            b"a.txt.glyph-12-0",
        ] {
            assert_eq!(
                temp_pid(b"a.txt", other),
                None,
                "{}",
                String::from_utf8_lossy(other)
            );
        }
    }

    #[test]
    fn stale_temps_of_dead_processes_are_listed() {
        let dir = TestDir::new("stale");
        let path = dir.path().join("a.txt");
        write(&path, b"a");
        let dead = (1..u32::MAX)
            .map(|n| u32::MAX - n)
            .find(|pid| !Path::new(&format!("/proc/{pid}")).exists())
            .unwrap_or(u32::MAX);
        let own = process::id();
        for name in [
            format!(".a.txt.glyph-{dead}-3"),
            format!(".a.txt.glyph-{own}-0"),
            format!(".b.txt.glyph-{dead}-0"),
            "other".to_owned(),
        ] {
            write(&dir.path().join(name), b"x");
        }
        let stale_name = format!(".a.txt.glyph-{dead}-3");
        assert_eq!(stale_temps(&path), std::slice::from_ref(&stale_name));
        let loaded = read(&path, ReadAs::Text).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(loaded.stale, [stale_name]);
        assert_eq!(
            stale_temps(&dir.path().join("missing")),
            Vec::<String>::new()
        );
    }

    #[test]
    fn saves_a_new_file_with_the_umask_mode() {
        let dir = TestDir::new("save");
        let path = dir.path().join("new.txt");
        let stamp_back = save_ok(&path, "hi\n", None);
        assert_eq!(bytes(&path), b"hi\n");
        assert_eq!(mode(&path), umask_mode(&dir));
        assert_eq!(stamp_back, stamp(&path));
        assert_eq!(entries(dir.path()), ["new.txt"]);
    }

    #[test]
    fn a_missing_directory_fails() {
        let dir = TestDir::new("save");
        let path = dir.path().join("no/such.txt");
        let result = save(&path, &Rope::from_str("x"), Encoding::Utf8, None);
        assert!(matches!(result, Err(SaveError::Io(err)) if err.kind() == io::ErrorKind::NotFound));
    }

    #[test]
    fn keeps_mode_and_writes_the_bom() {
        let dir = TestDir::new("save");
        let path = dir.path().join("f");
        write(&path, b"old");
        fs::set_permissions(&path, Permissions::from_mode(0o2640))
            .unwrap_or_else(|err| panic!("{err}"));
        let before = mode(&path);
        let after = save(
            &path,
            &Rope::from_str("new\r\n"),
            Encoding::Utf8Bom,
            Some(stamp(&path)),
        )
        .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(bytes(&path), b"\xEF\xBB\xBFnew\r\n");
        assert_eq!(mode(&path), before);
        assert_eq!(after, stamp(&path));
        assert_eq!(entries(dir.path()), ["f"]);
    }

    #[test]
    fn a_failed_save_leaves_no_temp_file() {
        let dir = TestDir::new("save");
        let path = dir.path().join("f");
        write(&path, b"old");
        let expected = stamp(&path);
        fs::remove_file(&path).unwrap_or_else(|err| panic!("{err}"));
        fs::create_dir(&path).unwrap_or_else(|err| panic!("{err}"));
        let meta = fs::metadata(&path).unwrap_or_else(|err| panic!("{err}"));
        let result = replace(&path, &Rope::from_str("x"), Encoding::Utf8, Some(&meta));
        assert!(result.is_err());
        assert_eq!(entries(dir.path()), ["f"]);
        let result = save(&path, &Rope::from_str("x"), Encoding::Utf8, Some(expected));
        assert!(matches!(result, Err(SaveError::Changed)));
    }

    #[test]
    fn a_symlink_stays_and_its_target_changes() {
        let dir = TestDir::new("save");
        let target = dir.path().join("target");
        let link = dir.path().join("link");
        write(&target, b"old");
        symlink("target", &link).unwrap_or_else(|err| panic!("{err}"));
        save_ok(&link, "new", Some(stamp(&link)));
        let link_meta = fs::symlink_metadata(&link).unwrap_or_else(|err| panic!("{err}"));
        assert!(link_meta.file_type().is_symlink());
        assert_eq!(bytes(&target), b"new");
        assert_eq!(entries(dir.path()), ["link", "target"]);
    }

    #[test]
    fn a_dangling_symlink_fails() {
        let dir = TestDir::new("save");
        let link = dir.path().join("link");
        symlink("gone", &link).unwrap_or_else(|err| panic!("{err}"));
        let result = save(&link, &Rope::from_str("x"), Encoding::Utf8, None);
        assert!(matches!(result, Err(SaveError::Io(_))));
    }

    #[test]
    fn a_hard_linked_file_is_written_in_place() {
        let dir = TestDir::new("save");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        write(&a, b"old");
        fs::hard_link(&a, &b).unwrap_or_else(|err| panic!("{err}"));
        let ino = fs::metadata(&a).map_or(0, |meta| meta.ino());
        let after = save_ok(&a, "new", Some(stamp(&a)));
        assert_eq!(bytes(&a), b"new");
        assert_eq!(bytes(&b), b"new");
        assert_eq!(fs::metadata(&a).map_or(0, |meta| meta.ino()), ino);
        assert_eq!(after, stamp(&a));
        assert_eq!(entries(dir.path()), ["a", "b"]);
    }

    #[test]
    fn an_unwritable_directory_writes_in_place() {
        let dir = TestDir::new("save");
        let sub = dir.path().join("ro");
        fs::create_dir(&sub).unwrap_or_else(|err| panic!("{err}"));
        let path = sub.join("f");
        write(&path, b"old");
        fs::set_permissions(&sub, Permissions::from_mode(0o555))
            .unwrap_or_else(|err| panic!("{err}"));
        let writable = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(sub.join("probe"))
            .is_ok();
        if !writable {
            let after = save_ok(&path, "new", Some(stamp(&path)));
            assert_eq!(bytes(&path), b"new");
            assert_eq!(after, stamp(&path));
            assert_eq!(entries(&sub), ["f"]);
        }
        fs::set_permissions(&sub, Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
    }

    #[test]
    fn save_over_replaces_whatever_is_there() {
        let dir = TestDir::new("save");
        let path = dir.path().join("f");
        let new = save_over(&path, &Rope::from_str("a"), Encoding::Utf8);
        assert!(new.is_ok());
        write(&path, b"other");
        let over = save_over(&path, &Rope::from_str("b"), Encoding::Utf8);
        assert_eq!(over.ok(), Some(stamp(&path)));
        assert_eq!(bytes(&path), b"b");
    }

    #[test]
    fn a_changed_file_is_not_overwritten() {
        let dir = TestDir::new("save");
        let path = dir.path().join("f");
        write(&path, b"old");
        let first = stamp(&path);

        write(&path, b"other");
        assert!(matches!(
            save(&path, &Rope::from_str("x"), Encoding::Utf8, Some(first)),
            Err(SaveError::Changed)
        ));
        assert_eq!(bytes(&path), b"other");

        let before = stamp(&path);
        let swap = dir.path().join("swap");
        write(&swap, b"swapped");
        fs::rename(&swap, &path).unwrap_or_else(|err| panic!("{err}"));
        assert!(matches!(
            save(&path, &Rope::from_str("x"), Encoding::Utf8, Some(before)),
            Err(SaveError::Changed)
        ));
        assert_eq!(bytes(&path), b"swapped");

        let before = stamp(&path);
        let mtime = fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        std::thread::sleep(Duration::from_millis(20));
        write(&path, b"SWAPPED");
        File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(mtime))
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(matches!(
            save(&path, &Rope::from_str("x"), Encoding::Utf8, Some(before)),
            Err(SaveError::Changed)
        ));
        assert_eq!(bytes(&path), b"SWAPPED");

        assert!(matches!(
            save(&path, &Rope::from_str("x"), Encoding::Utf8, None),
            Err(SaveError::Changed)
        ));
    }

    #[test]
    fn diff_of_equal_texts_is_identity() {
        let text = Rope::from_str("abc");
        assert!(diff(&text, &text).is_identity());
        assert!(diff(&Rope::new(), &Rope::new()).is_identity());
    }

    #[test]
    fn diff_replaces_the_middle() {
        let old = Rope::from_str("one two three");
        let new = Rope::from_str("one 2 three");
        let changes = diff(&old, &new);
        assert_eq!(
            changes,
            ChangeSet::from_edits(13, [Edit::replace(4, 7, "2")])
                .unwrap_or_else(|err| panic!("{err}"))
        );
        let old = Rope::from_str("aaa");
        let new = Rope::from_str("aa");
        let changes = diff(&old, &new);
        assert_eq!(
            changes,
            ChangeSet::from_edits(3, [Edit::delete(2, 3)]).unwrap_or_else(|err| panic!("{err}"))
        );
    }

    #[test]
    fn diff_cuts_on_char_boundaries() {
        let old = Rope::from_str("aé");
        let new = Rope::from_str("aè");
        let changes = diff(&old, &new);
        let expected = ChangeSet::from_edits(2, [Edit::replace(1, 2, "è")]);
        assert_eq!(Ok(changes), expected);
    }

    fn piece() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec![
            "a",
            "b",
            "\n",
            "\r\n",
            "\r",
            "é",
            "e\u{301}",
            "\u{301}",
            "中",
            "👩\u{200d}💻",
        ])
    }

    fn text() -> impl Strategy<Value = String> {
        prop::collection::vec(piece(), 0..40).prop_map(|pieces| pieces.concat())
    }

    fn big(text: &str) -> Rope {
        let mut rope = Rope::new();
        for _ in 0..50 {
            let at = rope.len_chars();
            rope.insert(at, text);
        }
        rope
    }

    proptest! {
        #[test]
        fn diff_turns_old_into_new(old in text(), new in text(), repeat in any::<bool>()) {
            let (old, new) = if repeat {
                (big(&old), big(&new))
            } else {
                (Rope::from_str(&old), Rope::from_str(&new))
            };
            let changes = diff(&old, &new);
            let mut applied = old.clone();
            prop_assert!(changes.apply(&mut applied).is_ok());
            prop_assert_eq!(&applied, &new);
            let old_chars: Vec<char> = old.chars().collect();
            let new_chars: Vec<char> = new.chars().collect();
            let prefix = old_chars.iter().zip(&new_chars).take_while(|(a, b)| a == b).count();
            let suffix = old_chars
                .iter()
                .rev()
                .zip(new_chars.iter().rev())
                .take_while(|(a, b)| a == b)
                .count()
                .min(old_chars.len().min(new_chars.len()) - prefix);
            let (old_to, new_to) = (old_chars.len() - suffix, new_chars.len() - suffix);
            let expected = if prefix == old_to && prefix == new_to {
                ChangeSet::identity(old_chars.len())
            } else {
                let text: String = new_chars[prefix..new_to].iter().collect();
                ChangeSet::from_edits(old_chars.len(), [Edit::replace(prefix, old_to, text)])
                    .map_err(|err| TestCaseError::fail(err.to_string()))?
            };
            prop_assert_eq!(changes, expected);
        }

        #[test]
        fn read_then_save_round_trips(body in text(), bom in any::<bool>()) {
            let dir = TestDir::new("round");
            let path = dir.path().join("f");
            let mut bytes = Vec::new();
            if bom {
                bytes.extend_from_slice(BOM);
            }
            bytes.extend_from_slice(body.as_bytes());
            write(&path, &bytes);
            let loaded = read(&path, ReadAs::Text).map_err(|err| TestCaseError::fail(err.to_string()))?;
            prop_assert_eq!(loaded.file.read_only, None);
            let saved = save(&path, &loaded.file.text, loaded.file.encoding, Some(loaded.stamp));
            prop_assert!(saved.is_ok());
            prop_assert_eq!(fs::read(&path).ok(), Some(bytes));
        }
    }
}

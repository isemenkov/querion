//! SFTP version 3 (`draft-ietf-secsh-filexfer-02`) with the OpenSSH
//! extensions `posix-rename@openssh.com`, `fsync@openssh.com` and
//! `limits@openssh.com`. Encoded packets carry their length prefix;
//! decoders take the payload a [`crate::Framer`] cut out.

use std::error::Error;
use std::fmt;
use std::io;

pub const VERSION: u32 = 3;

const INIT: u8 = 1;
const VERSION_PACKET: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const FSTAT: u8 = 8;
const SETSTAT: u8 = 9;
const FSETSTAT: u8 = 10;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const READLINK: u8 = 19;
const EXTENDED: u8 = 200;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;
const EXTENDED_REPLY: u8 = 201;

const ATTR_SIZE: u32 = 0x1;
const ATTR_UIDGID: u32 = 0x2;
const ATTR_PERMISSIONS: u32 = 0x4;
const ATTR_ACMODTIME: u32 = 0x8;
const ATTR_EXTENDED: u32 = 0x8000_0000;

const POSIX_RENAME: &str = "posix-rename@openssh.com";
const FSYNC: &str = "fsync@openssh.com";
const LIMITS: &str = "limits@openssh.com";

/// The `pflags` of an open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenFlags(pub u32);

impl OpenFlags {
    pub const READ: Self = Self(0x1);
    pub const WRITE: Self = Self(0x2);
    pub const APPEND: Self = Self(0x4);
    pub const CREAT: Self = Self(0x8);
    pub const TRUNC: Self = Self(0x10);
    pub const EXCL: Self = Self(0x20);

    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// File attributes; a field the server left out is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attrs {
    pub size: Option<u64>,
    pub uid_gid: Option<(u32, u32)>,
    pub permissions: Option<u32>,
    /// Access and modification times, whole seconds.
    pub times: Option<(u32, u32)>,
    pub extended: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Attrs {
    const TYPE_MASK: u32 = 0o170_000;
    const REGULAR: u32 = 0o100_000;
    const DIRECTORY: u32 = 0o040_000;
    const SYMLINK: u32 = 0o120_000;

    fn kind(&self) -> Option<u32> {
        self.permissions.map(|mode| mode & Self::TYPE_MASK)
    }

    #[must_use]
    pub fn is_regular(&self) -> bool {
        self.kind() == Some(Self::REGULAR)
    }

    #[must_use]
    pub fn is_dir(&self) -> bool {
        self.kind() == Some(Self::DIRECTORY)
    }

    #[must_use]
    pub fn is_symlink(&self) -> bool {
        self.kind() == Some(Self::SYMLINK)
    }

    /// Only the permission bits, as a setstat sends them.
    #[must_use]
    pub fn mode(mode: u32) -> Self {
        Self {
            permissions: Some(mode),
            ..Self::default()
        }
    }
}

/// One entry of a `readdir` or `realpath` reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: Vec<u8>,
    pub long_name: Vec<u8>,
    pub attrs: Attrs,
}

/// What a client asks; ids are given at encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Open {
        path: Vec<u8>,
        flags: OpenFlags,
        attrs: Attrs,
    },
    Close {
        handle: Vec<u8>,
    },
    Read {
        handle: Vec<u8>,
        offset: u64,
        len: u32,
    },
    Write {
        handle: Vec<u8>,
        offset: u64,
        data: Vec<u8>,
    },
    Lstat {
        path: Vec<u8>,
    },
    Fstat {
        handle: Vec<u8>,
    },
    Setstat {
        path: Vec<u8>,
        attrs: Attrs,
    },
    Fsetstat {
        handle: Vec<u8>,
        attrs: Attrs,
    },
    Opendir {
        path: Vec<u8>,
    },
    Readdir {
        handle: Vec<u8>,
    },
    Remove {
        path: Vec<u8>,
    },
    Mkdir {
        path: Vec<u8>,
        attrs: Attrs,
    },
    Rmdir {
        path: Vec<u8>,
    },
    Realpath {
        path: Vec<u8>,
    },
    Stat {
        path: Vec<u8>,
    },
    Rename {
        from: Vec<u8>,
        to: Vec<u8>,
    },
    Readlink {
        path: Vec<u8>,
    },
    PosixRename {
        from: Vec<u8>,
        to: Vec<u8>,
    },
    Fsync {
        handle: Vec<u8>,
    },
    Limits,
}

/// Status codes of version 3; others keep their number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusCode {
    Ok,
    Eof,
    NoSuchFile,
    PermissionDenied,
    Failure,
    BadMessage,
    NoConnection,
    ConnectionLost,
    OpUnsupported,
    Other(u32),
}

impl StatusCode {
    #[must_use]
    pub fn from_u32(code: u32) -> Self {
        match code {
            0 => Self::Ok,
            1 => Self::Eof,
            2 => Self::NoSuchFile,
            3 => Self::PermissionDenied,
            4 => Self::Failure,
            5 => Self::BadMessage,
            6 => Self::NoConnection,
            7 => Self::ConnectionLost,
            8 => Self::OpUnsupported,
            other => Self::Other(other),
        }
    }

    #[must_use]
    pub fn to_u32(self) -> u32 {
        match self {
            Self::Ok => 0,
            Self::Eof => 1,
            Self::NoSuchFile => 2,
            Self::PermissionDenied => 3,
            Self::Failure => 4,
            Self::BadMessage => 5,
            Self::NoConnection => 6,
            Self::ConnectionLost => 7,
            Self::OpUnsupported => 8,
            Self::Other(other) => other,
        }
    }

    /// The error kind the binary reports a failed request with.
    #[must_use]
    pub fn kind(self) -> io::ErrorKind {
        match self {
            Self::Ok | Self::Failure | Self::Other(_) => io::ErrorKind::Other,
            Self::Eof => io::ErrorKind::UnexpectedEof,
            Self::NoSuchFile => io::ErrorKind::NotFound,
            Self::PermissionDenied => io::ErrorKind::PermissionDenied,
            Self::BadMessage => io::ErrorKind::InvalidData,
            Self::NoConnection | Self::ConnectionLost => io::ErrorKind::ConnectionAborted,
            Self::OpUnsupported => io::ErrorKind::Unsupported,
        }
    }
}

/// A `SSH_FXP_STATUS` reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub code: StatusCode,
    pub message: String,
}

impl Status {
    /// The status as an error: the kind its code maps to, with the
    /// server's message, or the kind's own text when the server sent
    /// none.
    #[must_use]
    pub fn into_error(self) -> io::Error {
        let kind = self.code.kind();
        if self.message.is_empty() {
            io::Error::from(kind)
        } else {
            io::Error::new(kind, self.message)
        }
    }
}

/// What a server answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Status(Status),
    Handle(Vec<u8>),
    Data(Vec<u8>),
    Name(Vec<Entry>),
    Attrs(Attrs),
    Extended(Vec<u8>),
}

/// The extensions a server's `version` offers that the client uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Extensions {
    pub posix_rename: bool,
    pub fsync: bool,
    pub limits: bool,
}

/// The `limits@openssh.com` reply; 0 means no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Limits {
    pub packet: u64,
    pub read: u64,
    pub write: u64,
    pub handles: u64,
}

/// A payload that is not a packet of the expected kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    Short,
    UnknownType(u8),
    Trailing(usize),
    BadText,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => f.write_str("sftp packet ends early"),
            Self::UnknownType(kind) => write!(f, "unknown sftp packet type {kind}"),
            Self::Trailing(len) => write!(f, "sftp packet has {len} bytes too many"),
            Self::BadText => f.write_str("sftp packet text is not UTF-8"),
        }
    }
}

impl Error for DecodeError {}

struct Writer(Vec<u8>);

impl Writer {
    fn packet(kind: u8) -> Self {
        let mut bytes = vec![0; 4];
        bytes.push(kind);
        Self(bytes)
    }

    fn u32(&mut self, value: u32) -> &mut Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    fn u64(&mut self, value: u64) -> &mut Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    fn bytes(&mut self, value: &[u8]) -> &mut Self {
        self.u32(len32(value.len()));
        self.0.extend_from_slice(value);
        self
    }

    fn attrs(&mut self, attrs: &Attrs) -> &mut Self {
        let mut flags = 0;
        if attrs.size.is_some() {
            flags |= ATTR_SIZE;
        }
        if attrs.uid_gid.is_some() {
            flags |= ATTR_UIDGID;
        }
        if attrs.permissions.is_some() {
            flags |= ATTR_PERMISSIONS;
        }
        if attrs.times.is_some() {
            flags |= ATTR_ACMODTIME;
        }
        if !attrs.extended.is_empty() {
            flags |= ATTR_EXTENDED;
        }
        self.u32(flags);
        if let Some(size) = attrs.size {
            self.u64(size);
        }
        if let Some((uid, gid)) = attrs.uid_gid {
            self.u32(uid).u32(gid);
        }
        if let Some(mode) = attrs.permissions {
            self.u32(mode);
        }
        if let Some((atime, mtime)) = attrs.times {
            self.u32(atime).u32(mtime);
        }
        if !attrs.extended.is_empty() {
            self.u32(len32(attrs.extended.len()));
            for (name, value) in &attrs.extended {
                self.bytes(name).bytes(value);
            }
        }
        self
    }

    fn finish(mut self) -> Vec<u8> {
        let len = len32(self.0.len() - 4);
        self.0[..4].copy_from_slice(&len.to_be_bytes());
        self.0
    }
}

/// Lengths above `u32::MAX` cannot be framed; [`crate::MAX_PACKET`] keeps
/// every real one far below.
fn len32(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        if self.0.len() < len {
            return Err(DecodeError::Short);
        }
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok((u64::from(self.u32()?) << 32) | u64::from(self.u32()?))
    }

    fn bytes(&mut self) -> Result<Vec<u8>, DecodeError> {
        let len = self.u32()? as usize;
        Ok(self.take(len)?.to_vec())
    }

    fn text(&mut self) -> Result<String, DecodeError> {
        String::from_utf8(self.bytes()?).map_err(|_| DecodeError::BadText)
    }

    fn attrs(&mut self) -> Result<Attrs, DecodeError> {
        let flags = self.u32()?;
        let mut attrs = Attrs::default();
        if flags & ATTR_SIZE != 0 {
            attrs.size = Some(self.u64()?);
        }
        if flags & ATTR_UIDGID != 0 {
            attrs.uid_gid = Some((self.u32()?, self.u32()?));
        }
        if flags & ATTR_PERMISSIONS != 0 {
            attrs.permissions = Some(self.u32()?);
        }
        if flags & ATTR_ACMODTIME != 0 {
            attrs.times = Some((self.u32()?, self.u32()?));
        }
        if flags & ATTR_EXTENDED != 0 {
            let count = self.u32()?;
            for _ in 0..count {
                attrs.extended.push((self.bytes()?, self.bytes()?));
            }
        }
        Ok(attrs)
    }

    fn end(&self) -> Result<(), DecodeError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::Trailing(self.0.len()))
        }
    }
}

/// The client's first packet.
#[must_use]
pub fn encode_init() -> Vec<u8> {
    let mut writer = Writer::packet(INIT);
    writer.u32(VERSION);
    writer.finish()
}

/// The version an `init` payload asks for.
///
/// # Errors
///
/// When `payload` is not an `init`.
pub fn decode_init(payload: &[u8]) -> Result<u32, DecodeError> {
    let mut reader = Reader(payload);
    match reader.u8()? {
        INIT => {}
        other => return Err(DecodeError::UnknownType(other)),
    }
    let version = reader.u32()?;
    reader.end()?;
    Ok(version)
}

/// A server's `version` packet offering `extensions`.
#[must_use]
pub fn encode_version(version: u32, extensions: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut writer = Writer::packet(VERSION_PACKET);
    writer.u32(version);
    for (name, data) in extensions {
        writer.bytes(name).bytes(data);
    }
    writer.finish()
}

/// The version a server speaks and the extensions it offers that the
/// client knows.
///
/// # Errors
///
/// When `payload` is not a `version`.
pub fn decode_version(payload: &[u8]) -> Result<(u32, Extensions), DecodeError> {
    let mut reader = Reader(payload);
    match reader.u8()? {
        VERSION_PACKET => {}
        other => return Err(DecodeError::UnknownType(other)),
    }
    let version = reader.u32()?;
    let mut extensions = Extensions::default();
    while !reader.0.is_empty() {
        let name = reader.bytes()?;
        reader.bytes()?;
        match name.as_slice() {
            n if n == POSIX_RENAME.as_bytes() => extensions.posix_rename = true,
            n if n == FSYNC.as_bytes() => extensions.fsync = true,
            n if n == LIMITS.as_bytes() => extensions.limits = true,
            _ => {}
        }
    }
    Ok((version, extensions))
}

/// `request` with `id`, length prefix included.
#[must_use]
pub fn encode_request(id: u32, request: &Request) -> Vec<u8> {
    let extended = |name: &str| {
        let mut writer = Writer::packet(EXTENDED);
        writer.u32(id).bytes(name.as_bytes());
        writer
    };
    let plain = |kind| {
        let mut writer = Writer::packet(kind);
        writer.u32(id);
        writer
    };
    let writer = match request {
        Request::Open { path, flags, attrs } => {
            let mut w = plain(OPEN);
            w.bytes(path).u32(flags.0).attrs(attrs);
            w
        }
        Request::Close { handle } => with_bytes(plain(CLOSE), handle),
        Request::Read {
            handle,
            offset,
            len,
        } => {
            let mut w = plain(READ);
            w.bytes(handle).u64(*offset).u32(*len);
            w
        }
        Request::Write {
            handle,
            offset,
            data,
        } => {
            let mut w = plain(WRITE);
            w.bytes(handle).u64(*offset).bytes(data);
            w
        }
        Request::Lstat { path } => with_bytes(plain(LSTAT), path),
        Request::Fstat { handle } => with_bytes(plain(FSTAT), handle),
        Request::Setstat { path, attrs } => {
            let mut w = plain(SETSTAT);
            w.bytes(path).attrs(attrs);
            w
        }
        Request::Fsetstat { handle, attrs } => {
            let mut w = plain(FSETSTAT);
            w.bytes(handle).attrs(attrs);
            w
        }
        Request::Opendir { path } => with_bytes(plain(OPENDIR), path),
        Request::Readdir { handle } => with_bytes(plain(READDIR), handle),
        Request::Remove { path } => with_bytes(plain(REMOVE), path),
        Request::Mkdir { path, attrs } => {
            let mut w = plain(MKDIR);
            w.bytes(path).attrs(attrs);
            w
        }
        Request::Rmdir { path } => with_bytes(plain(RMDIR), path),
        Request::Realpath { path } => with_bytes(plain(REALPATH), path),
        Request::Stat { path } => with_bytes(plain(STAT), path),
        Request::Rename { from, to } => {
            let mut w = plain(RENAME);
            w.bytes(from).bytes(to);
            w
        }
        Request::Readlink { path } => with_bytes(plain(READLINK), path),
        Request::PosixRename { from, to } => {
            let mut w = extended(POSIX_RENAME);
            w.bytes(from).bytes(to);
            w
        }
        Request::Fsync { handle } => with_bytes(extended(FSYNC), handle),
        Request::Limits => extended(LIMITS),
    };
    writer.finish()
}

fn with_bytes(mut writer: Writer, bytes: &[u8]) -> Writer {
    writer.bytes(bytes);
    writer
}

/// The id and request of a client's payload, as a server reads it.
///
/// # Errors
///
/// When `payload` is not a request this crate knows.
pub fn decode_request(payload: &[u8]) -> Result<(u32, Request), DecodeError> {
    let mut r = Reader(payload);
    let kind = r.u8()?;
    let id = r.u32()?;
    let request = match kind {
        OPEN => Request::Open {
            path: r.bytes()?,
            flags: OpenFlags(r.u32()?),
            attrs: r.attrs()?,
        },
        CLOSE => Request::Close { handle: r.bytes()? },
        READ => Request::Read {
            handle: r.bytes()?,
            offset: r.u64()?,
            len: r.u32()?,
        },
        WRITE => Request::Write {
            handle: r.bytes()?,
            offset: r.u64()?,
            data: r.bytes()?,
        },
        LSTAT => Request::Lstat { path: r.bytes()? },
        FSTAT => Request::Fstat { handle: r.bytes()? },
        SETSTAT => Request::Setstat {
            path: r.bytes()?,
            attrs: r.attrs()?,
        },
        FSETSTAT => Request::Fsetstat {
            handle: r.bytes()?,
            attrs: r.attrs()?,
        },
        OPENDIR => Request::Opendir { path: r.bytes()? },
        READDIR => Request::Readdir { handle: r.bytes()? },
        REMOVE => Request::Remove { path: r.bytes()? },
        MKDIR => Request::Mkdir {
            path: r.bytes()?,
            attrs: r.attrs()?,
        },
        RMDIR => Request::Rmdir { path: r.bytes()? },
        REALPATH => Request::Realpath { path: r.bytes()? },
        STAT => Request::Stat { path: r.bytes()? },
        RENAME => Request::Rename {
            from: r.bytes()?,
            to: r.bytes()?,
        },
        READLINK => Request::Readlink { path: r.bytes()? },
        EXTENDED => match r.text()?.as_str() {
            POSIX_RENAME => Request::PosixRename {
                from: r.bytes()?,
                to: r.bytes()?,
            },
            FSYNC => Request::Fsync { handle: r.bytes()? },
            LIMITS => Request::Limits,
            _ => return Err(DecodeError::UnknownType(EXTENDED)),
        },
        other => return Err(DecodeError::UnknownType(other)),
    };
    r.end()?;
    Ok((id, request))
}

/// `reply` to the request `id`, length prefix included.
#[must_use]
pub fn encode_reply(id: u32, reply: &Reply) -> Vec<u8> {
    let start = |kind| {
        let mut writer = Writer::packet(kind);
        writer.u32(id);
        writer
    };
    let writer = match reply {
        Reply::Status(status) => {
            let mut w = start(STATUS);
            w.u32(status.code.to_u32())
                .bytes(status.message.as_bytes())
                .bytes(b"");
            w
        }
        Reply::Handle(handle) => with_bytes(start(HANDLE), handle),
        Reply::Data(data) => with_bytes(start(DATA), data),
        Reply::Name(entries) => {
            let mut w = start(NAME);
            w.u32(len32(entries.len()));
            for entry in entries {
                w.bytes(&entry.name)
                    .bytes(&entry.long_name)
                    .attrs(&entry.attrs);
            }
            w
        }
        Reply::Attrs(attrs) => {
            let mut w = start(ATTRS);
            w.attrs(attrs);
            w
        }
        Reply::Extended(data) => {
            let mut w = start(EXTENDED_REPLY);
            w.0.extend_from_slice(data);
            w
        }
    };
    writer.finish()
}

/// The id and reply of a server's payload.
///
/// # Errors
///
/// When `payload` is not a reply.
pub fn decode_reply(payload: &[u8]) -> Result<(u32, Reply), DecodeError> {
    let mut r = Reader(payload);
    let kind = r.u8()?;
    let id = r.u32()?;
    let reply = match kind {
        STATUS => {
            let code = StatusCode::from_u32(r.u32()?);
            let (message, _) = if r.0.is_empty() {
                (String::new(), String::new())
            } else {
                (lossy_text(&r.bytes()?), lossy_text(&r.bytes()?))
            };
            Reply::Status(Status { code, message })
        }
        HANDLE => Reply::Handle(r.bytes()?),
        DATA => Reply::Data(r.bytes()?),
        NAME => {
            let count = r.u32()?;
            let mut entries = Vec::with_capacity((count as usize).min(r.0.len() / 13));
            for _ in 0..count {
                entries.push(Entry {
                    name: r.bytes()?,
                    long_name: r.bytes()?,
                    attrs: r.attrs()?,
                });
            }
            Reply::Name(entries)
        }
        ATTRS => Reply::Attrs(r.attrs()?),
        EXTENDED_REPLY => {
            let rest = r.0.to_vec();
            r.0 = &[];
            Reply::Extended(rest)
        }
        other => return Err(DecodeError::UnknownType(other)),
    };
    r.end()?;
    Ok((id, reply))
}

fn lossy_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The data of a `limits@openssh.com` reply.
///
/// # Errors
///
/// When `data` holds fewer than four numbers.
pub fn parse_limits(data: &[u8]) -> Result<Limits, DecodeError> {
    let mut r = Reader(data);
    Ok(Limits {
        packet: r.u64()?,
        read: r.u64()?,
        write: r.u64()?,
        handles: r.u64()?,
    })
}

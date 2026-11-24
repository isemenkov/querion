//! Remote projects over ssh: the backend every file read, save, stat and
//! listing of a Glyph goes through, local or the one target it was
//! started on.

pub(crate) mod client;
pub(crate) mod files;
pub(crate) mod ssh_config;
#[cfg(test)]
mod tests;
pub(crate) mod walk;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use glyph_core::Rope;
use glyph_editor::Encoding;
use glyph_remote::{Target, TargetPath};

pub(crate) use self::client::{Asker, Client, Spawn, State};
use crate::file::{self, Loaded, ReadAs, SaveError, Stamp};
use crate::walk::{Listed, Walk};

/// The experiment remote projects are behind.
pub(crate) const EXPERIMENT: &str = "ssh";

/// The host a remote Glyph works on.
#[derive(Debug, Clone)]
pub(crate) struct Remote {
    pub(crate) target: Target,
    pub(crate) client: Arc<Client>,
}

impl Remote {
    pub(crate) fn host(&self) -> &str {
        self.client.host()
    }

    fn session(&self) -> io::Result<Arc<client::Session>> {
        self.client.session()
    }
}

/// Where a Glyph's files are.
#[derive(Debug, Clone, Default)]
pub(crate) enum Backend {
    #[default]
    Local,
    Remote(Remote),
}

/// What a target names once connected: the working directory, the
/// project root and the file to open, if it names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) dir: PathBuf,
    pub(crate) root: PathBuf,
    pub(crate) file: Option<PathBuf>,
}

impl Backend {
    pub(crate) const fn remote(&self) -> Option<&Remote> {
        match self {
            Self::Local => None,
            Self::Remote(remote) => Some(remote),
        }
    }

    pub(crate) const fn is_remote(&self) -> bool {
        matches!(self, Self::Remote(_))
    }

    /// As `file::read`.
    pub(crate) fn read(&self, path: &Path, read_as: ReadAs) -> io::Result<Loaded> {
        match self {
            Self::Local => file::read(path, read_as),
            Self::Remote(remote) => {
                let session = remote.session()?;
                files::read(&session, path, read_as)
            }
        }
    }

    /// As `file::save`, or `file::save_over` with `force`.
    pub(crate) fn save(
        &self,
        path: &Path,
        text: &Rope,
        encoding: Encoding,
        expected: Option<Stamp>,
        force: bool,
    ) -> Result<Stamp, SaveError> {
        match (self, force) {
            (Self::Local, true) => file::save_over(path, text, encoding),
            (Self::Local, false) => file::save(path, text, encoding, expected),
            (Self::Remote(remote), _) => {
                let session = remote.session()?;
                files::save(&session, path, (text, encoding), expected, force)
            }
        }
    }

    /// The stamp of each file, `None` for a missing one; remote stats are
    /// pipelined.
    pub(crate) fn stamps(&self, paths: &[PathBuf]) -> Vec<io::Result<Option<Stamp>>> {
        let missing = |result: io::Result<Stamp>| match result {
            Ok(stamp) => Ok(Some(stamp)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        };
        match self {
            Self::Local => paths
                .iter()
                .map(|path| missing(std::fs::metadata(path).map(|meta| Stamp::of(&meta))))
                .collect(),
            Self::Remote(remote) => match remote.session() {
                Ok(session) => files::stat_many(&session, paths)
                    .into_iter()
                    .map(|attrs| missing(attrs.map(|attrs| Stamp::of_attrs(&attrs))))
                    .collect(),
                Err(err) => paths
                    .iter()
                    .map(|_| Err(io::Error::new(err.kind(), err.to_string())))
                    .collect(),
            },
        }
    }

    /// The file picker's listing.
    pub(crate) fn walk(
        &self,
        walk: &Walk,
        stop: &AtomicBool,
        deliver: impl FnMut(Listed),
    ) -> Listed {
        match self {
            Self::Local => walk.run(stop, deliver),
            Self::Remote(remote) => match remote.session() {
                Ok(session) => walk::run(&session, walk, stop, deliver),
                Err(err) => walk.failed(err.to_string()),
            },
        }
    }

    /// A directory's entries: name, whether it is a directory, and
    /// whether it is a symlink, `.` and `..` left out.
    pub(crate) fn read_dir(&self, dir: &Path) -> io::Result<Vec<DirItem>> {
        match self {
            Self::Local => std::fs::read_dir(dir)?
                .map(|entry| {
                    let entry = entry?;
                    let kind = entry.file_type()?;
                    let is_dir = kind.is_dir() || (kind.is_symlink() && entry.path().is_dir());
                    Ok(DirItem {
                        name: entry.file_name(),
                        is_dir,
                        is_symlink: kind.is_symlink(),
                    })
                })
                .collect(),
            Self::Remote(remote) => {
                let session = remote.session()?;
                let entries = files::read_dir(&session, dir)?;
                let links: Vec<PathBuf> = entries
                    .iter()
                    .filter(|entry| entry.attrs.is_symlink())
                    .map(|entry| dir.join(client::path_of(entry.name.clone())))
                    .collect();
                let mut linked = files::stat_many(&session, &links).into_iter();
                Ok(entries
                    .into_iter()
                    .map(|entry| {
                        let is_symlink = entry.attrs.is_symlink();
                        let is_dir = if is_symlink {
                            linked
                                .next()
                                .is_some_and(|attrs| attrs.is_ok_and(|a| a.is_dir()))
                        } else {
                            entry.attrs.is_dir()
                        };
                        DirItem {
                            name: client::path_of(entry.name).into_os_string(),
                            is_dir,
                            is_symlink,
                        }
                    })
                    .collect())
            }
        }
    }

    /// Where `target` points on its host, once connected.
    pub(crate) fn place(remote: &Remote) -> io::Result<Place> {
        let session = remote.session()?;
        let wanted = remote.target.path.resolve(&session.home);
        let (dir, file) = match files::stat(&session, &wanted) {
            Ok(attrs) if attrs.is_dir() => (session.realpath(&wanted)?, None),
            Ok(_) => {
                let real = session.realpath(&wanted)?;
                let parent = real.parent().unwrap_or(Path::new("/")).to_path_buf();
                (parent, Some(real))
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let parent = wanted.parent().unwrap_or(Path::new("/"));
                (session.realpath(parent)?, Some(wanted.clone()))
            }
            Err(err) => return Err(err),
        };
        let root = files::project_root(&session, &dir);
        Ok(Place { dir, root, file })
    }
}

/// An entry of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirItem {
    pub(crate) name: std::ffi::OsString,
    pub(crate) is_dir: bool,
    pub(crate) is_symlink: bool,
}

/// A target's printed form without its path, the key of its sessions
/// and recovery entries.
pub(crate) fn authority(target: &Target) -> String {
    target
        .with_path(TargetPath::Home(PathBuf::new()))
        .authority()
}

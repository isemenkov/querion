//! Moving entries to the trash of the freedesktop.org Trash specification
//! through the `trash` crate, one entry per call so a batch knows what
//! was done. Before the call an entry is checked: a mount point, the
//! trash itself and an entry whose trash would need a copy across file
//! systems that cannot hold its special files are refused here.

use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use log::debug;

use crate::file_op::reason;

#[derive(Debug)]
pub(crate) enum TrashError {
    /// No trash can take the entry; deleting it for good may be offered.
    NoTrash(String),
    /// The entry must not go to the trash.
    Refused(String),
    Io(io::Error),
}

/// Moves `path` to the trash, a link as the link.
///
/// # Errors
///
/// When the entry is missing, refused or no trash takes it.
pub(crate) fn trash(path: &Path) -> Result<(), TrashError> {
    let meta = fs::symlink_metadata(path).map_err(TrashError::Io)?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| TrashError::Refused("the root is not trashed".to_owned()))?;
    let parent_dev = fs::metadata(parent).map_err(TrashError::Io)?.dev();
    if meta.is_dir() && meta.dev() != parent_dev {
        return Err(TrashError::Refused(
            "a mount point is not trashed".to_owned(),
        ));
    }
    let home = home_trash();
    if let Some(home) = &home
        && (path.starts_with(home) || home.starts_with(path))
    {
        return Err(TrashError::Refused(
            "the trash itself is not trashed".to_owned(),
        ));
    }
    let home_dev = home.as_deref().and_then(existing_dev);
    if meta.is_dir() && home_dev != Some(parent_dev) && holds_special(path) {
        return Err(TrashError::NoTrash(
            "it holds special files and its trash may be on another file system".to_owned(),
        ));
    }
    trash::delete(path).map_err(|err| classify(path, err))
}

/// The home trash, `$XDG_DATA_HOME/Trash` or `~/.local/share/Trash`.
fn home_trash() -> Option<PathBuf> {
    let absolute = |name: &str| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("XDG_DATA_HOME")
        .map(|data| data.join("Trash"))
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share/Trash")))
}

/// The device of `path`, or of the nearest directory above it that
/// exists.
fn existing_dev(path: &Path) -> Option<u64> {
    path.ancestors()
        .find_map(|path| fs::metadata(path).ok())
        .map(|meta| meta.dev())
}

/// Whether a socket, device or pipe lies at or below `path`, links not
/// followed.
fn holds_special(path: &Path) -> bool {
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_type().is_ok_and(|kind| {
            if kind.is_dir() {
                holds_special(&entry.path())
            } else {
                !kind.is_file() && !kind.is_symlink()
            }
        })
    })
}

/// An error about the entry itself is the operation's; one about a trash
/// folder means no trash takes it.
fn classify(path: &Path, err: trash::Error) -> TrashError {
    debug!("cannot trash {}: {err:?}", path.display());
    match err {
        trash::Error::FileSystem {
            path: failed,
            source,
        } => {
            if failed == path {
                TrashError::Io(source)
            } else {
                TrashError::NoTrash(reason(&source))
            }
        }
        trash::Error::TargetedRoot => TrashError::Refused("the root is not trashed".to_owned()),
        trash::Error::CouldNotAccess { .. } | trash::Error::CanonicalizePath { .. } => {
            TrashError::Io(io::Error::from(io::ErrorKind::NotFound))
        }
        other => TrashError::NoTrash(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;
    use std::process::Command;

    use super::*;
    use crate::test_dir::TestDir;

    const INNER: &str = "GLYPH_TRASH_TEST_DIR";

    /// Runs `name`, an ignored test, in a process of its own with the
    /// home trash under a fresh directory, as the crate reads it from the
    /// environment.
    fn in_own_process(name: &str) {
        let dir = TestDir::new("trash");
        let exe = env::current_exe().unwrap_or_else(|err| panic!("{err}"));
        let status = Command::new(exe)
            .args(["--exact", name, "--include-ignored", "--test-threads=1"])
            .env("XDG_DATA_HOME", dir.path().join("data"))
            .env(INNER, dir.path())
            .status()
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(status.success(), "{name} failed");
    }

    fn inner_dir() -> Option<PathBuf> {
        env::var_os(INNER).map(PathBuf::from)
    }

    #[test]
    fn entries_go_to_the_home_trash() {
        in_own_process("trash::tests::entries_go_to_the_home_trash_inner");
    }

    #[test]
    #[ignore = "run by entries_go_to_the_home_trash"]
    fn entries_go_to_the_home_trash_inner() {
        let Some(dir) = inner_dir() else {
            return;
        };
        let work = dir.join("work dir");
        assert!(fs::create_dir_all(work.join("a")).is_ok());
        assert!(fs::create_dir_all(work.join("b")).is_ok());
        assert!(fs::write(work.join("a/same.rs"), "one").is_ok());
        assert!(fs::write(work.join("b/same.rs"), "two").is_ok());
        let target = work.join("target.rs");
        assert!(fs::write(&target, "kept").is_ok());
        assert!(symlink(&target, work.join("link")).is_ok());
        for path in ["a/same.rs", "b/same.rs", "link"] {
            assert!(trash(&work.join(path)).is_ok(), "{path}");
            assert!(fs::symlink_metadata(work.join(path)).is_err(), "{path}");
        }
        let trash = dir.join("data/Trash");
        let mut files: Vec<String> = fs::read_dir(trash.join("files"))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        assert_eq!(files, ["link", "same.rs", "same.rs.2"]);
        assert!(fs::symlink_metadata(trash.join("files/link")).is_ok_and(|meta| meta.is_symlink()));
        assert_eq!(fs::read_to_string(&target).ok().as_deref(), Some("kept"));
        let info = fs::read_to_string(trash.join("info/same.rs.trashinfo")).unwrap_or_default();
        let encoded = work
            .join("a/same.rs")
            .display()
            .to_string()
            .replace(' ', "%20");
        assert!(info.starts_with("[Trash Info]\n"), "{info}");
        assert!(info.contains(&format!("Path={encoded}\n")), "{info}");
        let date = info
            .lines()
            .find_map(|line| line.strip_prefix("DeletionDate="))
            .unwrap_or_default();
        assert_eq!(date.len(), "2026-01-01T00:00:00".len(), "{info}");
        assert_eq!(date.as_bytes()[10], b'T', "{info}");
    }

    #[test]
    fn a_mount_point_and_the_root_are_refused() {
        assert!(matches!(
            trash(Path::new("/proc")),
            Err(TrashError::Refused(_))
        ));
        assert!(matches!(trash(Path::new("/")), Err(TrashError::Refused(_))));
    }

    #[test]
    fn the_trash_itself_is_refused() {
        in_own_process("trash::tests::the_trash_itself_is_refused_inner");
    }

    #[test]
    #[ignore = "run by the_trash_itself_is_refused"]
    fn the_trash_itself_is_refused_inner() {
        let Some(dir) = inner_dir() else {
            return;
        };
        let inside = dir.join("data/Trash/files");
        assert!(fs::create_dir_all(&inside).is_ok());
        assert!(matches!(trash(&inside), Err(TrashError::Refused(_))));
        assert!(inside.is_dir());
    }

    #[test]
    fn special_files_are_found_below() {
        let dir = TestDir::new("trash-special");
        assert!(fs::create_dir_all(dir.path().join("a/b")).is_ok());
        assert!(!holds_special(dir.path()));
        let socket = UnixListener::bind(dir.path().join("a/b/sock"));
        assert!(socket.is_ok());
        assert!(holds_special(dir.path()));
    }

    #[test]
    fn errors_about_a_trash_folder_mean_no_trash() {
        let entry = Path::new("/w/a.rs");
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let own = classify(
            entry,
            trash::Error::FileSystem {
                path: entry.to_path_buf(),
                source: denied(),
            },
        );
        assert!(matches!(own, TrashError::Io(_)));
        let folder = classify(
            entry,
            trash::Error::FileSystem {
                path: PathBuf::from("/w/.Trash-1000"),
                source: denied(),
            },
        );
        assert!(matches!(folder, TrashError::NoTrash(reason) if reason == "permission denied"));
    }
}

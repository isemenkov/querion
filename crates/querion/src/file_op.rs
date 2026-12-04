//! The explorer's file operations, carried out on a worker one batch at
//! a time. Nothing is ever written over: files are made with
//! `create_new`, directories with `mkdir` and moves use
//! `renameat2(RENAME_NOREPLACE)`. A source is removed only after its
//! copy fully succeeded.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use querion_editor::file_ops::rewrite;
use querion_editor::{DocumentId, FileOp, FileOpFailure, FileOpsOutcome};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;

use crate::file::Stamp;
use crate::trash::{self, TrashError};

/// One batch the editor asked for, with the open documents' paths, whose
/// files are stamped again where they moved.
#[derive(Debug, Clone)]
pub(crate) struct FileOpJob {
    pub(crate) op: u64,
    pub(crate) ops: Vec<FileOp>,
    pub(crate) docs: Vec<(DocumentId, PathBuf)>,
}

#[derive(Debug)]
pub(crate) struct FileOpDone {
    pub(crate) op: u64,
    pub(crate) outcome: FileOpsOutcome,
    /// The documents whose file moved, at its new path, with its stamp.
    pub(crate) stamps: Vec<(DocumentId, PathBuf, Stamp)>,
}

impl FileOpJob {
    /// Carries the batch out; `says` is given the operations done before
    /// each.
    pub(crate) fn run(self, says: impl Fn(&[FileOp], usize)) -> FileOpDone {
        let mut outcome = FileOpsOutcome::default();
        for (done, op) in self.ops.iter().enumerate() {
            if done > 0 {
                says(&self.ops, done);
            }
            match carry(op, &mut outcome.skipped) {
                Ok(()) => outcome.done.push(op.clone()),
                Err(failure) => {
                    outcome.failed = Some(failure);
                    break;
                }
            }
        }
        let stamps = stamps(&self.docs, &outcome.done);
        FileOpDone {
            op: self.op,
            outcome,
            stamps,
        }
    }

    /// The batch failed before anything was done.
    pub(crate) fn failed(&self, message: String) -> FileOpDone {
        FileOpDone {
            op: self.op,
            outcome: FileOpsOutcome {
                failed: Some(FileOpFailure::new(message)),
                ..FileOpsOutcome::default()
            },
            stamps: Vec::new(),
        }
    }
}

/// Each document's path through the done moves, stamped where it ended.
fn stamps(docs: &[(DocumentId, PathBuf)], done: &[FileOp]) -> Vec<(DocumentId, PathBuf, Stamp)> {
    docs.iter()
        .filter_map(|(id, path)| {
            let mut now = path.clone();
            for (from, to) in done.iter().filter_map(FileOp::moved) {
                if let Some(moved) = rewrite(&now, from, to) {
                    now = moved;
                }
            }
            if &now == path {
                return None;
            }
            let meta = fs::metadata(&now).ok()?;
            Some((*id, now, Stamp::of(&meta)))
        })
        .collect()
}

/// Each `Copy` or `Move` whose target is a directory that exists, other
/// than its source, goes inside it under the source's name.
pub(crate) fn resolve(ops: Vec<FileOp>) -> Vec<FileOp> {
    ops.into_iter()
        .map(|op| match op {
            FileOp::Copy { from, to } => {
                let to = into_dir(&from, to);
                FileOp::Copy { from, to }
            }
            FileOp::Move { from, to } => {
                let to = into_dir(&from, to);
                FileOp::Move { from, to }
            }
            op => op,
        })
        .collect()
}

fn into_dir(from: &Path, to: PathBuf) -> PathBuf {
    match from.file_name() {
        Some(name) if to != from && to.is_dir() => to.join(name),
        _ => to,
    }
}

fn carry(op: &FileOp, skipped: &mut Vec<PathBuf>) -> Result<(), FileOpFailure> {
    match op {
        FileOp::Create { path, dir } => {
            make_parents(path)?;
            let made = if *dir {
                fs::create_dir(path)
            } else {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .map(drop)
            };
            made.map_err(|err| failure(path, &err))
        }
        FileOp::Rename { from, to } | FileOp::Move { from, to } => {
            inside_itself(from, to)?;
            fs::symlink_metadata(from).map_err(|err| failure(from, &err))?;
            make_parents(to)?;
            move_entry(from, to)
        }
        FileOp::Copy { from, to } => {
            inside_itself(from, to)?;
            make_parents(to)?;
            copy_top(from, to, skipped)
        }
        FileOp::Trash { path } => trash::trash(path).map_err(|err| match err {
            TrashError::NoTrash(reason) => FileOpFailure {
                message: reason,
                no_trash: true,
            },
            TrashError::Refused(reason) => FileOpFailure::new(reason),
            TrashError::Io(err) => failure(path, &err),
        }),
        FileOp::Remove { path } => remove_tree(path).map_err(|err| failure(path, &err)),
    }
}

fn inside_itself(from: &Path, to: &Path) -> Result<(), FileOpFailure> {
    if to.starts_with(from) {
        return Err(FileOpFailure::new("it cannot go inside itself"));
    }
    Ok(())
}

fn make_parents(path: &Path) -> Result<(), FileOpFailure> {
    match path.parent() {
        Some(parent) => fs::create_dir_all(parent).map_err(|err| failure(parent, &err)),
        None => Ok(()),
    }
}

/// A rename that never replaces `to`; across file systems a copy, then
/// the source removed. Where the file system has no such rename a file is
/// linked and unlinked and a directory refused.
fn move_entry(from: &Path, to: &Path) -> Result<(), FileOpFailure> {
    let errno = match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => return Ok(()),
        Err(errno) => errno,
    };
    if errno == Errno::XDEV {
        return move_across(from, to);
    }
    if matches!(errno, Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) {
        let meta = fs::symlink_metadata(from).map_err(|err| failure(from, &err))?;
        if meta.is_dir() {
            return Err(FileOpFailure::new(
                "this file system cannot move a directory without the risk of replacing one",
            ));
        }
        fs::hard_link(from, to).map_err(|err| failure(to, &err))?;
        return fs::remove_file(from).map_err(|err| {
            FileOpFailure::new(format!(
                "linked as {} but cannot remove it here: {}",
                name(to),
                reason(&err)
            ))
        });
    }
    Err(failure(to, &io::Error::from(errno)))
}

/// Copies, then removes the source once the whole copy is made; a copy
/// that failed or left out special files is removed again and the
/// source stays.
fn move_across(from: &Path, to: &Path) -> Result<(), FileOpFailure> {
    let mut skipped = Vec::new();
    copy_top(from, to, &mut skipped)?;
    if !skipped.is_empty() {
        remove_tree(to).ok();
        return Err(FileOpFailure::new(format!(
            "it holds special files that cannot move to another file system: {}",
            skipped
                .iter()
                .map(|path| name(path))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    remove_tree(from).map_err(|err| {
        FileOpFailure::new(format!(
            "copied to {} but cannot remove it here: {}",
            to.display(),
            reason(&err)
        ))
    })
}

/// Copies `from` to `to`, which must not exist; on a failure after `to`
/// was made, what was made goes again.
fn copy_top(from: &Path, to: &Path, skipped: &mut Vec<PathBuf>) -> Result<(), FileOpFailure> {
    let meta = fs::symlink_metadata(from).map_err(|err| failure(from, &err))?;
    let kind = meta.file_type();
    if !kind.is_file() && !kind.is_dir() && !kind.is_symlink() {
        return Err(FileOpFailure::new("not a file, directory or link"));
    }
    match copy_entry(from, to, skipped) {
        Ok(()) => Ok(()),
        Err(Copy { path, err, made }) => {
            if made {
                remove_tree(to).ok();
            }
            Err(failure(&path, &err))
        }
    }
}

/// Where a copy failed, and whether its top entry was made by then.
struct Copy {
    path: PathBuf,
    err: io::Error,
    made: bool,
}

/// Links as links, directories recursively, files with their
/// permissions; sockets, devices and pipes are left out and named.
fn copy_entry(from: &Path, to: &Path, skipped: &mut Vec<PathBuf>) -> Result<(), Copy> {
    let at = |path: &Path, made: bool| {
        let path = path.to_path_buf();
        move |err| Copy { path, err, made }
    };
    let meta = fs::symlink_metadata(from).map_err(at(from, false))?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        let target = fs::read_link(from).map_err(at(from, false))?;
        return symlink(target, to).map_err(at(to, false));
    }
    if kind.is_dir() {
        fs::create_dir(to).map_err(at(to, false))?;
        let entries = fs::read_dir(from).map_err(at(from, true))?;
        for entry in entries {
            let entry = entry.map_err(at(from, true))?;
            copy_entry(&entry.path(), &to.join(entry.file_name()), skipped)
                .map_err(|copy| Copy { made: true, ..copy })?;
        }
        return fs::set_permissions(to, meta.permissions()).map_err(at(to, true));
    }
    if !kind.is_file() {
        skipped.push(from.to_path_buf());
        return Ok(());
    }
    let mut source = File::open(from).map_err(at(from, false))?;
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(meta.mode() & 0o7777)
        .open(to)
        .map_err(at(to, false))?;
    io::copy(&mut source, &mut target).map_err(at(from, true))?;
    target.sync_all().map_err(at(to, true))?;
    fs::set_permissions(to, fs::Permissions::from_mode(meta.mode() & 0o7777)).map_err(at(to, true))
}

/// Removes a file or link, or a directory with everything in it; a link
/// to a directory goes as the link.
fn remove_tree(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// An error as the message says it: lower case, no error number.
pub(crate) fn reason(err: &io::Error) -> String {
    let text = err.to_string();
    let text = text
        .split_once(" (os error")
        .map_or(text.as_str(), |(text, _)| text);
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

fn failure(path: &Path, err: &io::Error) -> FileOpFailure {
    FileOpFailure::new(if err.kind() == io::ErrorKind::AlreadyExists {
        format!("{} already exists", name(path))
    } else {
        reason(err)
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;
    use crate::test_dir::TestDir;

    fn run(ops: Vec<FileOp>) -> FileOpsOutcome {
        FileOpJob {
            op: 1,
            ops,
            docs: Vec::new(),
        }
        .run(|_, _| ())
        .outcome
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            assert!(fs::create_dir_all(parent).is_ok());
        }
        assert!(fs::write(path, text).is_ok());
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
    }

    #[test]
    fn files_and_directories_are_made_with_their_parents() {
        let dir = TestDir::new("file-op-create");
        let file = dir.path().join("a/b/c.rs");
        let sub = dir.path().join("d/e");
        let outcome = run(vec![
            FileOp::Create {
                path: file.clone(),
                dir: false,
            },
            FileOp::Create {
                path: sub.clone(),
                dir: true,
            },
        ]);
        assert_eq!(outcome.failed, None);
        assert_eq!(outcome.done.len(), 2);
        assert_eq!(read(&file), "");
        assert!(sub.is_dir());
    }

    #[test]
    fn an_existing_entry_is_never_written_over() {
        let dir = TestDir::new("file-op-exists");
        let a = dir.path().join("a.rs");
        let b = dir.path().join("b.rs");
        write(&a, "a");
        write(&b, "b");
        for op in [
            FileOp::Create {
                path: a.clone(),
                dir: false,
            },
            FileOp::Rename {
                from: a.clone(),
                to: b.clone(),
            },
            FileOp::Copy {
                from: a.clone(),
                to: b.clone(),
            },
            FileOp::Move {
                from: a.clone(),
                to: b.clone(),
            },
        ] {
            let outcome = run(vec![op.clone()]);
            let failed = outcome.failed.unwrap_or_else(|| panic!("{op:?}"));
            assert!(failed.message.ends_with("already exists"), "{failed:?}");
            assert_eq!(read(&a), "a");
            assert_eq!(read(&b), "b");
        }
    }

    #[test]
    fn a_rename_moves_the_file_and_makes_missing_parents() {
        let dir = TestDir::new("file-op-rename");
        let a = dir.path().join("a.rs");
        let to = dir.path().join("sub/deeper/a.rs");
        write(&a, "text");
        let outcome = run(vec![FileOp::Move {
            from: a.clone(),
            to: to.clone(),
        }]);
        assert_eq!(outcome.failed, None);
        assert!(!a.exists());
        assert_eq!(read(&to), "text");
    }

    #[test]
    fn copies_keep_trees_links_and_permissions_and_skip_special_files() {
        let dir = TestDir::new("file-op-copy");
        let src = dir.path().join("src");
        write(&src.join("a.rs"), "a");
        write(&src.join("inner/b.rs"), "b");
        assert!(fs::set_permissions(src.join("a.rs"), fs::Permissions::from_mode(0o751)).is_ok());
        assert!(symlink("a.rs", src.join("link")).is_ok());
        assert!(symlink("gone", src.join("dangling")).is_ok());
        let socket = UnixListener::bind(src.join("sock"));
        assert!(socket.is_ok());
        let to = dir.path().join("copy");
        let outcome = run(vec![FileOp::Copy {
            from: src.clone(),
            to: to.clone(),
        }]);
        assert_eq!(outcome.failed, None);
        assert_eq!(outcome.skipped, vec![src.join("sock")]);
        assert_eq!(read(&to.join("a.rs")), "a");
        assert_eq!(read(&to.join("inner/b.rs")), "b");
        let mode = fs::metadata(to.join("a.rs")).map(|meta| meta.mode() & 0o777);
        assert_eq!(mode.ok(), Some(0o751));
        assert_eq!(
            fs::read_link(to.join("link")).ok(),
            Some(PathBuf::from("a.rs"))
        );
        assert_eq!(
            fs::read_link(to.join("dangling")).ok(),
            Some(PathBuf::from("gone"))
        );
        assert!(!to.join("sock").exists());
        assert_eq!(read(&src.join("a.rs")), "a");
    }

    #[test]
    fn a_link_moves_as_the_link() {
        let dir = TestDir::new("file-op-link");
        let target = dir.path().join("target");
        write(&target.join("kept.rs"), "kept");
        let link = dir.path().join("link");
        assert!(symlink(&target, &link).is_ok());
        let to = dir.path().join("moved");
        let outcome = run(vec![FileOp::Move {
            from: link,
            to: to.clone(),
        }]);
        assert_eq!(outcome.failed, None);
        assert_eq!(fs::read_link(&to).ok(), Some(target.clone()));
        assert_eq!(read(&target.join("kept.rs")), "kept");
    }

    #[test]
    fn a_directory_cannot_go_inside_itself() {
        let dir = TestDir::new("file-op-itself");
        let src = dir.path().join("src");
        write(&src.join("a.rs"), "a");
        for op in [
            FileOp::Copy {
                from: src.clone(),
                to: src.join("sub/src"),
            },
            FileOp::Move {
                from: src.clone(),
                to: src.join("src"),
            },
        ] {
            let outcome = run(vec![op]);
            assert_eq!(
                outcome.failed.map(|failed| failed.message),
                Some("it cannot go inside itself".to_owned())
            );
        }
        assert_eq!(read(&src.join("a.rs")), "a");
        assert!(!src.join("sub").exists());
    }

    #[test]
    fn a_batch_stops_at_the_first_error() {
        let dir = TestDir::new("file-op-batch");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        let c = dir.path().join("c");
        write(&a, "a");
        write(&c, "c");
        let out = dir.path().join("out");
        let outcome = run(vec![
            FileOp::Move {
                from: a.clone(),
                to: out.join("a"),
            },
            FileOp::Move {
                from: b.clone(),
                to: out.join("b"),
            },
            FileOp::Move {
                from: c.clone(),
                to: out.join("c"),
            },
        ]);
        assert_eq!(outcome.done.len(), 1);
        assert!(outcome.failed.is_some());
        assert_eq!(read(&out.join("a")), "a");
        assert_eq!(read(&c), "c");
    }

    #[test]
    fn a_move_across_file_systems_copies_then_removes_the_source() {
        let dir = TestDir::new("file-op-across");
        let src = dir.path().join("src");
        write(&src.join("a.rs"), "a");
        let to = dir.path().join("to");
        assert_eq!(move_across(&src, &to), Ok(()));
        assert!(!src.exists());
        assert_eq!(read(&to.join("a.rs")), "a");
    }

    #[test]
    fn a_move_across_file_systems_keeps_a_source_with_special_files() {
        let dir = TestDir::new("file-op-across-special");
        let src = dir.path().join("src");
        write(&src.join("a.rs"), "a");
        let socket = UnixListener::bind(src.join("sock"));
        assert!(socket.is_ok());
        let to = dir.path().join("to");
        let failed = move_across(&src, &to).err().map(|failed| failed.message);
        assert_eq!(
            failed.as_deref(),
            Some("it holds special files that cannot move to another file system: sock")
        );
        assert_eq!(read(&src.join("a.rs")), "a");
        assert!(!to.exists());
    }

    #[test]
    fn a_failed_copy_removes_what_it_made_and_nothing_else() {
        let dir = TestDir::new("file-op-copy-fail");
        let src = dir.path().join("src");
        write(&src.join("a.rs"), "a");
        write(&src.join("locked/b.rs"), "b");
        assert!(fs::set_permissions(src.join("locked"), fs::Permissions::from_mode(0o000)).is_ok());
        let to = dir.path().join("to");
        let outcome = run(vec![FileOp::Copy {
            from: src.clone(),
            to: to.clone(),
        }]);
        assert!(fs::set_permissions(src.join("locked"), fs::Permissions::from_mode(0o755)).is_ok());
        if rustix::process::geteuid().is_root() {
            return;
        }
        assert!(outcome.failed.is_some());
        assert!(!to.exists());
        assert_eq!(read(&src.join("locked/b.rs")), "b");
    }

    #[test]
    fn directory_targets_take_the_source_name_inside() {
        let dir = TestDir::new("file-op-resolve");
        let a = dir.path().join("a.rs");
        let sub = dir.path().join("sub");
        assert!(fs::create_dir(&sub).is_ok());
        let ops = resolve(vec![
            FileOp::Move {
                from: a.clone(),
                to: sub.clone(),
            },
            FileOp::Copy {
                from: a.clone(),
                to: dir.path().join("new.rs"),
            },
        ]);
        assert_eq!(
            ops,
            vec![
                FileOp::Move {
                    from: a.clone(),
                    to: sub.join("a.rs"),
                },
                FileOp::Copy {
                    from: a,
                    to: dir.path().join("new.rs"),
                },
            ]
        );
    }

    #[test]
    fn moved_documents_are_stamped_at_their_new_path() {
        let dir = TestDir::new("file-op-stamps");
        let src = dir.path().join("src");
        write(&src.join("a.rs"), "a");
        let mut editor = querion_editor::Editor::new();
        let one = editor.open_document(querion_core::Rope::new(), None);
        let two = editor.open_document(querion_core::Rope::new(), None);
        let docs = vec![(one, src.join("a.rs")), (two, dir.path().join("other.rs"))];
        let done = FileOpJob {
            op: 3,
            ops: vec![FileOp::Rename {
                from: src.clone(),
                to: dir.path().join("lib"),
            }],
            docs,
        }
        .run(|_, _| ());
        assert_eq!(done.op, 3);
        let moved: Vec<(DocumentId, PathBuf)> = done
            .stamps
            .into_iter()
            .map(|(id, path, _)| (id, path))
            .collect();
        assert_eq!(moved, vec![(one, dir.path().join("lib/a.rs"))]);
    }

    #[test]
    fn errors_read_as_the_message_says_them() {
        let err = io::Error::from_raw_os_error(13);
        assert_eq!(reason(&err), "permission denied");
    }
}

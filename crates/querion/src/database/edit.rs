use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process;

use querion_config::{DatabaseEdit, Databases};
use querion_core::Rope;
use querion_editor::{Editor, Encoding};

use crate::file::{self, SaveError, Stamp};

/// Reads and edits before a change in between is an error.
const TRIES: usize = 2;
const CHANGED: &str = "databases.toml changed while it was being written; try again";

/// Writes `edit` into the `databases.toml` at `path`: read with its stamp,
/// edited, and saved only if the file is still the one read; a change in
/// between reads and edits it once more. A file with errors is never
/// touched, and a new one is made with mode `0600`.
///
/// # Errors
///
/// The message to show.
pub(crate) fn write(path: &Path, edit: &DatabaseEdit) -> Result<(), String> {
    write_between(path, edit, &mut || {})
}

/// `write`, with `between` run after each read, before the save.
fn write_between(
    path: &Path,
    edit: &DatabaseEdit,
    between: &mut dyn FnMut(),
) -> Result<(), String> {
    for _ in 0..TRIES {
        let (source, stamp) =
            read(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        let text = Databases::edit(source.as_deref(), path, edit).map_err(|err| err.to_string())?;
        if source.as_deref() == Some(text.as_str()) {
            return Ok(());
        }
        between();
        let saved = match stamp {
            Some(stamp) => file::save(path, &Rope::from_str(&text), Encoding::Utf8, Some(stamp)),
            None => make(path, &text),
        };
        match saved {
            Ok(_) => return Ok(()),
            Err(SaveError::Changed) => {}
            Err(SaveError::Io(err)) => {
                return Err(format!("cannot write {}: {err}", path.display()));
            }
        }
    }
    Err(CHANGED.to_owned())
}

/// Whether a document of the file at `path`, or of a link to it, has
/// unsaved changes in `editor`.
pub(crate) fn unsaved(editor: &Editor, path: &Path) -> bool {
    let real = fs::canonicalize(path).ok();
    editor.documents().any(|(_, document)| {
        document.is_modified()
            && document.path().is_some_and(|at| {
                at == path
                    || real
                        .as_deref()
                        .is_some_and(|real| fs::canonicalize(at).is_ok_and(|at| at == real))
            })
    })
}

/// The file's text and stamp, both `None` when there is none.
fn read(path: &Path) -> io::Result<(Option<String>, Option<Stamp>)> {
    match fs::metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((None, None)),
        Err(err) => return Err(err),
        Ok(meta) => file::regular(&meta)?,
    }
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    file::regular(&meta)?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok((Some(text), Some(Stamp::of(&meta))))
}

/// Makes the file at `path` with `text`, mode `0600`, unless one is there
/// by now: written beside it first, then linked in place, so a reader never
/// sees part of it.
fn make(path: &Path, text: &str) -> Result<Stamp, SaveError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = temp_path(path);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&temp, path));
    let _ = fs::remove_file(&temp);
    match written {
        Ok(()) => Ok(Stamp::of(&fs::metadata(path)?)),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Err(SaveError::Changed),
        Err(err) => Err(SaveError::Io(err)),
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.querion-{}-new", process::id()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use querion_config::{CommitMode, Connection, Place};

    use super::*;
    use crate::test_dir::TestDir;

    fn sqlite(name: &str) -> Connection {
        Connection {
            name: name.to_owned(),
            place: Place::Sqlite {
                path: format!("/{name}.db"),
            },
            read_only: false,
            commit: CommitMode::Manual,
            projects: None,
        }
    }

    fn add(name: &str) -> DatabaseEdit {
        DatabaseEdit::Add(sqlite(name))
    }

    #[test]
    fn a_missing_file_is_made_private() {
        let dir = TestDir::new("db-edit");
        let path = dir.path().join("querion/databases.toml");
        assert_eq!(write(&path, &add("a")), Ok(()));
        let text = fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            text,
            "[connections.a]\nengine = \"sqlite\"\npath = \"/a.db\"\n"
        );
        let mode = fs::metadata(&path).map(|meta| meta.permissions().mode() & 0o777);
        assert_eq!(mode.ok(), Some(0o600));
        let left: Vec<_> = fs::read_dir(path.parent().unwrap_or(dir.path())).map_or_else(
            |_| Vec::new(),
            |entries| entries.flatten().map(|entry| entry.file_name()).collect(),
        );
        assert_eq!(left, ["databases.toml"]);
    }

    #[test]
    fn an_existing_file_keeps_its_mode_and_its_link() {
        let dir = TestDir::new("db-edit");
        let real = dir.path().join("real.toml");
        fs::write(&real, "# mine\n").unwrap_or_default();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap_or_default();
        let path = dir.path().join("databases.toml");
        symlink(&real, &path).unwrap_or_default();
        assert_eq!(write(&path, &add("a")), Ok(()));
        assert!(fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()));
        assert_eq!(
            fs::read_to_string(&real).unwrap_or_default(),
            "# mine\n\n[connections.a]\nengine = \"sqlite\"\npath = \"/a.db\"\n"
        );
        let mode = fs::metadata(&real).map(|meta| meta.permissions().mode() & 0o777);
        assert_eq!(mode.ok(), Some(0o640));
    }

    #[test]
    fn a_file_with_errors_is_left_alone() {
        let dir = TestDir::new("db-edit");
        let path = dir.path().join("databases.toml");
        let bad = "[connections.a]\nengine = \"oracle\"\n";
        fs::write(&path, bad).unwrap_or_default();
        let message = write(&path, &add("b")).err().unwrap_or_default();
        assert!(
            message.starts_with("databases.toml has errors; fix them first: ")
                && message.contains("databases.toml:2: connections.a.engine"),
            "{message}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap_or_default(), bad);
    }

    #[test]
    fn a_file_changed_in_between_is_read_again_once() {
        let dir = TestDir::new("db-edit");
        let path = dir.path().join("databases.toml");
        fs::write(&path, "").unwrap_or_default();
        let mut changes = 0;
        let mut once = || {
            changes += 1;
            if changes == 1 {
                fs::write(&path, "# changed meanwhile\n").unwrap_or_default();
            }
        };
        assert_eq!(write_between(&path, &add("a"), &mut once), Ok(()));
        assert!(
            fs::read_to_string(&path)
                .is_ok_and(|text| text.starts_with("# changed meanwhile\n\n[connections.a]")),
        );
        let mut changes = 0;
        let mut always = || {
            changes += 1;
            fs::write(&path, "#".repeat(changes)).unwrap_or_default();
        };
        assert_eq!(
            write_between(&path, &add("b"), &mut always),
            Err(CHANGED.to_owned())
        );
        assert_eq!(fs::read_to_string(&path).unwrap_or_default(), "##");
    }

    #[test]
    fn a_file_made_in_between_is_not_overwritten() {
        let dir = TestDir::new("db-edit");
        let path = dir.path().join("databases.toml");
        fs::write(&path, "# theirs\n").unwrap_or_default();
        assert!(matches!(make(&path, "mine"), Err(SaveError::Changed)));
        assert_eq!(fs::read_to_string(&path).unwrap_or_default(), "# theirs\n");
    }

    #[test]
    fn a_read_only_directory_is_written_in_place() {
        let dir = TestDir::new("db-edit");
        let sub = dir.path().join("ro");
        fs::create_dir(&sub).unwrap_or_default();
        let path = sub.join("databases.toml");
        fs::write(&path, "").unwrap_or_default();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).unwrap_or_default();
        let result = write(&path, &add("a"));
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap_or_default();
        assert_eq!(result, Ok(()));
        assert!(fs::read_to_string(&path).is_ok_and(|text| text.contains("[connections.a]")));
    }

    #[test]
    fn a_modified_document_of_the_file_is_unsaved() {
        let dir = TestDir::new("db-edit");
        let path = dir.path().join("databases.toml");
        fs::write(&path, "").unwrap_or_default();
        let link = dir.path().join("link.toml");
        symlink(&path, &link).unwrap_or_default();
        let mut editor = Editor::with_builtin_commands();
        let document = editor.open_document(Rope::new(), Some(link));
        assert!(editor.open_view(document).is_ok());
        assert!(!unsaved(&editor, &path));
        editor.set_mode(querion_editor::Mode::Insert);
        assert_eq!(editor.insert_text("x", std::time::Instant::now()), Ok(true));
        assert!(unsaved(&editor, &path));
        assert!(!unsaved(&editor, &dir.path().join("other.toml")));
    }

    #[test]
    fn nothing_is_written_when_nothing_changes() {
        let dir = TestDir::new("db-edit");
        let path = dir.path().join("databases.toml");
        let text = "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\nprojects = [\"/w\"]\n";
        fs::write(&path, text).unwrap_or_default();
        let before = fs::metadata(&path).map(|meta| Stamp::of(&meta)).ok();
        let bind = DatabaseEdit::Bind {
            name: "a".to_owned(),
            entry: "/w".to_owned(),
        };
        assert_eq!(write(&path, &bind), Ok(()));
        assert_eq!(
            fs::metadata(&path).map(|meta| Stamp::of(&meta)).ok(),
            before
        );
    }
}

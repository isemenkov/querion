use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use glyph_core::{ChangeSet, Revision, Rope};
use glyph_editor::{DocumentId, Editor, Encoding, FileText, Request};
use log::{info, warn};

use crate::file::{self, Loaded, SaveError, Stamp};

/// One save to run: a document's text at one version, and the stamp the
/// file on disk must still have.
#[derive(Debug, Clone)]
pub(crate) struct SaveJob {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) revision: Revision,
    pub(crate) path: PathBuf,
    pub(crate) text: Rope,
    pub(crate) encoding: Encoding,
    pub(crate) expected: Option<Stamp>,
}

impl SaveJob {
    pub(crate) fn run(&self) -> SaveDone {
        let result = file::save(&self.path, &self.text, self.encoding, self.expected);
        self.done(result)
    }

    pub(crate) fn done(&self, result: Result<Stamp, SaveError>) -> SaveDone {
        SaveDone {
            document: self.document,
            version: self.version,
            revision: self.revision,
            path: self.path.clone(),
            result,
        }
    }
}

#[derive(Debug)]
pub(crate) struct SaveDone {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) revision: Revision,
    pub(crate) path: PathBuf,
    pub(crate) result: Result<Stamp, SaveError>,
}

/// A document to compare with its file: what the editor had when the
/// check started.
#[derive(Debug)]
pub(crate) struct Check {
    document: DocumentId,
    version: u64,
    path: PathBuf,
    stamp: Option<Stamp>,
    text: Rope,
}

#[derive(Debug)]
pub(crate) enum Found {
    Same,
    Deleted,
    Changed { changes: ChangeSet, loaded: Loaded },
    Failed(io::Error),
}

#[derive(Debug)]
pub(crate) struct Checked {
    document: DocumentId,
    version: u64,
    path: PathBuf,
    found: Found,
}

/// What Glyph knows about the files behind its documents: the stamp each
/// was last read or saved with, and the saves running and waiting. At most
/// one save per document runs; a later one waits, and only the newest
/// waiting one runs after it.
#[derive(Debug, Default)]
pub(crate) struct Disk {
    stamps: BTreeMap<DocumentId, Option<Stamp>>,
    running: BTreeMap<DocumentId, u64>,
    held: BTreeMap<DocumentId, SaveJob>,
}

impl Disk {
    /// Shows a read file, or an empty new one for a missing file, in the
    /// focused view; any other error becomes the message.
    pub(crate) fn opened(
        &mut self,
        editor: &mut Editor,
        path: PathBuf,
        result: io::Result<Loaded>,
    ) {
        match result {
            Ok(Loaded { file, stamp }) => {
                info!("opened {}", path.display());
                if let Some(why) = file.read_only {
                    editor.set_message(format!("{} is read-only: {}", name(&path), why.reason()));
                }
                let document = editor.open_file(path, file);
                self.stamps.insert(document, Some(stamp));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                info!("new file {}", path.display());
                let document = editor.open_file(path, FileText::new(Rope::new()));
                self.stamps.insert(document, None);
                editor.set_message("new file");
            }
            Err(err) => {
                warn!("cannot open {}: {err}", path.display());
                editor.set_message(format!("cannot open {}: {err}", path.display()));
            }
        }
    }

    /// The job to start for a save request now, or `None` when the
    /// document is gone or a save of it runs, which holds this one.
    pub(crate) fn save(&mut self, editor: &Editor, request: Request) -> Option<SaveJob> {
        let Request::Save {
            document,
            version,
            revision,
            path,
            text,
        } = request
        else {
            return None;
        };
        let encoding = editor.document(document).ok()?.encoding();
        let job = SaveJob {
            document,
            version,
            revision,
            path,
            text,
            encoding,
            expected: None,
        };
        if self.running.contains_key(&document) {
            self.held.insert(document, job);
            return None;
        }
        Some(self.start(job))
    }

    /// Records a finished save; returns the held save of the document to
    /// start next, if it is newer than the one that finished.
    pub(crate) fn saved(&mut self, editor: &mut Editor, done: SaveDone) -> Option<SaveJob> {
        let SaveDone {
            document,
            version,
            revision,
            path,
            result,
        } = done;
        self.running.remove(&document);
        let open = editor.document(document).is_ok();
        match result {
            Ok(stamp) => {
                info!("saved {}", path.display());
                if open {
                    self.stamps.insert(document, Some(stamp));
                    editor.mark_saved(document, revision).ok();
                    editor.set_message(format!("{} saved", name(&path)));
                }
            }
            Err(SaveError::Changed) => {
                warn!("{} changed on disk; not saved", path.display());
                editor.set_message(format!("{} changed on disk; not saved", name(&path)));
            }
            Err(SaveError::Io(err)) => {
                warn!("cannot save {}: {err}", path.display());
                editor.set_message(format!("cannot save {}: {err}", name(&path)));
            }
        }
        let next = self.held.remove(&document)?;
        (open && next.version > version).then(|| self.start(next))
    }

    /// Every document with a file and no save running.
    pub(crate) fn checks(&self, editor: &Editor) -> Vec<Check> {
        editor
            .documents()
            .filter(|(id, _)| !self.running.contains_key(id))
            .filter_map(|(id, doc)| {
                Some(Check {
                    document: id,
                    version: doc.version(),
                    path: doc.path()?.to_path_buf(),
                    stamp: self.stamps.get(&id).copied().flatten(),
                    text: doc.text().clone(),
                })
            })
            .collect()
    }

    /// Reloads unmodified documents whose file changed, unless they were
    /// edited or a save of them started since the check; reports the rest.
    pub(crate) fn checked(&mut self, editor: &mut Editor, results: Vec<Checked>) {
        for Checked {
            document,
            version,
            path,
            found,
        } in results
        {
            if self.running.contains_key(&document) {
                continue;
            }
            let Ok(modified) = editor
                .document(document)
                .map(glyph_editor::Document::is_modified)
            else {
                continue;
            };
            match found {
                Found::Same => {}
                Found::Deleted => {
                    info!("{} was deleted on disk", path.display());
                    self.stamps.insert(document, None);
                    editor.mark_unsaved(document).ok();
                    editor.set_message(format!("{} was deleted on disk", name(&path)));
                }
                Found::Changed { .. } if modified => {
                    info!("{} changed on disk", path.display());
                    editor.set_message(format!("{} changed on disk", name(&path)));
                }
                Found::Changed { changes, loaded } => {
                    match editor.reload(document, version, &changes, &loaded.file) {
                        Ok(true) => {
                            self.stamps.insert(document, Some(loaded.stamp));
                            if !changes.is_identity() {
                                info!("reloaded {}", path.display());
                                editor.set_message(format!("{} reloaded", name(&path)));
                            }
                        }
                        Ok(false) => {}
                        Err(err) => warn!("cannot reload {}: {err}", path.display()),
                    }
                }
                Found::Failed(err) => warn!("cannot check {}: {err}", path.display()),
            }
        }
    }

    fn start(&mut self, mut job: SaveJob) -> SaveJob {
        self.running.insert(job.document, job.version);
        job.expected = self.stamps.get(&job.document).copied().flatten();
        job
    }
}

/// Runs on a worker: stats each file and reads the changed ones.
pub(crate) fn check(checks: Vec<Check>) -> Vec<Checked> {
    checks
        .into_iter()
        .map(|check| {
            let found = compare(&check);
            Checked {
                document: check.document,
                version: check.version,
                path: check.path,
                found,
            }
        })
        .collect()
}

fn compare(check: &Check) -> Found {
    let missing = |stamp: Option<Stamp>| {
        if stamp.is_some() {
            Found::Deleted
        } else {
            Found::Same
        }
    };
    match fs::metadata(&check.path) {
        Ok(meta) if Some(Stamp::of(&meta)) == check.stamp => Found::Same,
        Ok(_) => match file::read(&check.path) {
            Ok(loaded) => Found::Changed {
                changes: file::diff(&check.text, &loaded.file.text),
                loaded,
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => missing(check.stamp),
            Err(err) => Found::Failed(err),
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => missing(check.stamp),
        Err(err) => Found::Failed(err),
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use glyph_editor::{Invocation, Mode};

    use super::*;
    use crate::test_dir::TestDir;

    struct Setup {
        dir: TestDir,
        editor: Editor,
        disk: Disk,
    }

    impl Setup {
        fn new(contents: &str) -> Self {
            let dir = TestDir::new("disk");
            let path = dir.path().join("a.txt");
            fs::write(&path, contents).unwrap_or_else(|err| panic!("{err}"));
            let mut editor = Editor::with_builtin_commands();
            let mut disk = Disk::default();
            disk.opened(&mut editor, path.clone(), file::read(&path));
            Self { dir, editor, disk }
        }

        fn path(&self) -> PathBuf {
            self.dir.path().join("a.txt")
        }

        fn type_text(&mut self, text: &str) {
            self.editor.set_mode(Mode::Insert);
            let typed = self.editor.insert_text(text, Instant::now());
            assert_eq!(typed, Ok(true));
            self.editor.set_mode(Mode::Normal);
        }

        fn write(&mut self) -> Option<SaveJob> {
            let ran = self.editor.run("write", Invocation::new(Instant::now()));
            assert_eq!(ran, Ok(()));
            let mut requests = self.editor.take_requests();
            assert_eq!(requests.len(), 1);
            let request = requests.pop()?;
            self.disk.save(&self.editor, request)
        }

        fn finish(&mut self, job: &SaveJob) -> Option<SaveJob> {
            let done = job.run();
            self.disk.saved(&mut self.editor, done)
        }

        fn text(&self) -> String {
            self.editor.focused_document().text().to_string()
        }

        fn on_disk(&self) -> String {
            fs::read_to_string(self.path()).unwrap_or_default()
        }

        fn focus(&mut self) {
            let results = check(self.disk.checks(&self.editor));
            self.disk.checked(&mut self.editor, results);
        }
    }

    #[test]
    fn a_write_during_a_save_runs_after_it_with_the_new_stamp() {
        let mut s = Setup::new("a");
        s.type_text("x");
        let first = s.write().unwrap_or_else(|| panic!("first save held"));
        s.type_text("y");
        assert!(s.write().is_none());
        let second = s
            .finish(&first)
            .unwrap_or_else(|| panic!("second save dropped"));
        assert_eq!(s.on_disk(), "xa");
        assert_eq!(second.text, "xya");
        assert!(second.expected.is_some());
        assert_ne!(second.expected, first.expected);
        assert!(s.finish(&second).is_none());
        assert_eq!(s.on_disk(), "xya");
        assert!(!s.editor.focused_document().is_modified());
        assert_eq!(s.editor.message(), Some("a.txt saved"));
    }

    #[test]
    fn three_quick_writes_run_two_saves() {
        let mut s = Setup::new("");
        s.type_text("1");
        let first = s.write().unwrap_or_else(|| panic!("first save held"));
        s.type_text("2");
        assert!(s.write().is_none());
        s.type_text("3");
        assert!(s.write().is_none());
        let next = s.finish(&first).unwrap_or_else(|| panic!("no second save"));
        assert_eq!(next.text, "123");
        assert!(s.finish(&next).is_none());
        assert_eq!(s.on_disk(), "123");
    }

    #[test]
    fn a_held_save_not_newer_than_the_finished_one_is_dropped() {
        let mut s = Setup::new("a");
        s.type_text("x");
        let first = s.write().unwrap_or_else(|| panic!("first save held"));
        assert!(s.write().is_none());
        assert!(s.finish(&first).is_none());
        assert_eq!(s.on_disk(), "xa");
    }

    #[test]
    fn a_save_of_a_changed_file_is_refused() {
        let mut s = Setup::new("a");
        fs::write(s.path(), "other").unwrap_or_else(|err| panic!("{err}"));
        s.type_text("x");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert!(s.finish(&job).is_none());
        assert_eq!(s.on_disk(), "other");
        assert_eq!(s.editor.message(), Some("a.txt changed on disk; not saved"));
        assert!(s.editor.focused_document().is_modified());
    }

    #[test]
    fn an_unmodified_document_reloads_on_focus() {
        let mut s = Setup::new("one\ntwo\n");
        fs::write(s.path(), "one\n2\n").unwrap_or_else(|err| panic!("{err}"));
        s.focus();
        assert_eq!(s.text(), "one\n2\n");
        assert_eq!(s.editor.message(), Some("a.txt reloaded"));
        assert!(!s.editor.focused_document().is_modified());
        s.type_text("x");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert!(job.expected.is_some());
        assert!(s.finish(&job).is_none());
        assert_eq!(s.on_disk(), "xone\n2\n");
    }

    #[test]
    fn a_modified_document_is_not_reloaded() {
        let mut s = Setup::new("a");
        s.type_text("x");
        fs::write(s.path(), "b").unwrap_or_else(|err| panic!("{err}"));
        s.focus();
        assert_eq!(s.text(), "xa");
        assert_eq!(s.editor.message(), Some("a.txt changed on disk"));
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert!(s.finish(&job).is_none());
        assert_eq!(s.on_disk(), "b");
    }

    #[test]
    fn a_result_for_an_edited_document_is_not_reloaded() {
        let mut s = Setup::new("a");
        fs::write(s.path(), "b").unwrap_or_else(|err| panic!("{err}"));
        let checks = s.disk.checks(&s.editor);
        let results = check(checks);
        s.type_text("x");
        s.editor.set_mode(Mode::Normal);
        let undone = s.editor.run("undo", Invocation::new(Instant::now()));
        assert_eq!(undone, Ok(()));
        assert!(!s.editor.focused_document().is_modified());
        s.disk.checked(&mut s.editor, results);
        assert_eq!(s.text(), "a");
    }

    #[test]
    fn a_document_with_a_save_running_is_not_checked() {
        let mut s = Setup::new("a");
        fs::write(s.path(), "b").unwrap_or_else(|err| panic!("{err}"));
        let results = check(s.disk.checks(&s.editor));
        s.type_text("x");
        assert!(s.write().is_some());
        assert_eq!(s.disk.checks(&s.editor).len(), 0);
        s.disk.checked(&mut s.editor, results);
        assert_eq!(s.editor.message(), None);
        assert_eq!(s.text(), "xa");
    }

    #[test]
    fn a_deleted_file_reads_as_modified() {
        let mut s = Setup::new("a");
        fs::remove_file(s.path()).unwrap_or_else(|err| panic!("{err}"));
        s.focus();
        assert_eq!(s.editor.message(), Some("a.txt was deleted on disk"));
        assert!(s.editor.focused_document().is_modified());
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert_eq!(job.expected, None);
        assert!(s.finish(&job).is_none());
        assert_eq!(s.on_disk(), "a");
    }

    #[test]
    fn an_unchanged_file_does_nothing_on_focus() {
        let mut s = Setup::new("a");
        s.focus();
        assert_eq!(s.editor.message(), None);
        assert_eq!(s.text(), "a");
    }

    #[test]
    fn a_missing_file_opens_empty_and_is_created_on_save() {
        let dir = TestDir::new("disk");
        let path = dir.path().join("new.txt");
        let mut editor = Editor::with_builtin_commands();
        let mut disk = Disk::default();
        disk.opened(&mut editor, path.clone(), file::read(&path));
        assert_eq!(editor.message(), Some("new file"));
        assert_eq!(editor.focused_document().path(), Some(path.as_path()));
        let mut checks = disk.checks(&editor);
        assert_eq!(checks.pop().map(|c| c.stamp), Some(None));
        let ran = editor.run("write", Invocation::new(Instant::now()));
        assert_eq!(ran, Ok(()));
        let request = editor.take_requests().pop();
        let job = request
            .and_then(|request| disk.save(&editor, request))
            .unwrap_or_else(|| panic!("no save"));
        assert!(disk.saved(&mut editor, job.run()).is_none());
        assert_eq!(fs::read_to_string(&path).ok().as_deref(), Some(""));
    }

    #[test]
    fn open_errors_become_the_message() {
        let dir = TestDir::new("disk");
        let mut editor = Editor::with_builtin_commands();
        let scratch = editor.focused_view().document();
        let mut disk = Disk::default();
        disk.opened(
            &mut editor,
            dir.path().to_path_buf(),
            file::read(dir.path()),
        );
        let message = format!("cannot open {}: not a regular file", dir.path().display());
        assert_eq!(editor.message(), Some(message.as_str()));
        assert_eq!(editor.focused_view().document(), scratch);
    }

    #[test]
    fn a_read_only_file_says_so() {
        let dir = TestDir::new("disk");
        let path = dir.path().join("bin");
        fs::write(&path, b"a\0b").unwrap_or_else(|err| panic!("{err}"));
        let mut editor = Editor::with_builtin_commands();
        let mut disk = Disk::default();
        disk.opened(&mut editor, path.clone(), file::read(&path));
        assert_eq!(editor.message(), Some("bin is read-only: binary"));
    }
}

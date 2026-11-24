use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use glyph_core::{ChangeSet, Revision, Rope};
use glyph_editor::hex::HEX_LIMIT;
use glyph_editor::{DocumentId, Editor, Encoding, FileText, Place, ReadOnly, Request};
use log::{info, warn};

use crate::file::{self, Loaded, ReadAs, SaveError, Stamp};
use crate::paths;
use crate::remote::Backend;

/// One save to run: a document's text at one version, and the stamp the
/// file on disk must still have unless `force`. With `rename` the path is
/// new to the document, which takes it on success.
#[derive(Debug, Clone)]
pub(crate) struct SaveJob {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) revision: Revision,
    pub(crate) path: PathBuf,
    pub(crate) text: Rope,
    pub(crate) encoding: Encoding,
    pub(crate) expected: Option<Stamp>,
    pub(crate) force: bool,
    pub(crate) rename: bool,
}

impl SaveJob {
    #[cfg(test)]
    pub(crate) fn run(&self) -> SaveDone {
        self.run_in(&Backend::Local)
    }

    pub(crate) fn run_in(&self, backend: &Backend) -> SaveDone {
        let result = backend.save(
            &self.path,
            &self.text,
            self.encoding,
            self.expected,
            self.force,
        );
        self.done(result)
    }

    pub(crate) fn done(&self, result: Result<Stamp, SaveError>) -> SaveDone {
        SaveDone {
            document: self.document,
            version: self.version,
            revision: self.revision,
            path: self.path.clone(),
            rename: self.rename,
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
    pub(crate) rename: bool,
    pub(crate) result: Result<Stamp, SaveError>,
}

/// What a pending quit does now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum QuitStep {
    /// A save is running.
    Wait,
    Exit,
    /// Documents are still modified: the first one's name, and how many
    /// more, as `a.txt and 2 more`.
    Cancel(String),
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
    read_as: ReadAs,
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
    /// Shows a read file, or an empty new one for a missing file, at
    /// `place`, and says whether a document opened; any other error
    /// becomes the message. A restored file that cannot be read closes
    /// the views waiting for it instead.
    pub(crate) fn opened(
        &mut self,
        editor: &mut Editor,
        path: PathBuf,
        place: Place,
        result: io::Result<Loaded>,
    ) -> bool {
        match result {
            Ok(Loaded {
                file,
                stamp,
                stale,
                too_large,
            }) => {
                info!("opened {}", path.display());
                if let Some(message) = read_message(&path, &file, stamp, too_large) {
                    editor.set_message(message);
                }
                for temp in &stale {
                    warn!(
                        "{} has a copy left by an interrupted save: {temp}",
                        path.display()
                    );
                }
                if let Some(temp) = stale.first() {
                    editor.set_message(format!(
                        "{} has a copy left by an interrupted save: {temp}",
                        name(&path)
                    ));
                }
                let document = editor.open_file(path, file, place);
                self.stamps.insert(document, Some(stamp));
                true
            }
            Err(err) if place == Place::Hidden => {
                warn!("cannot open {} for an edit: {err}", path.display());
                editor.hidden_open_failed(&path, &err.to_string());
                false
            }
            Err(err) if place == Place::Restored => {
                warn!(
                    "cannot open {} from the last session: {err}",
                    path.display()
                );
                editor.restore_failed(&path);
                false
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                info!("new file {}", path.display());
                let document = editor.open_file(path, FileText::new(Rope::new()), place);
                self.stamps.insert(document, None);
                editor.set_message("new file");
                true
            }
            Err(err) => {
                warn!("cannot open {}: {err}", path.display());
                editor.set_message(format!("cannot open {}: {err}", path.display()));
                false
            }
        }
    }

    /// Takes the stamp of the file a restored document was read against;
    /// a document open before keeps its own.
    pub(crate) fn restored(&mut self, document: DocumentId, stamp: Option<Stamp>) {
        self.stamps.entry(document).or_insert(stamp);
    }

    /// The job to start for a save request now, or `None` when the
    /// document is gone or a save of it runs, which holds this one. A new
    /// path is resolved as `paths::typed` does with `home`; when it is the
    /// document's own path the save is a plain one.
    pub(crate) fn save(
        &mut self,
        editor: &mut Editor,
        request: Request,
        home: Option<&OsStr>,
    ) -> Option<SaveJob> {
        let Request::Save {
            document,
            version,
            revision,
            path,
            text,
            force,
            rename,
        } = request
        else {
            return None;
        };
        let doc = editor.document(document).ok()?;
        let encoding = doc.encoding();
        let (path, rename) = if rename {
            match paths::typed(&path, home) {
                Ok(resolved) => {
                    let own = doc.path() == Some(resolved.as_path());
                    (resolved, !own)
                }
                Err(err) => {
                    warn!("cannot save {}: {err}", path.display());
                    editor.set_message(format!("cannot save {}: {err}", path.display()));
                    return None;
                }
            }
        } else {
            (path, false)
        };
        let job = SaveJob {
            document,
            version,
            revision,
            path,
            text,
            encoding,
            expected: None,
            force,
            rename,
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
            rename,
            result,
        } = done;
        self.running.remove(&document);
        let open = editor.document(document).is_ok();
        match result {
            Ok(stamp) => {
                info!("saved {}", path.display());
                if open {
                    if rename {
                        editor.set_path(document, path.clone()).ok();
                    }
                    self.stamps.insert(document, Some(stamp));
                    editor.mark_saved(document, revision).ok();
                    editor.set_message(format!("{} saved", name(&path)));
                }
            }
            Err(SaveError::Changed) if rename => {
                warn!("{} exists; not saved", path.display());
                editor.set_message(format!("{} exists; :write! to overwrite", name(&path)));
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

    /// Whether a save of the document runs.
    pub(crate) fn saving(&self, document: DocumentId) -> bool {
        self.running.contains_key(&document)
    }

    /// The stamp of the document's file after a file operation moved or
    /// deleted it.
    pub(crate) fn set_stamp(&mut self, document: DocumentId, stamp: Option<Stamp>) {
        self.stamps.insert(document, stamp);
    }

    /// Whether a save runs.
    pub(crate) fn busy(&self) -> bool {
        !self.running.is_empty()
    }

    /// Exit once no save runs, if `force` or nothing is modified then.
    pub(crate) fn quit_step(&self, editor: &Editor, force: bool) -> QuitStep {
        if self.busy() {
            return QuitStep::Wait;
        }
        let modified = editor.modified_documents();
        match modified.first().and_then(|&id| editor.document(id).ok()) {
            Some(first) if !force => {
                let names = match modified.len() {
                    1 => first.name(),
                    n => format!("{} and {} more", first.name(), n - 1),
                };
                QuitStep::Cancel(names)
            }
            _ => QuitStep::Exit,
        }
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
                    read_as: ReadAs::again(doc.read_only()),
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
            let Ok(doc) = editor.document(document) else {
                continue;
            };
            if doc.path() != Some(path.as_path()) {
                continue;
            }
            let modified = doc.is_modified();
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
                            if loaded.too_large {
                                editor.set_message(too_large(&path));
                            } else if !changes.is_identity() {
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

    /// Shows the document's file read again by `exp_hex_toggle`, unless
    /// it changed since it was asked for; a file too large for the dump,
    /// `None` or found so while read, leaves the document as it is.
    pub(crate) fn reread(
        &mut self,
        editor: &mut Editor,
        document: DocumentId,
        version: u64,
        path: &Path,
        result: io::Result<Option<Loaded>>,
    ) {
        match result {
            Ok(None) => editor.set_message(too_large(path)),
            Ok(Some(loaded)) if loaded.too_large => editor.set_message(too_large(path)),
            Ok(Some(Loaded {
                file, stamp, stale, ..
            })) => {
                let message = read_message(path, &file, stamp, false);
                match editor.replace_file(document, version, file) {
                    Ok(true) => {
                        info!("read {} again", path.display());
                        self.stamps.insert(document, Some(stamp));
                        editor.set_message(
                            message.unwrap_or_else(|| format!("{} as text", name(path))),
                        );
                        if let Some(temp) = stale.first() {
                            editor.set_message(format!(
                                "{} has a copy left by an interrupted save: {temp}",
                                name(path)
                            ));
                        }
                    }
                    Ok(false) => {}
                    Err(err) => warn!("cannot show {} again: {err}", path.display()),
                }
            }
            Err(err) => {
                warn!("cannot read {}: {err}", path.display());
                editor.set_message(format!("cannot read {}: {err}", name(path)));
            }
        }
    }

    fn start(&mut self, mut job: SaveJob) -> SaveJob {
        self.running.insert(job.document, job.version);
        if !job.rename {
            job.expected = self.stamps.get(&job.document).copied().flatten();
        }
        job
    }
}

/// Runs on a worker: stats each file and reads the changed ones.
#[cfg(test)]
pub(crate) fn check(checks: Vec<Check>) -> Vec<Checked> {
    check_in(&Backend::Local, checks)
}

/// As `check`, in `backend`; remote stats are pipelined.
pub(crate) fn check_in(backend: &Backend, checks: Vec<Check>) -> Vec<Checked> {
    let paths: Vec<PathBuf> = checks.iter().map(|check| check.path.clone()).collect();
    let stamps = backend.stamps(&paths);
    checks
        .into_iter()
        .zip(stamps)
        .map(|(check, stamp)| {
            let found = compare(backend, &check, stamp);
            Checked {
                document: check.document,
                version: check.version,
                path: check.path,
                found,
            }
        })
        .collect()
}

fn compare(backend: &Backend, check: &Check, stamp: io::Result<Option<Stamp>>) -> Found {
    let missing = |stamp: Option<Stamp>| {
        if stamp.is_some() {
            Found::Deleted
        } else {
            Found::Same
        }
    };
    match stamp {
        Ok(None) => missing(check.stamp),
        Ok(Some(stamp)) if Some(stamp) == check.stamp => Found::Same,
        Ok(Some(_)) => match backend.read(&check.path, check.read_as) {
            Ok(loaded) => Found::Changed {
                changes: file::diff(&check.text, &loaded.file.text),
                loaded,
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => missing(check.stamp),
            Err(err) => Found::Failed(err),
        },
        Err(err) => Found::Failed(err),
    }
}

/// What opening `file` says: that it is too large for the dump, or why
/// it is read-only, with its size for a dump.
fn read_message(path: &Path, file: &FileText, stamp: Stamp, too_large: bool) -> Option<String> {
    if too_large {
        return Some(self::too_large(path));
    }
    let why = file.read_only?;
    let size = if why == ReadOnly::Hex {
        format!(", {} bytes", stamp.len())
    } else {
        String::new()
    };
    Some(format!(
        "{} is read-only: {}{size}",
        name(path),
        why.reason()
    ))
}

fn too_large(path: &Path) -> String {
    format!(
        "{} is too large for the hex view (over {} MiB)",
        name(path),
        HEX_LIMIT / (1024 * 1024)
    )
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use std::fs;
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
            disk.opened(
                &mut editor,
                path.clone(),
                Place::Focused,
                file::read(&path, ReadAs::Text),
            );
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
            let mut requests = self.requests();
            assert_eq!(requests.len(), 1);
            let request = requests.pop()?;
            self.disk.save(&mut self.editor, request, None)
        }

        /// The requests without the git repository ones a path makes.
        fn requests(&mut self) -> Vec<Request> {
            let mut requests = self.editor.take_requests();
            requests.retain(|request| {
                !matches!(request, Request::GitRepo { .. } | Request::GitForget { .. })
            });
            requests
        }

        fn line(&mut self, line: &str) -> Option<SaveJob> {
            let ran = self.editor.run_typed(line, Instant::now());
            assert_eq!(ran, Ok(()));
            let mut requests = self.requests();
            assert_eq!(requests.len(), 1);
            let request = requests.pop()?;
            self.disk.save(&mut self.editor, request, None)
        }

        fn quit_step(&self, force: bool) -> QuitStep {
            self.disk.quit_step(&self.editor, force)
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
        disk.opened(
            &mut editor,
            path.clone(),
            Place::Focused,
            file::read(&path, ReadAs::Text),
        );
        assert_eq!(editor.message(), Some("new file"));
        assert_eq!(editor.focused_document().path(), Some(path.as_path()));
        let mut checks = disk.checks(&editor);
        assert_eq!(checks.pop().map(|c| c.stamp), Some(None));
        let ran = editor.run("write", Invocation::new(Instant::now()));
        assert_eq!(ran, Ok(()));
        let request = editor.take_requests().pop();
        let job = request
            .and_then(|request| disk.save(&mut editor, request, None))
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
            Place::Focused,
            file::read(dir.path(), ReadAs::Text),
        );
        let message = format!("cannot open {}: not a regular file", dir.path().display());
        assert_eq!(editor.message(), Some(message.as_str()));
        assert_eq!(editor.focused_view().document(), scratch);
    }

    #[test]
    fn a_missing_restored_file_closes_its_views_instead_of_opening_empty() {
        use glyph_editor::{
            SESSION_VERSION, SavedAxis, SavedLayout, SavedSelection, SavedView, Workspace,
        };

        let dir = TestDir::new("disk");
        let there = dir.path().join("there.txt");
        let gone = dir.path().join("gone.txt");
        fs::write(&there, "x\n").unwrap_or_else(|err| panic!("{err}"));
        let view = |path: &Path| {
            SavedLayout::View(SavedView {
                path: path.to_path_buf(),
                selection: SavedSelection {
                    ranges: vec![[0, 0]],
                    primary: 0,
                },
                top: 0,
                jumps: Vec::new(),
                jump_position: 0,
            })
        };
        let mut editor = Editor::with_builtin_commands();
        editor.restore_session(Workspace {
            version: SESSION_VERSION,
            root: dir.path().to_path_buf(),
            windows: vec![glyph_editor::SavedWindow {
                layout: SavedLayout::Split {
                    axis: SavedAxis::Vertical,
                    children: vec![view(&there), view(&gone)],
                },
                focused: 1,
                docks: glyph_editor::SavedDocks::default(),
                focus_panel: None,
            }],
            active: 0,
            marks: std::collections::BTreeMap::new(),
        });
        let mut disk = Disk::default();
        disk.opened(
            &mut editor,
            gone.clone(),
            Place::Restored,
            file::read(&gone, ReadAs::Text),
        );
        assert_eq!(editor.layout().leaves().len(), 1);
        assert_eq!(editor.message(), None);
        disk.opened(
            &mut editor,
            there.clone(),
            Place::Restored,
            file::read(&there, ReadAs::Text),
        );
        assert_eq!(editor.document_at(&gone), None);
        assert_eq!(editor.focused_document().path(), Some(there.as_path()));
        assert_eq!(
            editor.message(),
            Some("1 file from the last session could not be opened")
        );
    }

    #[test]
    fn a_copy_left_by_an_interrupted_save_is_reported() {
        let dir = TestDir::new("disk");
        let path = dir.path().join("a.txt");
        fs::write(&path, "a").unwrap_or_else(|err| panic!("{err}"));
        let dead = (1..1000)
            .map(|n| u32::MAX - n)
            .find(|pid| !Path::new(&format!("/proc/{pid}")).exists())
            .unwrap_or(u32::MAX - 1);
        let temp = format!(".a.txt.glyph-{dead}-0");
        fs::write(dir.path().join(&temp), "copy").unwrap_or_else(|err| panic!("{err}"));
        let mut editor = Editor::with_builtin_commands();
        let mut disk = Disk::default();
        disk.opened(
            &mut editor,
            path.clone(),
            Place::Focused,
            file::read(&path, ReadAs::Text),
        );
        let message = format!("a.txt has a copy left by an interrupted save: {temp}");
        assert_eq!(editor.message(), Some(message.as_str()));
        assert!(dir.path().join(&temp).exists());
    }

    #[test]
    fn a_restored_document_takes_the_stamp_once() {
        let mut s = Setup::new("a");
        let id = s.editor.focused_view().document();
        let before = s.disk.checks(&s.editor).pop().and_then(|c| c.stamp);
        assert!(before.is_some());
        s.disk.restored(id, None);
        assert_eq!(s.disk.checks(&s.editor).pop().and_then(|c| c.stamp), before);
        let other = s.editor.open_document(Rope::from_str(""), None);
        s.disk.restored(other, before);
        assert_eq!(s.disk.stamps.get(&other), Some(&before));
    }

    #[test]
    fn a_read_only_file_says_so() {
        let dir = TestDir::new("disk");
        let path = dir.path().join("bin");
        fs::write(&path, b"a\0b").unwrap_or_else(|err| panic!("{err}"));
        let mut editor = Editor::with_builtin_commands();
        let mut disk = Disk::default();
        disk.opened(
            &mut editor,
            path.clone(),
            Place::Focused,
            file::read(&path, ReadAs::Text),
        );
        assert_eq!(editor.message(), Some("bin is read-only: binary"));
    }

    fn hex_editor() -> Editor {
        let mut editor = Editor::with_builtin_commands();
        editor.set_experiments(hex_editor_experiments());
        editor
    }

    #[test]
    fn a_binary_file_opens_as_its_dump_and_stays_one_on_reload() {
        let dir = TestDir::new("disk");
        let path = dir.path().join("bin");
        fs::write(&path, b"a\0b").unwrap_or_else(|err| panic!("{err}"));
        let mut editor = hex_editor();
        let mut disk = Disk::default();
        let read = file::read(&path, ReadAs::BinaryAsHex);
        assert!(disk.opened(&mut editor, path.clone(), Place::Focused, read));
        assert_eq!(
            editor.message(),
            Some("bin is read-only: hex view, 3 bytes")
        );
        let doc = editor.focused_document();
        assert_eq!(doc.read_only(), Some(ReadOnly::Hex));
        assert_eq!(doc.text(), &glyph_editor::hex::dump(b"a\0b"));
        fs::write(&path, b"a\0bc").unwrap_or_else(|err| panic!("{err}"));
        let results = check(disk.checks(&editor));
        disk.checked(&mut editor, results);
        let doc = editor.focused_document();
        assert_eq!(doc.text(), &glyph_editor::hex::dump(b"a\0bc"));
        assert_eq!(doc.read_only(), Some(ReadOnly::Hex));
        assert!(!doc.is_modified());
        assert_eq!(editor.message(), Some("bin reloaded"));
    }

    #[test]
    fn a_binary_file_too_large_for_the_dump_says_so() {
        let dir = TestDir::new("disk");
        let path = dir.path().join("big");
        fs::write(&path, b"a\0b").unwrap_or_else(|err| panic!("{err}"));
        let stamp = Stamp::of(&fs::metadata(&path).unwrap_or_else(|err| panic!("{err}")));
        let loaded = Loaded {
            file: FileText {
                read_only: Some(ReadOnly::Binary),
                ..FileText::new(Rope::from_str("a\0b"))
            },
            stamp,
            stale: Vec::new(),
            too_large: true,
        };
        let mut editor = hex_editor();
        let mut disk = Disk::default();
        assert!(disk.opened(&mut editor, path, Place::Focused, Ok(loaded)));
        assert_eq!(
            editor.message(),
            Some("big is too large for the hex view (over 32 MiB)")
        );
        assert_eq!(
            editor.focused_document().read_only(),
            Some(ReadOnly::Binary)
        );
    }

    /// Runs `exp_hex_toggle` and reads the file as it asks.
    fn toggle(s: &mut Setup) {
        let ran = s
            .editor
            .run("exp_hex_toggle", Invocation::new(Instant::now()));
        assert_eq!(ran, Ok(()));
        let mut requests = s.requests();
        assert_eq!(requests.len(), 1);
        let Some(Request::Reread {
            document,
            version,
            path,
            hex,
        }) = requests.pop()
        else {
            panic!("no reread");
        };
        let read_as = if hex { ReadAs::Hex } else { ReadAs::Text };
        let result = file::read(&path, read_as).map(Some);
        s.disk
            .reread(&mut s.editor, document, version, &path, result);
    }

    #[test]
    fn the_toggle_reads_the_file_as_dump_and_back() {
        let mut s = Setup::new("abc\n");
        s.editor.set_experiments(hex_editor_experiments());
        toggle(&mut s);
        assert_eq!(
            s.editor.focused_document().text(),
            &glyph_editor::hex::dump(b"abc\n")
        );
        assert_eq!(s.editor.focused_document().read_only(), Some(ReadOnly::Hex));
        assert_eq!(
            s.editor.message(),
            Some("a.txt is read-only: hex view, 4 bytes")
        );
        fs::write(s.path(), "abcd\n").unwrap_or_else(|err| panic!("{err}"));
        toggle(&mut s);
        assert_eq!(s.text(), "abcd\n");
        assert_eq!(s.editor.focused_document().read_only(), None);
        assert_eq!(s.editor.message(), Some("a.txt as text"));
        s.focus();
        assert_eq!(s.text(), "abcd\n");
        s.type_text("x");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert!(s.finish(&job).is_none());
        assert_eq!(s.on_disk(), "xabcd\n");
    }

    #[test]
    fn a_reread_too_large_or_late_changes_nothing() {
        let mut s = Setup::new("abc\n");
        let document = s.editor.focused_view().document();
        let version = s.editor.focused_document().version();
        let path = s.path();
        s.disk
            .reread(&mut s.editor, document, version, &path, Ok(None));
        assert_eq!(
            s.editor.message(),
            Some("a.txt is too large for the hex view (over 32 MiB)")
        );
        s.type_text("x");
        let result = file::read(&path, ReadAs::Hex).map(Some);
        s.disk
            .reread(&mut s.editor, document, version, &path, result);
        assert_eq!(s.text(), "xabc\n");
        assert!(s.editor.focused_document().read_only().is_none());
        let failed = Err(io::Error::other("gone"));
        s.disk
            .reread(&mut s.editor, document, version, &path, failed);
        assert_eq!(s.editor.message(), Some("cannot read a.txt: gone"));
    }

    fn hex_editor_experiments() -> glyph_config::Experiments {
        let mut experiments = glyph_config::Experiments::default();
        assert!(experiments.set(glyph_editor::hex::EXPERIMENT, true));
        experiments
    }

    #[test]
    fn a_forced_save_writes_over_a_changed_file() {
        let mut s = Setup::new("a");
        fs::write(s.path(), "other").unwrap_or_else(|err| panic!("{err}"));
        s.type_text("x");
        let job = s.line("w!").unwrap_or_else(|| panic!("save held"));
        assert!(job.force);
        assert!(s.finish(&job).is_none());
        assert_eq!(s.on_disk(), "xa");
        assert!(!s.editor.focused_document().is_modified());
        s.type_text("y");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert!(s.finish(&job).is_none());
        assert_eq!(s.on_disk(), "xya");
    }

    #[test]
    fn save_as_takes_the_new_path_and_its_stamp() {
        let mut s = Setup::new("a");
        let new = s.dir.path().join("b.txt");
        let job = s
            .line(&format!("w {}", new.display()))
            .unwrap_or_else(|| panic!("save held"));
        assert!(job.rename);
        assert_eq!(job.expected, None);
        assert!(s.finish(&job).is_none());
        assert_eq!(s.editor.focused_document().path(), Some(new.as_path()));
        assert_eq!(s.editor.message(), Some("b.txt saved"));
        s.type_text("x");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert_eq!(job.path, new);
        assert!(job.expected.is_some());
        assert!(s.finish(&job).is_none());
        assert_eq!(fs::read_to_string(&new).ok().as_deref(), Some("xa"));
        assert_eq!(s.on_disk(), "a");
    }

    #[test]
    fn save_as_an_existing_file_needs_force() {
        let mut s = Setup::new("a");
        let other = s.dir.path().join("b.txt");
        fs::write(&other, "b").unwrap_or_else(|err| panic!("{err}"));
        let job = s
            .line(&format!("w {}", other.display()))
            .unwrap_or_else(|| panic!("save held"));
        assert!(s.finish(&job).is_none());
        assert_eq!(
            s.editor.message(),
            Some("b.txt exists; :write! to overwrite")
        );
        assert_eq!(fs::read_to_string(&other).ok().as_deref(), Some("b"));
        assert_eq!(s.editor.focused_document().path(), Some(s.path().as_path()));
        let job = s
            .line(&format!("w! {}", other.display()))
            .unwrap_or_else(|| panic!("save held"));
        assert!(s.finish(&job).is_none());
        assert_eq!(fs::read_to_string(&other).ok().as_deref(), Some("a"));
        assert_eq!(s.editor.focused_document().path(), Some(other.as_path()));
    }

    #[test]
    fn save_as_the_own_path_is_a_plain_save() {
        let mut s = Setup::new("a");
        fs::write(s.path(), "other").unwrap_or_else(|err| panic!("{err}"));
        let job = s
            .line(&format!("w {}", s.path().display()))
            .unwrap_or_else(|| panic!("save held"));
        assert!(!job.rename);
        assert!(s.finish(&job).is_none());
        assert_eq!(s.editor.message(), Some("a.txt changed on disk; not saved"));
    }

    #[test]
    fn a_check_of_the_old_path_is_ignored_after_save_as() {
        let mut s = Setup::new("a");
        fs::write(s.path(), "changed").unwrap_or_else(|err| panic!("{err}"));
        let results = check(s.disk.checks(&s.editor));
        let new = s.dir.path().join("b.txt");
        let job = s
            .line(&format!("w {}", new.display()))
            .unwrap_or_else(|| panic!("save held"));
        assert!(s.finish(&job).is_none());
        s.disk.checked(&mut s.editor, results);
        assert_eq!(s.text(), "a");
        assert_eq!(s.editor.message(), Some("b.txt saved"));
    }

    #[test]
    fn quit_exits_with_nothing_modified() {
        let s = Setup::new("a");
        assert_eq!(s.quit_step(false), QuitStep::Exit);
    }

    #[test]
    fn quit_waits_for_a_running_save_then_exits() {
        let mut s = Setup::new("a");
        s.type_text("x");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert!(s.disk.busy());
        assert_eq!(s.quit_step(false), QuitStep::Wait);
        assert_eq!(s.quit_step(true), QuitStep::Wait);
        assert!(s.finish(&job).is_none());
        assert_eq!(s.quit_step(false), QuitStep::Exit);
    }

    #[test]
    fn a_failed_save_cancels_the_quit() {
        let mut s = Setup::new("a");
        fs::write(s.path(), "other").unwrap_or_else(|err| panic!("{err}"));
        s.type_text("x");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        assert!(s.finish(&job).is_none());
        assert_eq!(s.quit_step(false), QuitStep::Cancel("a.txt".to_owned()));
    }

    #[test]
    fn an_edit_while_waiting_cancels_the_quit() {
        let mut s = Setup::new("a");
        s.type_text("x");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        s.type_text("y");
        assert!(s.finish(&job).is_none());
        let other = s.editor.open_document(Rope::from_str(""), None);
        s.editor.mark_unsaved(other).ok();
        assert_eq!(
            s.quit_step(false),
            QuitStep::Cancel("a.txt and 1 more".to_owned())
        );
    }

    #[test]
    fn force_exits_after_saves_even_when_modified() {
        let mut s = Setup::new("a");
        s.type_text("x");
        let job = s.write().unwrap_or_else(|| panic!("save held"));
        s.type_text("y");
        assert_eq!(s.quit_step(true), QuitStep::Wait);
        assert!(s.finish(&job).is_none());
        assert_eq!(s.quit_step(true), QuitStep::Exit);
    }
}

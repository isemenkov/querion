//! The changed lines of a document against its git base, computed on a
//! worker over rope clones, one at a time per document.

use std::collections::BTreeMap;

use glyph_core::Rope;
use glyph_editor::{Base, Changes, DocumentId};

/// One diff the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct DiffJob {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) generation: u64,
    pub(crate) base: Base,
    pub(crate) text: Rope,
}

/// A diff's changes, or why there are none.
#[derive(Debug)]
pub(crate) struct DiffDone {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) generation: u64,
    pub(crate) changes: Result<Option<Changes>, String>,
}

impl DiffJob {
    pub(crate) fn run(self) -> DiffDone {
        let changes = Changes::compute(&self.base, &self.text, self.version);
        self.done(Ok(changes))
    }

    pub(crate) const fn done(&self, changes: Result<Option<Changes>, String>) -> DiffDone {
        DiffDone {
            document: self.document,
            version: self.version,
            generation: self.generation,
            changes,
        }
    }
}

/// At most one diff runs per document; the newest asked for meanwhile
/// waits, in place of any older waiting one.
#[derive(Debug, Default)]
pub(crate) struct Diffs {
    running: BTreeMap<DocumentId, Option<DiffJob>>,
}

impl Diffs {
    /// The job to start now, or `None` when it waits.
    pub(crate) fn request(&mut self, job: DiffJob) -> Option<DiffJob> {
        if let Some(waiting) = self.running.get_mut(&job.document) {
            *waiting = Some(job);
            return None;
        }
        self.running.insert(job.document, None);
        Some(job)
    }

    /// After the document's running diff finished: the waiting one to
    /// start next.
    pub(crate) fn finished(&mut self, document: DocumentId) -> Option<DiffJob> {
        let next = self.running.remove(&document).flatten();
        if next.is_some() {
            self.running.insert(document, None);
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use glyph_config::Experiments;
    use glyph_editor::{Editor, GIT_DIFF, HunkKind, ObjectId, Repo, Request, Side};

    use super::*;

    fn base(head: &str, index: &str) -> Base {
        let side = |text: &str| Side {
            oid: ObjectId::parse(&"1".repeat(40)).unwrap_or_else(|| panic!("bad id")),
            text: Some(Rope::from_str(text)),
        };
        Base {
            head: Some(side(head)),
            index: Some(side(index)),
        }
    }

    fn job(document: DocumentId, version: u64) -> DiffJob {
        DiffJob {
            document,
            version,
            generation: 1,
            base: base("a\n", "a\n"),
            text: Rope::from_str("b\n"),
        }
    }

    #[test]
    fn one_runs_per_document_and_the_newest_waits() {
        let mut editor = Editor::new();
        let a = editor.open_document(Rope::new(), None);
        let b = editor.open_document(Rope::new(), None);
        let mut diffs = Diffs::default();
        assert_eq!(diffs.request(job(a, 1)).map(|j| j.version), Some(1));
        assert!(diffs.request(job(a, 2)).is_none());
        assert!(diffs.request(job(a, 3)).is_none());
        assert_eq!(diffs.request(job(b, 1)).map(|j| j.version), Some(1));
        assert_eq!(diffs.finished(a).map(|j| j.version), Some(3));
        assert!(diffs.finished(a).is_none());
        assert!(diffs.finished(b).is_none());
        assert_eq!(diffs.request(job(a, 4)).map(|j| j.version), Some(4));
    }

    #[test]
    fn the_editor_takes_the_changes() {
        let mut editor = Editor::with_builtin_commands();
        let mut experiments = Experiments::default();
        assert!(experiments.set(GIT_DIFF, true));
        editor.set_experiments(experiments);
        let path = PathBuf::from("/r/a.rs");
        let document = editor.open_document(Rope::from_str("b\n"), Some(path.clone()));
        let repo = Repo {
            root: PathBuf::from("/r"),
            git_dir: PathBuf::from("/r/.git"),
            common_dir: PathBuf::from("/r/.git"),
        };
        assert!(editor.set_git_repo(document, Path::new("/r/a.rs"), Some(repo)));
        assert!(editor.set_git_base(document, 1, Some(base("a\n", "a\n"))));
        let jobs: Vec<DiffJob> = editor
            .take_requests()
            .into_iter()
            .filter_map(|request| match request {
                Request::GitDiff {
                    document,
                    version,
                    generation,
                    base,
                    text,
                } => Some(DiffJob {
                    document,
                    version,
                    generation,
                    base,
                    text,
                }),
                _ => None,
            })
            .collect();
        let [job] = jobs.as_slice() else {
            panic!("{jobs:?}");
        };
        let done = job.clone().run();
        let Ok(changes) = done.changes else {
            panic!("{:?}", done.changes);
        };
        assert!(editor.set_git_changes(done.document, done.version, done.generation, changes));
        let kinds: Vec<HunkKind> = editor
            .document(document)
            .ok()
            .and_then(|doc| doc.git_changes())
            .map(|changes| changes.hunks.iter().map(|hunk| hunk.kind).collect())
            .unwrap_or_default();
        assert_eq!(kinds, [HunkKind::Changed]);
        let failed = job.done(Err("panicked".to_owned()));
        assert_eq!(failed.changes.err(), Some("panicked".to_owned()));
    }
}

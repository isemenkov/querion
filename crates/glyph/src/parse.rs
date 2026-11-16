//! Tree-sitter parses on a worker over a rope clone, one at a time per
//! document text: its own, and apart its `HEAD` text for the inline
//! changes.

use std::collections::BTreeMap;
use std::ops::Range;

use glyph_core::Rope;
use glyph_editor::{DocumentId, Grammar, LanguageNames, Request, Tree};

use crate::workers::Dropper;

/// One parse the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct ParseJob {
    pub(crate) document: DocumentId,
    /// The document version, or with `head` the base generation.
    pub(crate) version: u64,
    pub(crate) grammar: Grammar,
    pub(crate) text: Rope,
    pub(crate) old: Option<Tree>,
    /// Of the document's `HEAD` text.
    pub(crate) head: bool,
    /// What the languages injected into the text are called; the app
    /// sets them when the job starts.
    pub(crate) names: LanguageNames,
}

/// A parse's tree, or why there is none.
#[derive(Debug)]
pub(crate) struct ParseDone {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) grammar: Grammar,
    pub(crate) head: bool,
    pub(crate) tree: Result<Tree, String>,
    /// The byte ranges whose syntax differs from the old tree; `None`
    /// without one.
    pub(crate) changed: Option<Vec<Range<usize>>>,
}

impl ParseJob {
    /// The parse a `Parse` or `ParseHead` request asks for.
    pub(crate) fn of(request: Request) -> Option<Self> {
        match request {
            Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } => Some(Self {
                document,
                version,
                grammar,
                text,
                old,
                head: false,
                names: LanguageNames::default(),
            }),
            Request::ParseHead {
                document,
                generation,
                grammar,
                text,
            } => Some(Self {
                document,
                version: generation,
                grammar,
                text,
                old: None,
                head: true,
                names: LanguageNames::default(),
            }),
            _ => None,
        }
    }

    pub(crate) fn run(self) -> ParseDone {
        let tree =
            glyph_syntax::parse_with(self.grammar, &self.text, self.old.as_ref(), &self.names)
                .ok_or_else(|| format!("the {} parser gave up", self.grammar));
        let changed = match (&self.old, &tree) {
            (Some(old), Ok(new)) => Some(glyph_syntax::changed_bytes(old, new)),
            _ => None,
        };
        ParseDone {
            changed,
            ..self.done(tree)
        }
    }

    pub(crate) const fn done(&self, tree: Result<Tree, String>) -> ParseDone {
        ParseDone {
            document: self.document,
            version: self.version,
            grammar: self.grammar,
            head: self.head,
            tree,
            changed: None,
        }
    }
}

/// At most one parse runs per document text; the newest asked for
/// meanwhile waits, in place of any older waiting one.
#[derive(Debug, Default)]
pub(crate) struct Parses {
    /// A document text's entry while its parse runs, with the one
    /// waiting; keyed by the document and whether it is the `HEAD` text.
    running: BTreeMap<(DocumentId, bool), Option<ParseJob>>,
    dropper: Dropper,
}

impl Parses {
    /// Frees trees the editor gave back off the event loop: a big tree
    /// takes hundreds of microseconds.
    pub(crate) fn free(&self, trees: impl Send + 'static) {
        self.dropper.drop_later(trees);
    }

    /// The job to start now, or `None` when it waits.
    pub(crate) fn request(&mut self, job: ParseJob) -> Option<ParseJob> {
        let key = (job.document, job.head);
        if let Some(waiting) = self.running.get_mut(&key) {
            *waiting = Some(job);
            return None;
        }
        self.running.insert(key, None);
        Some(job)
    }

    /// After the running parse of the document's text, or with `head` of
    /// its `HEAD` text, finished: the waiting one to start next.
    pub(crate) fn finished(&mut self, document: DocumentId, head: bool) -> Option<ParseJob> {
        let key = (document, head);
        let next = self.running.remove(&key).flatten();
        if next.is_some() {
            self.running.insert(key, None);
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use glyph_editor::Editor;

    use super::*;

    fn job(document: DocumentId, version: u64) -> ParseJob {
        ParseJob {
            document,
            version,
            grammar: Grammar::Rust,
            text: Rope::from_str("fn a() {}"),
            old: None,
            head: false,
            names: LanguageNames::default(),
        }
    }

    fn two_documents() -> (DocumentId, DocumentId) {
        let mut editor = Editor::new();
        let a = editor.open_document(Rope::new(), None);
        let b = editor.open_document(Rope::new(), None);
        (a, b)
    }

    #[test]
    fn one_runs_per_document_and_the_newest_waits() {
        let (a, b) = two_documents();
        let mut parses = Parses::default();
        assert_eq!(parses.request(job(a, 1)).map(|j| j.version), Some(1));
        assert!(parses.request(job(a, 2)).is_none());
        assert!(parses.request(job(a, 3)).is_none());
        assert_eq!(parses.request(job(b, 1)).map(|j| j.version), Some(1));
        assert_eq!(parses.finished(a, false).map(|j| j.version), Some(3));
        assert!(parses.request(job(a, 4)).is_none());
        assert_eq!(parses.finished(a, false).map(|j| j.version), Some(4));
        assert!(parses.finished(a, false).is_none());
        assert!(parses.finished(b, false).is_none());
        assert_eq!(parses.request(job(a, 5)).map(|j| j.version), Some(5));
    }

    #[test]
    fn a_head_text_parses_beside_the_document_text() {
        let (a, _) = two_documents();
        let mut parses = Parses::default();
        let head = |generation| ParseJob {
            head: true,
            ..job(a, generation)
        };
        assert!(parses.request(job(a, 1)).is_some());
        assert_eq!(parses.request(head(7)).map(|j| j.version), Some(7));
        assert!(parses.request(head(8)).is_none());
        assert!(parses.finished(a, false).is_none());
        assert_eq!(
            parses.finished(a, true).map(|j| (j.version, j.head)),
            Some((8, true))
        );
        let done = head(8).run();
        assert!(done.head && done.tree.is_ok());
    }

    #[test]
    fn a_reparse_with_an_old_tree_gives_the_changed_ranges() {
        let (a, _) = two_documents();
        let first = job(a, 0).run();
        assert_eq!(first.changed, None);
        let Ok(old) = first.tree else {
            panic!("{:?}", first.tree);
        };
        let again = ParseJob {
            old: Some(old),
            ..job(a, 1)
        }
        .run();
        assert!(again.tree.is_ok());
        assert_eq!(again.changed, Some(Vec::new()));
    }

    #[test]
    fn the_editor_takes_the_tree() {
        let mut editor = Editor::new();
        let document =
            editor.open_document(Rope::from_str("fn a() {}\n"), Some(PathBuf::from("a.rs")));
        let jobs: Vec<ParseJob> = editor
            .take_requests()
            .into_iter()
            .filter_map(ParseJob::of)
            .collect();
        let [job] = jobs.as_slice() else {
            panic!("{jobs:?}");
        };
        assert_eq!(job.document, document);
        let done = job.clone().run();
        let Ok(tree) = done.tree else {
            panic!("{:?}", done.tree);
        };
        assert_eq!(done.changed, None);
        assert!(
            editor
                .parse_result(done.document, done.version, tree, None)
                .is_ok()
        );
        let failed = job.done(Err("panicked".to_owned()));
        assert_eq!(failed.changed, None);
        assert_eq!(
            (failed.version, failed.tree.err()),
            (0, Some("panicked".to_owned()))
        );
    }
}

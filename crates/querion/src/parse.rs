//! Tree-sitter parses on a worker over a rope clone, one at a time per
//! document text: its own, and apart its `HEAD` and index texts for
//! the inline changes.

use std::collections::BTreeMap;
use std::ops::Range;

use querion_core::Rope;
use querion_editor::{ChangesBase, DocumentId, Grammar, LanguageNames, Request, Tree};

use crate::workers::Dropper;

/// One parse the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct ParseJob {
    pub(crate) document: DocumentId,
    /// The document version, or with `side` the base generation.
    pub(crate) version: u64,
    pub(crate) grammar: Grammar,
    pub(crate) text: Rope,
    pub(crate) old: Option<Tree>,
    /// Of the document's `HEAD` or index text.
    pub(crate) side: Option<ChangesBase>,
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
    pub(crate) side: Option<ChangesBase>,
    pub(crate) tree: Result<Tree, String>,
    /// The byte ranges whose syntax differs from the old tree; `None`
    /// without one.
    pub(crate) changed: Option<Vec<Range<usize>>>,
}

impl ParseJob {
    /// The parse a `Parse` or `ParseBase` request asks for.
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
                side: None,
                names: LanguageNames::default(),
            }),
            Request::ParseBase {
                document,
                side,
                generation,
                grammar,
                text,
            } => Some(Self {
                document,
                version: generation,
                grammar,
                text,
                old: None,
                side: Some(side),
                names: LanguageNames::default(),
            }),
            _ => None,
        }
    }

    pub(crate) fn run(self) -> ParseDone {
        let tree =
            querion_syntax::parse_with(self.grammar, &self.text, self.old.as_ref(), &self.names)
                .ok_or_else(|| format!("the {} parser gave up", self.grammar));
        let changed = match (&self.old, &tree) {
            (Some(old), Ok(new)) => Some(querion_syntax::changed_bytes(old, new)),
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
            side: self.side,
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
    /// waiting; keyed by the document and the base text it is of.
    running: BTreeMap<(DocumentId, Option<ChangesBase>), Option<ParseJob>>,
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
        let key = (job.document, job.side);
        if let Some(waiting) = self.running.get_mut(&key) {
            *waiting = Some(job);
            return None;
        }
        self.running.insert(key, None);
        Some(job)
    }

    /// After the running parse of the document's text, or with `side`
    /// of that base text, finished: the waiting one to start next.
    pub(crate) fn finished(
        &mut self,
        document: DocumentId,
        side: Option<ChangesBase>,
    ) -> Option<ParseJob> {
        let key = (document, side);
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

    use querion_editor::Editor;

    use super::*;

    fn job(document: DocumentId, version: u64) -> ParseJob {
        ParseJob {
            document,
            version,
            grammar: Grammar::Rust,
            text: Rope::from_str("fn a() {}"),
            old: None,
            side: None,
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
        assert_eq!(parses.finished(a, None).map(|j| j.version), Some(3));
        assert!(parses.request(job(a, 4)).is_none());
        assert_eq!(parses.finished(a, None).map(|j| j.version), Some(4));
        assert!(parses.finished(a, None).is_none());
        assert!(parses.finished(b, None).is_none());
        assert_eq!(parses.request(job(a, 5)).map(|j| j.version), Some(5));
    }

    #[test]
    fn base_texts_parse_beside_the_document_text_and_each_other() {
        let (a, _) = two_documents();
        let mut parses = Parses::default();
        let base = |side, generation| ParseJob {
            side: Some(side),
            ..job(a, generation)
        };
        assert!(parses.request(job(a, 1)).is_some());
        assert_eq!(
            parses
                .request(base(ChangesBase::Head, 7))
                .map(|j| j.version),
            Some(7)
        );
        assert_eq!(
            parses
                .request(base(ChangesBase::Index, 7))
                .map(|j| j.version),
            Some(7)
        );
        assert!(parses.request(base(ChangesBase::Head, 8)).is_none());
        assert!(parses.finished(a, None).is_none());
        assert!(parses.finished(a, Some(ChangesBase::Index)).is_none());
        assert_eq!(
            parses
                .finished(a, Some(ChangesBase::Head))
                .map(|j| (j.version, j.side)),
            Some((8, Some(ChangesBase::Head)))
        );
        let done = base(ChangesBase::Index, 8).run();
        assert!(done.side == Some(ChangesBase::Index) && done.tree.is_ok());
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

//! Tree-sitter parses on a worker over a rope clone, one at a time per
//! document.

use std::collections::BTreeMap;

use glyph_core::Rope;
use glyph_editor::{DocumentId, Grammar, Tree};

/// One parse the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct ParseJob {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) grammar: Grammar,
    pub(crate) text: Rope,
    pub(crate) old: Option<Tree>,
}

/// A parse's tree, or why there is none.
#[derive(Debug)]
pub(crate) struct ParseDone {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) tree: Result<Tree, String>,
}

impl ParseJob {
    pub(crate) fn run(self) -> ParseDone {
        let tree = glyph_syntax::parse(self.grammar, &self.text, self.old.as_ref())
            .ok_or_else(|| format!("the {} parser gave up", self.grammar));
        self.done(tree)
    }

    pub(crate) const fn done(&self, tree: Result<Tree, String>) -> ParseDone {
        ParseDone {
            document: self.document,
            version: self.version,
            tree,
        }
    }
}

/// At most one parse runs per document; the newest asked for meanwhile
/// waits, in place of any older waiting one.
#[derive(Debug, Default)]
pub(crate) struct Parses {
    /// A document's entry while its parse runs, with the one waiting.
    running: BTreeMap<DocumentId, Option<ParseJob>>,
}

impl Parses {
    /// The job to start now, or `None` when it waits.
    pub(crate) fn request(&mut self, job: ParseJob) -> Option<ParseJob> {
        if let Some(waiting) = self.running.get_mut(&job.document) {
            *waiting = Some(job);
            return None;
        }
        self.running.insert(job.document, None);
        Some(job)
    }

    /// After the document's running parse finished: the waiting one to
    /// start next.
    pub(crate) fn finished(&mut self, document: DocumentId) -> Option<ParseJob> {
        let next = self.running.remove(&document).flatten();
        if next.is_some() {
            self.running.insert(document, None);
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use glyph_editor::{Editor, Request};

    use super::*;

    fn job(document: DocumentId, version: u64) -> ParseJob {
        ParseJob {
            document,
            version,
            grammar: Grammar::Rust,
            text: Rope::from_str("fn a() {}"),
            old: None,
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
        assert_eq!(parses.finished(a).map(|j| j.version), Some(3));
        assert!(parses.request(job(a, 4)).is_none());
        assert_eq!(parses.finished(a).map(|j| j.version), Some(4));
        assert!(parses.finished(a).is_none());
        assert!(parses.finished(b).is_none());
        assert_eq!(parses.request(job(a, 5)).map(|j| j.version), Some(5));
    }

    #[test]
    fn the_editor_takes_the_tree() {
        let mut editor = Editor::new();
        let document =
            editor.open_document(Rope::from_str("fn a() {}\n"), Some(PathBuf::from("a.rs")));
        let jobs: Vec<ParseJob> = editor
            .take_requests()
            .into_iter()
            .filter_map(|request| match request {
                Request::Parse {
                    document,
                    version,
                    grammar,
                    text,
                    old,
                } => Some(ParseJob {
                    document,
                    version,
                    grammar,
                    text,
                    old,
                }),
                _ => None,
            })
            .collect();
        let [job] = jobs.as_slice() else {
            panic!("{jobs:?}");
        };
        assert_eq!(job.document, document);
        let done = job.clone().run();
        let Ok(tree) = done.tree else {
            panic!("{:?}", done.tree);
        };
        assert!(editor.parse_result(done.document, done.version, tree));
        let failed = job.done(Err("panicked".to_owned()));
        assert_eq!(
            (failed.version, failed.tree.err()),
            (0, Some("panicked".to_owned()))
        );
    }
}

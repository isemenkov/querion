//! The words of a document, indexed on a worker over a rope clone, one
//! document at a time.

use std::collections::BTreeMap;

use querion_core::Rope;
use querion_editor::DocumentId;
use querion_editor::words::{self, WordSet};

/// One index the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct WordsJob {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) text: Rope,
}

/// An index's words, or why there are none.
#[derive(Debug)]
pub(crate) struct WordsDone {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) result: Result<WordSet, String>,
}

impl WordsJob {
    pub(crate) fn run(self) -> WordsDone {
        let set = words::scan(self.text.slice(..));
        self.done(Ok(set))
    }

    pub(crate) const fn done(&self, result: Result<WordSet, String>) -> WordsDone {
        WordsDone {
            document: self.document,
            version: self.version,
            result,
        }
    }
}

/// At most one index runs; meanwhile the newest asked for each document
/// waits, in place of an older one, and they start in document order.
#[derive(Debug, Default)]
pub(crate) struct Indexes {
    running: bool,
    waiting: BTreeMap<DocumentId, WordsJob>,
}

impl Indexes {
    /// The job to start now, or `None` when it waits.
    pub(crate) fn request(&mut self, job: WordsJob) -> Option<WordsJob> {
        if self.running {
            self.waiting.insert(job.document, job);
            return None;
        }
        self.running = true;
        Some(job)
    }

    /// After the running job finished: the next waiting one to start.
    pub(crate) fn finished(&mut self) -> Option<WordsJob> {
        let next = self.waiting.pop_first().map(|(_, job)| job);
        self.running = next.is_some();
        next
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use querion_core::Selection;
    use querion_editor::{CompletionSettings, Editor, Invocation, Request};

    use super::*;

    /// Runs the index jobs the editor asks for and hands their words back.
    fn run_indexes(editor: &mut Editor) -> usize {
        let mut ran = 0;
        for request in editor.take_requests() {
            if let Request::IndexWords {
                document,
                version,
                text,
            } = request
            {
                let done = WordsJob {
                    document,
                    version,
                    text,
                }
                .run();
                let set = done.result.unwrap_or_else(|err| panic!("{err}"));
                assert!(
                    editor
                        .words_result(done.document, done.version, set)
                        .is_ok()
                );
                ran += 1;
            }
        }
        ran
    }

    #[test]
    fn an_opened_document_is_indexed_and_again_a_second_after_an_edit() {
        let mut editor = Editor::with_builtin_commands();
        editor.set_completion_settings(CompletionSettings {
            words: true,
            ..CompletionSettings::default()
        });
        run_indexes(&mut editor);
        let document = editor.open_document(Rope::from_str("alpha beta\n"), None);
        editor
            .show_document(document)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(run_indexes(&mut editor), 1);
        let words = |editor: &Editor| {
            editor
                .document_words(document)
                .map(|set| set.iter().map(str::to_owned).collect::<Vec<_>>())
        };
        assert_eq!(words(&editor), Some(vec!["alpha".into(), "beta".into()]));
        editor
            .set_selection(editor.focused(), Selection::point(0))
            .unwrap_or_else(|err| panic!("{err}"));
        let now = Instant::now();
        editor
            .run("insert_mode", Invocation::new(now))
            .unwrap_or_else(|err| panic!("{err}"));
        editor
            .insert_text("gamma ", now)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(run_indexes(&mut editor), 0);
        let due = editor.deadline().unwrap_or_else(|| panic!("no deadline"));
        assert!(due <= Instant::now() + Duration::from_secs(1));
        editor.tick(due);
        assert_eq!(run_indexes(&mut editor), 1);
        assert_eq!(
            words(&editor),
            Some(vec!["alpha".into(), "beta".into(), "gamma".into()])
        );
    }

    fn job(document: DocumentId, version: u64) -> WordsJob {
        WordsJob {
            document,
            version,
            text: Rope::from_str("alpha beta alpha"),
        }
    }

    #[test]
    fn a_job_indexes_its_text() {
        let mut editor = Editor::new();
        let document = editor.open_document(Rope::new(), None);
        let done = job(document, 4).run();
        assert_eq!(done.version, 4);
        let set = done.result.unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(set.iter().collect::<Vec<_>>(), ["alpha", "beta"]);
        assert_eq!(set.count("alpha"), 2);
    }

    #[test]
    fn one_runs_and_each_document_keeps_its_newest() {
        let mut editor = Editor::new();
        let a = editor.open_document(Rope::new(), None);
        let b = editor.open_document(Rope::new(), None);
        let mut indexes = Indexes::default();
        assert_eq!(indexes.request(job(a, 1)).map(|j| j.version), Some(1));
        assert!(indexes.request(job(b, 1)).is_none());
        assert!(indexes.request(job(a, 2)).is_none());
        assert!(indexes.request(job(a, 3)).is_none());
        let next = indexes.finished().map(|j| (j.document, j.version));
        assert_eq!(next, Some((a, 3)));
        let next = indexes.finished().map(|j| (j.document, j.version));
        assert_eq!(next, Some((b, 1)));
        assert!(indexes.finished().is_none());
        assert_eq!(indexes.request(job(b, 2)).map(|j| j.version), Some(2));
    }
}

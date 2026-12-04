//! Every match of the last search, found on a worker over a rope clone,
//! and the one-at-a-time scheduling it and picker rankings share.

use querion_core::search::{self, Query};
use querion_core::{Range, Rope};
use querion_editor::{DocumentId, HIT_CAP};

/// One find-all the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct FindJob {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) generation: u64,
    pub(crate) pattern: String,
    pub(crate) text: Rope,
}

/// A find-all's matches, or why there are none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FindDone {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) generation: u64,
    pub(crate) result: Result<(Vec<Range>, bool), String>,
}

impl FindJob {
    pub(crate) fn run(self) -> FindDone {
        let result = Query::new(&self.pattern)
            .map(|query| {
                let all = search::find_all(self.text.slice(..), &query, usize::MAX, HIT_CAP);
                (all.ranges, all.capped)
            })
            .map_err(|err| err.to_string());
        self.done(result)
    }

    pub(crate) fn done(&self, result: Result<(Vec<Range>, bool), String>) -> FindDone {
        FindDone {
            document: self.document,
            version: self.version,
            generation: self.generation,
            result,
        }
    }
}

/// At most one job of a kind runs; the newest asked for meanwhile waits,
/// in place of any older waiting one.
#[derive(Debug)]
pub(crate) struct Latest<J> {
    running: bool,
    waiting: Option<J>,
}

impl<J> Default for Latest<J> {
    fn default() -> Self {
        Self {
            running: false,
            waiting: None,
        }
    }
}

impl<J> Latest<J> {
    /// The job to start now, or `None` when it waits.
    pub(crate) fn request(&mut self, job: J) -> Option<J> {
        if self.running {
            self.waiting = Some(job);
            return None;
        }
        self.running = true;
        Some(job)
    }

    /// After the running job finished: the waiting one to start next.
    pub(crate) fn finished(&mut self) -> Option<J> {
        let next = self.waiting.take();
        self.running = next.is_some();
        next
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use querion_core::Selection;
    use querion_editor::{Editor, Invocation, Request};

    use super::*;

    fn job(generation: u64, pattern: &str, text: &str) -> FindJob {
        FindJob {
            document: Editor::new().focused_view().document(),
            version: 3,
            generation,
            pattern: pattern.to_owned(),
            text: Rope::from_str(text),
        }
    }

    #[test]
    fn a_job_finds_every_match_for_its_version() {
        let done = job(7, "ab", "ab x ab").run();
        assert_eq!((done.version, done.generation), (3, 7));
        assert_eq!(
            done.result,
            Ok((vec![Range::new(0, 2), Range::new(5, 7)], false))
        );
        let failed = job(1, "a(", "a").run();
        assert_eq!(failed.result, Err("unclosed group".to_owned()));
    }

    #[test]
    fn one_runs_and_the_newest_waits() {
        let mut finder = Latest::default();
        assert_eq!(
            finder.request(job(1, "a", "")).map(|j| j.generation),
            Some(1)
        );
        assert!(finder.request(job(2, "a", "")).is_none());
        assert!(finder.request(job(3, "a", "")).is_none());
        assert_eq!(finder.finished().map(|j| j.generation), Some(3));
        assert!(finder.request(job(4, "a", "")).is_none());
        assert_eq!(finder.finished().map(|j| j.generation), Some(4));
        assert!(finder.finished().is_none());
        assert_eq!(
            finder.request(job(5, "a", "")).map(|j| j.generation),
            Some(5)
        );
    }

    #[test]
    fn the_editor_takes_the_answer() {
        let mut editor = Editor::with_builtin_commands();
        let document = editor.open_document(Rope::from_str("ab x ab"), None);
        let view = editor
            .open_view(document)
            .unwrap_or_else(|err| panic!("{err}"));
        editor
            .set_selection(view, Selection::single(0, 2))
            .unwrap_or_else(|err| panic!("{err}"));
        editor
            .run("search_selection", Invocation::new(Instant::now()))
            .unwrap_or_else(|err| panic!("{err}"));
        let jobs: Vec<FindJob> = editor
            .take_requests()
            .into_iter()
            .filter_map(|request| match request {
                Request::FindAll {
                    document,
                    version,
                    generation,
                    pattern,
                    text,
                } => Some(FindJob {
                    document,
                    version,
                    generation,
                    pattern,
                    text,
                }),
                _ => None,
            })
            .collect();
        let [job] = jobs.as_slice() else {
            panic!("{jobs:?}");
        };
        let done = job.clone().run();
        let Ok((ranges, capped)) = done.result else {
            panic!("{done:?}");
        };
        assert!(editor.search_result(done.document, done.version, done.generation, ranges, capped));
        let hits = editor.search_hits().map(|hits| hits.ranges().to_vec());
        assert_eq!(hits, Some(vec![Range::new(0, 2), Range::new(5, 7)]));
    }
}

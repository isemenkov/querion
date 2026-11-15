use std::time::{Duration, Instant};

/// Where a kind's items come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Given once, ranked by the query.
    Static,
    /// Appended in chunks, ranked by the query.
    Streamed,
    /// Asked for again per query once typing pauses for `debounce`; the
    /// rows are the answer's, in its order, not ranked.
    Live { debounce: Duration },
}

/// A live picker's searches: the query asked last, when the typed one is
/// due and the number of the newest search.
#[derive(Debug, Clone, Default)]
pub(crate) struct Live {
    pub(crate) asked: Option<String>,
    pub(crate) due: Option<Instant>,
    pub(crate) search: u64,
}

impl Live {
    /// After a key: a query other than the one asked is due `debounce`
    /// from `now`, again from each key; the one asked is not.
    pub(crate) fn note(&mut self, query: &str, now: Instant, debounce: Duration) {
        if self.asked.as_deref() == Some(query) {
            self.due = None;
        } else {
            self.due = Some(now + debounce);
        }
    }

    /// The query to search when it is due at `now`, its search numbered
    /// one past the last; the answers of earlier searches are dropped.
    pub(crate) fn take_due(&mut self, query: &str, now: Instant) -> Option<u64> {
        if self.due.is_none_or(|due| due > now) {
            return None;
        }
        Some(self.start(query))
    }

    /// Starts a search for `query` now.
    pub(crate) fn start(&mut self, query: &str) -> u64 {
        self.due = None;
        self.asked = Some(query.to_owned());
        self.search += 1;
        self.search
    }

    /// Drops the search running and any due: no answer is taken after.
    pub(crate) fn stop(&mut self) {
        self.due = None;
        self.search += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAUSE: Duration = Duration::from_millis(80);

    #[test]
    fn a_query_is_searched_once_typing_pauses() {
        let at = Instant::now();
        let mut live = Live::default();
        live.note("f", at, PAUSE);
        live.note("fn", at + PAUSE / 2, PAUSE);
        assert_eq!(live.take_due("fn", at + PAUSE), None);
        assert_eq!(live.take_due("fn", at + PAUSE * 3 / 2), Some(1));
        assert_eq!(live.take_due("fn", at + PAUSE * 4), None);
        live.note("fn", at + PAUSE * 5, PAUSE);
        assert_eq!(live.due, None);
        live.note("fn x", at + PAUSE * 5, PAUSE);
        live.stop();
        assert_eq!((live.due, live.search), (None, 2));
        assert_eq!(live.start("y"), 3);
        assert_eq!(live.asked.as_deref(), Some("y"));
    }
}

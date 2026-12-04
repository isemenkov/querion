//! Why a server gave no answer, as the minibuffer and the list of
//! messages say it, and the last lines a server wrote to its stderr.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use querion_editor::{MessageId, MessageLevel, ServerFailure, cleaned, first_line};
use querion_lsp::Failure;

/// Lines of a server's stderr kept for its crash, and bytes of each.
pub(super) const STDERR_LINES: usize = 20;
pub(super) const STDERR_LINE_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Why {
    /// The server's error.
    Failed(String),
    /// The text changed under the request.
    Modified,
    /// The server gave it up.
    Cancelled,
    /// The server ended with the request out.
    Ended,
    /// Querion's own reason.
    Own(String),
}

/// Why the request for `what` has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fault {
    pub(super) what: &'static str,
    pub(super) why: Why,
    /// The message kept of it.
    kept: Option<MessageId>,
}

impl Fault {
    pub(super) const fn new(what: &'static str, why: Why) -> Self {
        Self {
            what,
            why,
            kept: None,
        }
    }

    /// The server answered with an error.
    pub(super) fn answered(what: &'static str, failure: Failure, message: String) -> Self {
        let why = match failure {
            Failure::Failed => Why::Failed(message),
            Failure::ContentModified => Why::Modified,
            Failure::Cancelled => Why::Cancelled,
        };
        Self::new(what, why)
    }

    pub(super) const fn own(what: &'static str, text: String) -> Self {
        Self::new(what, Why::Own(text))
    }

    /// What the list keeps of it.
    pub(super) fn message(&self) -> Option<(MessageLevel, String)> {
        let what = self.what;
        match &self.why {
            Why::Failed(message) => Some((
                MessageLevel::Error,
                format!("{what} failed: {}", message.trim_start()),
            )),
            Why::Modified => Some((
                MessageLevel::Info,
                format!("{what} dropped, the text changed"),
            )),
            Why::Cancelled => Some((
                MessageLevel::Info,
                format!("{what} cancelled by the server"),
            )),
            Why::Ended | Why::Own(_) => None,
        }
    }

    pub(super) const fn set_kept(&mut self, id: MessageId) {
        self.kept = Some(id);
    }

    /// What the minibuffer says of it, the server being `name`.
    pub(super) fn line(&self, name: &str) -> String {
        match &self.why {
            Why::Failed(message) => {
                let message = cleaned(message);
                match first_line(&message) {
                    "" => format!("{name}: {} failed", self.what),
                    line => format!("{name}: {} failed: {line}", self.what),
                }
            }
            Why::Modified => format!("{name} dropped the request, the text changed"),
            Why::Cancelled => format!("{name} cancelled the request"),
            Why::Ended => format!("{name} ended before answering"),
            Why::Own(text) => text.clone(),
        }
    }

    /// As the editor shows it; only the server's own error marks the
    /// status bar.
    pub(super) fn shown(&self, name: &str) -> ServerFailure {
        ServerFailure {
            text: self.line(name),
            message: self.kept.filter(|_| matches!(self.why, Why::Failed(_))),
        }
    }
}

/// The last lines of a server's stderr.
#[derive(Debug, Clone, Default)]
pub(super) struct Tail(Arc<Mutex<VecDeque<String>>>);

impl Tail {
    pub(super) fn push(&self, line: &str) {
        let Ok(mut lines) = self.0.lock() else {
            return;
        };
        let end = line.floor_char_boundary(STDERR_LINE_BYTES);
        if lines.len() == STDERR_LINES {
            lines.pop_front();
        }
        lines.push_back(line[..end].to_owned());
    }

    pub(super) fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .map_or_default(|lines| lines.iter().cloned().collect())
    }
}

/// `text`, and the lines under it when there are some.
pub(super) fn with_lines(text: &str, lines: &[String]) -> String {
    if lines.is_empty() {
        text.to_owned()
    } else {
        format!("{text}\n\n{}", lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faults_say_what_failed() {
        let failed = |message: &str| {
            Fault::answered("definition", Failure::Failed, message.to_owned()).line("vls")
        };
        assert_eq!(failed("no project"), "vls: definition failed: no project");
        assert_eq!(
            failed("\n\u{1b}[31m<semantic> Error\u{1b}[0m\nundefined\n"),
            "vls: definition failed: <semantic> Error"
        );
        assert_eq!(failed(""), "vls: definition failed");
        let line = |failure| Fault::answered("hover", failure, "x".to_owned()).line("vls");
        assert_eq!(
            line(Failure::ContentModified),
            "vls dropped the request, the text changed"
        );
        assert_eq!(line(Failure::Cancelled), "vls cancelled the request");
        assert_eq!(
            Fault::new("hover", Why::Ended).line("vls"),
            "vls ended before answering"
        );
        assert_eq!(Fault::own("hover", "why".to_owned()).line("vls"), "why");
    }

    #[test]
    fn only_answers_of_the_server_are_kept() {
        let kept = |failure| Fault::answered("hover", failure, "a\nb".to_owned()).message();
        assert_eq!(
            kept(Failure::Failed),
            Some((MessageLevel::Error, "hover failed: a\nb".to_owned()))
        );
        assert_eq!(
            kept(Failure::Cancelled).map(|(level, _)| level),
            Some(MessageLevel::Info)
        );
        assert_eq!(Fault::new("hover", Why::Ended).message(), None);
        assert_eq!(Fault::own("hover", "x".to_owned()).message(), None);
    }

    #[test]
    fn the_tail_keeps_the_last_lines_cut() {
        let tail = Tail::default();
        for n in 0..STDERR_LINES + 3 {
            tail.push(&format!("line {n}"));
        }
        let lines = tail.lines();
        assert_eq!(lines.len(), STDERR_LINES);
        assert_eq!(lines.first().map(String::as_str), Some("line 3"));
        tail.push(&"é".repeat(STDERR_LINE_BYTES));
        assert_eq!(
            tail.lines().last().map(String::len),
            Some(STDERR_LINE_BYTES)
        );
        assert_eq!(with_lines("crashed", &[]), "crashed");
        assert_eq!(
            with_lines("crashed", &["a".to_owned(), "b".to_owned()]),
            "crashed\n\na\nb"
        );
    }
}

use std::error::Error;
use std::fmt;

use querion_core::search::SearchError;
use querion_core::{ChangeError, HistoryError};

use crate::document::{DocumentId, ReadOnly};
use crate::request::PasteError;
use crate::view::ViewId;
use crate::window::WindowId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorError {
    UnknownDocument(DocumentId),
    UnknownView(ViewId),
    UnknownWindow(WindowId),
    LastView,
    /// The only window cannot be closed; quitting closes it.
    LastWindow,
    /// A split of the focused view would leave a half too small to read.
    NoRoom,
    UnknownCommand(String),
    DuplicateCommand(&'static str),
    SelectionOutOfBounds {
        len: usize,
    },
    History(HistoryError),
    ReadOnly(ReadOnly),
    NoPath,
    NoArgument(String),
    MissingArgument {
        command: String,
        what: &'static str,
    },
    UnknownRegister(char),
    EmptyRegister(char),
    PasteTooLarge,
    Paste(PasteError),
    /// Input that came while a paste was read, beyond what is held.
    InputDropped,
    OnlySelection,
    NoMatchingBracket,
    NotALineNumber(String),
    InvalidPattern(SearchError),
    /// More selected text than a regex selection or replace scans.
    SelectionTooLarge,
    ReplaceSyntax,
    /// The document has no grammar.
    NoSyntax,
    /// The document has a grammar but its first parse has not come back.
    SyntaxNotReady,
    /// No range of the selection has the named text object around it.
    NoTextObject(&'static str),
    UnknownTextObject(char),
    NoLanguageServer,
    UnknownSurround(char),
    /// No range of the selection has the named pair around it.
    NoSurround(String),
    /// The pairs two ranges found share a character in different roles,
    /// or one lies where another range's edit goes.
    SurroundOverlap,
    NotATagName(String),
    /// An experimental command whose experiment is off.
    ExperimentOff(String),
    NotAMarkName(char),
    NoMark(char),
    /// Closing a modified document without `!`.
    Unsaved,
}

impl fmt::Display for EditorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownDocument(id) => write!(f, "document {id} does not exist"),
            Self::UnknownView(id) => write!(f, "view {id} does not exist"),
            Self::UnknownWindow(id) => write!(f, "window {id} does not exist"),
            Self::LastView => write!(f, "the last view cannot be closed"),
            Self::LastWindow => write!(f, "the last window cannot be closed"),
            Self::NoRoom => write!(f, "no room to split the view"),
            Self::UnknownCommand(name) => write!(f, "no command named {name}"),
            Self::DuplicateCommand(name) => {
                write!(f, "a command named {name} is already registered")
            }
            Self::SelectionOutOfBounds { len } => {
                write!(f, "the selection does not fit in the text ({len} chars)")
            }
            Self::History(err) => write!(f, "{err}"),
            Self::ReadOnly(why) => write!(f, "the file is read-only: {}", why.reason()),
            Self::NoPath => write!(f, "the document has no file to save to"),
            Self::NoArgument(name) => write!(f, "{name} takes no argument"),
            Self::MissingArgument { command, what } => write!(f, "{command} needs a {what}"),
            Self::UnknownRegister(name) => write!(f, "no register named {name}"),
            Self::EmptyRegister(name) => write!(f, "register {name} is empty"),
            Self::PasteTooLarge => write!(f, "the paste is too large"),
            Self::Paste(err) => write!(f, "{err}"),
            Self::InputDropped => write!(f, "input dropped while waiting for the clipboard"),
            Self::OnlySelection => write!(f, "cannot remove the only selection"),
            Self::NoMatchingBracket => write!(f, "no matching bracket"),
            Self::NotALineNumber(arg) => write!(f, "not a line number: {arg}"),
            Self::InvalidPattern(err) => write!(f, "invalid regex: {err}"),
            Self::SelectionTooLarge => write!(f, "selection too large to search"),
            Self::ReplaceSyntax => write!(
                f,
                "replace takes /pattern/replacement/, with any delimiter in place of /"
            ),
            Self::NoSyntax => write!(f, "no syntax tree for this file"),
            Self::SyntaxNotReady => write!(f, "the syntax tree is not ready yet"),
            Self::NoTextObject(name) => write!(f, "no {name} here"),
            Self::UnknownTextObject(c) => write!(f, "unknown text object: {c}"),
            Self::NoLanguageServer => write!(f, "no language server for this file"),
            Self::UnknownSurround(c) => write!(f, "unknown surround character: {c}"),
            Self::NoSurround(name) => write!(f, "no surrounding {name} here"),
            Self::SurroundOverlap => write!(f, "surround pairs overlap"),
            Self::NotATagName(input) => write!(f, "not a tag name: {input}"),
            Self::ExperimentOff(name) => {
                write!(f, "{name} is an experimental feature that is off")
            }
            Self::NotAMarkName(c) => write!(f, "not a mark name: {c}"),
            Self::NoMark(c) => write!(f, "no mark {c}"),
            Self::Unsaved => write!(f, "the document has unsaved changes, add ! to close it"),
        }
    }
}

impl Error for EditorError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::History(err) => Some(err),
            Self::Paste(err) => Some(err),
            Self::InvalidPattern(err) => Some(err),
            _ => None,
        }
    }
}

impl From<HistoryError> for EditorError {
    fn from(err: HistoryError) -> Self {
        Self::History(err)
    }
}

impl From<SearchError> for EditorError {
    fn from(err: SearchError) -> Self {
        Self::InvalidPattern(err)
    }
}

impl From<ChangeError> for EditorError {
    fn from(err: ChangeError) -> Self {
        Self::History(HistoryError::Change(err))
    }
}

#[cfg(test)]
mod tests {
    use querion_core::Revision;

    use super::*;

    #[test]
    fn window_errors_name_the_window() {
        assert_eq!(
            EditorError::UnknownWindow(WindowId(3)).to_string(),
            "window 3 does not exist"
        );
        assert_eq!(
            EditorError::LastWindow.to_string(),
            "the last window cannot be closed"
        );
    }

    #[test]
    fn display_names_the_values() {
        let cases = [
            (
                EditorError::UnknownDocument(DocumentId(3)),
                "document 3 does not exist",
            ),
            (EditorError::UnknownView(ViewId(4)), "view 4 does not exist"),
            (EditorError::LastView, "the last view cannot be closed"),
            (EditorError::NoRoom, "no room to split the view"),
            (
                EditorError::UnknownCommand("move_up".into()),
                "no command named move_up",
            ),
            (
                EditorError::DuplicateCommand("undo"),
                "a command named undo is already registered",
            ),
            (
                EditorError::SelectionOutOfBounds { len: 7 },
                "the selection does not fit in the text (7 chars)",
            ),
            (
                EditorError::History(HistoryError::UnknownRevision {
                    revision: Revision::new(9),
                    len: 2,
                }),
                "revision 9 does not exist, the history has 2 revisions",
            ),
            (
                EditorError::ReadOnly(ReadOnly::InvalidUtf8),
                "the file is read-only: invalid UTF-8",
            ),
            (
                EditorError::ReadOnly(ReadOnly::Binary),
                "the file is read-only: binary",
            ),
            (EditorError::NoPath, "the document has no file to save to"),
            (EditorError::NoArgument("q".into()), "q takes no argument"),
            (
                EditorError::MissingArgument {
                    command: "open".into(),
                    what: "path",
                },
                "open needs a path",
            ),
            (EditorError::UnknownRegister('Q'), "no register named Q"),
            (EditorError::EmptyRegister('a'), "register a is empty"),
            (EditorError::PasteTooLarge, "the paste is too large"),
            (
                EditorError::Paste(PasteError::NoText),
                "clipboard has no text",
            ),
            (
                EditorError::Paste(PasteError::NotUtf8),
                "clipboard text is not UTF-8",
            ),
            (
                EditorError::Paste(PasteError::TooLarge),
                "clipboard text too large",
            ),
            (
                EditorError::Paste(PasteError::Unavailable),
                "system clipboard not available",
            ),
            (
                EditorError::Paste(PasteError::TimedOut),
                "clipboard did not answer",
            ),
            (
                EditorError::Paste(PasteError::Failed("broken pipe".into())),
                "cannot read the clipboard: broken pipe",
            ),
            (
                EditorError::InputDropped,
                "input dropped while waiting for the clipboard",
            ),
            (
                EditorError::OnlySelection,
                "cannot remove the only selection",
            ),
            (EditorError::NoMatchingBracket, "no matching bracket"),
            (
                EditorError::NotALineNumber("x".into()),
                "not a line number: x",
            ),
            (
                EditorError::SelectionTooLarge,
                "selection too large to search",
            ),
            (
                EditorError::ReplaceSyntax,
                "replace takes /pattern/replacement/, with any delimiter in place of /",
            ),
        ];
        for (err, text) in cases {
            assert_eq!(err.to_string(), text);
        }
    }

    #[test]
    fn syntax_and_text_object_errors() {
        let cases = [
            (EditorError::NoSyntax, "no syntax tree for this file"),
            (
                EditorError::SyntaxNotReady,
                "the syntax tree is not ready yet",
            ),
            (EditorError::NoTextObject("function"), "no function here"),
            (EditorError::NoTextObject("( pair"), "no ( pair here"),
            (
                EditorError::UnknownTextObject('x'),
                "unknown text object: x",
            ),
            (
                EditorError::NoLanguageServer,
                "no language server for this file",
            ),
            (
                EditorError::UnknownSurround('w'),
                "unknown surround character: w",
            ),
            (
                EditorError::NoSurround("brackets".into()),
                "no surrounding brackets here",
            ),
            (EditorError::SurroundOverlap, "surround pairs overlap"),
            (EditorError::NotATagName("1a".into()), "not a tag name: 1a"),
            (EditorError::NotAMarkName('1'), "not a mark name: 1"),
            (EditorError::NoMark('b'), "no mark b"),
            (
                EditorError::ExperimentOff("demo".into()),
                "demo is an experimental feature that is off",
            ),
        ];
        for (err, text) in cases {
            assert_eq!(err.to_string(), text);
        }
    }

    #[test]
    fn source_is_the_history_error() {
        let inner = HistoryError::Change(ChangeError::EditsOverlap { at: 1 });
        let err = EditorError::from(inner);
        let source = err.source().map(ToString::to_string);
        assert_eq!(source, Some(inner.to_string()));
        assert!(EditorError::LastView.source().is_none());
        let paste = EditorError::Paste(PasteError::NoText);
        assert_eq!(
            paste.source().map(ToString::to_string),
            Some("clipboard has no text".to_owned())
        );
    }

    #[test]
    fn invalid_patterns_carry_the_parser_message() {
        let Err(inner) = querion_core::search::Query::new("a(") else {
            panic!("a( compiled");
        };
        let err = EditorError::from(inner.clone());
        assert_eq!(err.to_string(), "invalid regex: unclosed group");
        assert_eq!(
            err.source().map(ToString::to_string),
            Some(inner.to_string())
        );
    }

    #[test]
    fn change_error_converts_through_history() {
        let change = ChangeError::EditsOverlap { at: 2 };
        assert_eq!(
            EditorError::from(change),
            EditorError::History(HistoryError::Change(change))
        );
    }
}

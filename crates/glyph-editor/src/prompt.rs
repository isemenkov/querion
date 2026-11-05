use std::collections::VecDeque;

use glyph_core::RopeSlice;
use glyph_core::grapheme::{
    next_grapheme_boundary, prev_grapheme_boundary, snap_to_grapheme_next, snap_to_grapheme_prev,
};

/// Accepted lines kept for `up` / `down`, apart for `:` lines and
/// patterns.
pub const HISTORY_LEN: usize = 100;

/// What a pattern prompt does with the pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchKind {
    /// `/`: the next match.
    Forward,
    /// `?`: the previous match.
    Backward,
    /// `s`: each range becomes its matches.
    Select,
    /// `S`: each range becomes the parts between its matches.
    Split,
    /// `K`: ranges with a match stay.
    Keep,
    /// `A-K`: ranges with a match go.
    Remove,
}

impl SearchKind {
    /// The prompt's label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Forward => "search: ",
            Self::Backward => "rsearch: ",
            Self::Select => "select: ",
            Self::Split => "split: ",
            Self::Keep => "keep: ",
            Self::Remove => "remove: ",
        }
    }
}

/// What an open prompt asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    /// A `:` command line.
    Command,
    /// A regex pattern, previewed while typed.
    Search(SearchKind),
    /// Whether to quit with unsaved documents; `save` is false when one of
    /// them cannot be saved, so `y` is not offered.
    Quit { save: bool },
    /// Whether to restore the documents a crashed session left: `y`
    /// restores, `n` discards, `esc` keeps them for later.
    Recover,
}

/// One line of input read in the minibuffer: a label, the text typed after
/// it and the cursor in it as a char index on a grapheme boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    kind: PromptKind,
    label: String,
    input: String,
    cursor: usize,
    browse: Option<Browse>,
    completion: Option<Completion>,
}

/// Where `up` / `down` are in the history: the index of the line shown
/// and the input typed before browsing, which lines must start with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Browse {
    at: usize,
    typed: String,
}

/// Names matching what was typed before the first `tab`, and the one
/// shown, if cycling started.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Completion {
    matches: Vec<String>,
    shown: Option<usize>,
}

impl Prompt {
    pub(crate) fn new(kind: PromptKind, label: impl Into<String>) -> Self {
        Self {
            kind,
            label: label.into(),
            input: String::new(),
            cursor: 0,
            browse: None,
            completion: None,
        }
    }

    #[must_use]
    pub const fn kind(&self) -> &PromptKind {
        &self.kind
    }

    /// Drawn before the input: `:` or the question.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    #[must_use]
    pub fn input(&self) -> &str {
        &self.input
    }

    /// In chars from the start of the input.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    fn text(&self) -> RopeSlice<'_> {
        RopeSlice::from(self.input.as_str())
    }

    fn byte(&self, char_idx: usize) -> usize {
        self.input
            .char_indices()
            .nth(char_idx)
            .map_or(self.input.len(), |(byte, _)| byte)
    }

    fn len_chars(&self) -> usize {
        self.input.chars().count()
    }

    fn edited(&mut self) {
        self.browse = None;
        self.completion = None;
    }

    pub(crate) fn insert(&mut self, text: &str) {
        let at = self.byte(self.cursor);
        self.input.insert_str(at, text);
        let end = self.cursor + text.chars().count();
        self.cursor = snap_to_grapheme_next(self.text(), end);
        self.edited();
    }

    fn remove(&mut self, from: usize, to: usize) {
        let (start, end) = (self.byte(from), self.byte(to));
        self.input.replace_range(start..end, "");
        self.cursor = from;
        self.edited();
    }

    pub(crate) fn backspace(&mut self) {
        let from = prev_grapheme_boundary(self.text(), self.cursor);
        self.remove(from, self.cursor);
    }

    pub(crate) fn delete(&mut self) {
        let to = next_grapheme_boundary(self.text(), self.cursor);
        self.remove(self.cursor, to);
    }

    pub(crate) fn left(&mut self) {
        self.cursor = prev_grapheme_boundary(self.text(), self.cursor);
        self.edited();
    }

    pub(crate) fn right(&mut self) {
        self.cursor = next_grapheme_boundary(self.text(), self.cursor);
        self.edited();
    }

    pub(crate) fn home(&mut self) {
        self.cursor = 0;
        self.edited();
    }

    pub(crate) fn end(&mut self) {
        self.cursor = self.len_chars();
        self.edited();
    }

    pub(crate) fn clear_to_start(&mut self) {
        self.remove(0, self.cursor);
    }

    /// Back over spaces, then over the word before them.
    pub(crate) fn delete_word_back(&mut self) {
        let chars: Vec<char> = self.input.chars().take(self.cursor).collect();
        let mut from = chars.len();
        while from > 0 && chars[from - 1].is_whitespace() {
            from -= 1;
        }
        while from > 0 && !chars[from - 1].is_whitespace() {
            from -= 1;
        }
        let from = snap_to_grapheme_prev(self.text(), from);
        self.remove(from, self.cursor);
    }

    fn set_input(&mut self, input: String) {
        self.input = input;
        self.cursor = self.len_chars();
    }

    /// `back` goes to older lines. Only lines starting with what was typed
    /// before browsing are shown; past the newest the typed input returns.
    pub(crate) fn browse(&mut self, history: &VecDeque<String>, back: bool) {
        self.completion = None;
        let browse = self.browse.take().unwrap_or_else(|| Browse {
            at: history.len(),
            typed: self.input.clone(),
        });
        let matches = |line: &&String| line.starts_with(&browse.typed);
        let found = if back {
            history
                .iter()
                .enumerate()
                .take(browse.at)
                .rev()
                .find(|(_, line)| matches(line))
        } else {
            history
                .iter()
                .enumerate()
                .skip(browse.at + 1)
                .find(|(_, line)| matches(line))
        };
        match found {
            Some((at, line)) => {
                self.set_input(line.clone());
                self.browse = Some(Browse { at, ..browse });
            }
            None if back => self.browse = Some(browse),
            None => self.set_input(browse.typed),
        }
    }

    /// First press: the longest prefix every name starting with the input
    /// shares; once that adds nothing, each press shows the next match,
    /// `back` the previous one. Nothing happens without a match or when
    /// the input has a space or `!`.
    pub(crate) fn complete<'a>(&mut self, names: impl Iterator<Item = &'a str>, back: bool) {
        self.browse = None;
        if let Some(completion) = &mut self.completion {
            let len = completion.matches.len();
            let next = match (completion.shown, back) {
                (None, false) => 0,
                (None, true) => len - 1,
                (Some(n), false) => (n + 1) % len,
                (Some(n), true) => (n + len - 1) % len,
            };
            completion.shown = Some(next);
            let name = completion.matches[next].clone();
            self.set_input(name);
            return;
        }
        if self.input.contains([' ', '!']) {
            return;
        }
        let mut matches: Vec<String> = names
            .filter(|name| name.starts_with(&self.input))
            .map(str::to_owned)
            .collect();
        matches.sort_unstable();
        matches.dedup();
        let Some(first) = matches.first() else {
            return;
        };
        let common = matches.iter().fold(first.as_str(), |common, name| {
            let len = common
                .char_indices()
                .zip(name.chars())
                .find(|((_, a), b)| a != b)
                .map_or(common.len().min(name.len()), |((at, _), _)| at);
            &common[..len]
        });
        let common = common.to_owned();
        let mut completion = Completion {
            matches,
            shown: None,
        };
        if common.len() > self.input.len() {
            self.set_input(common);
        } else {
            let n = if back {
                completion.matches.len() - 1
            } else {
                0
            };
            completion.shown = Some(n);
            self.set_input(completion.matches[n].clone());
        }
        self.completion = Some(completion);
    }
}

/// Adds an accepted line: not empty, not the same as the newest, the
/// oldest dropped past `HISTORY_LEN`.
pub(crate) fn remember(history: &mut VecDeque<String>, line: &str) {
    if line.trim().is_empty() || history.back().is_some_and(|last| last == line) {
        return;
    }
    if history.len() == HISTORY_LEN {
        history.pop_front();
    }
    history.push_back(line.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(input: &str) -> Prompt {
        let mut prompt = Prompt::new(PromptKind::Command, ":");
        prompt.insert(input);
        prompt
    }

    #[test]
    fn insert_lands_after_a_whole_cluster() {
        let mut p = prompt("e");
        p.insert("\u{301}");
        assert_eq!(p.input(), "e\u{301}");
        assert_eq!(p.cursor(), 2);
        p.home();
        p.insert("x");
        assert_eq!(p.input(), "xe\u{301}");
        assert_eq!(p.cursor(), 1);
    }

    #[test]
    fn word_back_stops_at_the_space_before_the_word() {
        let mut p = prompt("w a b  ");
        p.delete_word_back();
        assert_eq!(p.input(), "w a ");
        p.delete_word_back();
        assert_eq!(p.input(), "w ");
        p.delete_word_back();
        assert_eq!(p.input(), "");
        p.delete_word_back();
        assert_eq!(p.input(), "");
    }

    #[test]
    fn remember_skips_blank_and_repeated_lines() {
        let mut history = VecDeque::new();
        remember(&mut history, "w");
        remember(&mut history, "w");
        remember(&mut history, "  ");
        remember(&mut history, "q");
        remember(&mut history, "w");
        assert_eq!(history, ["w", "q", "w"]);
        for n in 0..HISTORY_LEN {
            remember(&mut history, &n.to_string());
        }
        assert_eq!(history.len(), HISTORY_LEN);
        assert_eq!(history.front().map(String::as_str), Some("0"));
    }
}

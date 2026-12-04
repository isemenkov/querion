use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use querion_db_protocol::{KeyringItem, SessionId};
use querion_git::{ObjectId, Repo};

use crate::line::{self, LineInput};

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

    /// Whether it selects one match, `/` and `?`, rather than working on
    /// every match.
    #[must_use]
    pub const fn picks_one(self) -> bool {
        matches!(self, Self::Forward | Self::Backward)
    }
}

/// What the tag prompt of a surround command does with the tag typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagAction {
    /// `m s t`: wraps every range in the tag.
    Add,
    /// `m r <find> t`: replaces the `count`-th pair of `find` around
    /// every range with the tag.
    Replace { find: char, count: usize },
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
    /// Whether to delete files: `y` deletes, any other key keeps them.
    FileQuestion,
    /// Whether to abort the merge, rebase, cherry-pick or revert: `y`
    /// aborts, any other key keeps it.
    GitAbort,
    /// Whether to detach `HEAD` of the repository at `root` at commit
    /// `id`: `y` switches there, any other key keeps `HEAD`.
    GitDetach { root: PathBuf, id: ObjectId },
    /// Whether to reword commit `id` of `repo`, which a remote branch
    /// contains: `y` opens its message, any other key does nothing.
    GitReword { repo: Repo, id: ObjectId },
    /// The tag of a surround command: its name and attributes.
    SurroundTag(TagAction),
    /// The new name of the symbol `rename_symbol` renames.
    Rename,
    /// The name of a branch to create.
    Branch,
    /// The `ssh://` target `ssh_connect` starts a Querion on.
    SshTarget,
    /// The database file `database_open` opens.
    DatabaseFile,
    /// The statement `database_statement` runs in this connection; kept
    /// in memory only.
    Statement(SessionId),
    /// An answer git or ssh asks for during a push, pull or fetch: a
    /// username or a host-key `yes/no`.
    Answer,
    /// A password, passphrase, PIN or token git, ssh or a database asks
    /// for: nothing of it is drawn, as on a terminal; kept in no history, overwritten
    /// when the prompt closes.
    Secret,
    /// Whether to keep a database's password in the keyring: `y` keeps,
    /// `n` and `esc` do not.
    KeepPassword,
    /// Whether to delete a password from the keyring: `y` deletes, any
    /// other key keeps it.
    ForgetPassword(KeyringItem),
    /// Whether to bind the shared connection named to this project alone:
    /// `y` binds it, any other key keeps it shared.
    BindOnly(String),
    /// The value of a field of the connection form; the form comes back
    /// when it closes.
    FormField(crate::database::ConnectionField),
    /// The user to connect as to a container whose variables name none.
    ContainerUser,
    /// A secret typed for the connection form, drawn and kept as
    /// `Secret` is; the form comes back when it closes.
    FormSecret(FormSecret),
    /// Whether to keep the password given in the connection form in the
    /// keyring: `y` keeps it, `n` saves without it, any other key goes
    /// back to the form.
    KeepFormPassword,
    /// Whether to drop the changes of the connection form: `y` drops
    /// them, any other key goes back to the form.
    DiscardForm,
    /// Whether to remove connection `name`: with `here`, `p` takes it
    /// from this project and `e` removes it everywhere; else `y` removes
    /// it. Any other key keeps it.
    RemoveConnection { name: String, here: bool },
    /// Whether to run a statement a danger was found in: `y` asks the
    /// next question or runs, any other key runs nothing.
    DatabaseQuestion,
    /// Whether to roll back an open transaction to go on: `y` does what
    /// waited, any other key keeps the transaction.
    DatabaseRollback(crate::database_console::RollbackThen),
    /// The file `database_export` writes, on this machine.
    ExportPath,
    /// Whether the export replaces the file there: `y` replaces it, any
    /// other key exports nothing.
    ExportReplace,
}

impl PromptKind {
    /// Whether it reads a line of text rather than a yes / no key.
    #[must_use]
    pub const fn takes_text(&self) -> bool {
        match self {
            Self::Command
            | Self::Search(_)
            | Self::SurroundTag(_)
            | Self::Rename
            | Self::Branch
            | Self::SshTarget
            | Self::DatabaseFile
            | Self::Statement(_)
            | Self::Answer
            | Self::Secret
            | Self::FormField(_)
            | Self::ContainerUser
            | Self::FormSecret(_)
            | Self::ExportPath => true,
            Self::Quit { .. }
            | Self::Recover
            | Self::FileQuestion
            | Self::GitAbort
            | Self::GitDetach { .. }
            | Self::GitReword { .. }
            | Self::KeepPassword
            | Self::ForgetPassword(_)
            | Self::BindOnly(_)
            | Self::KeepFormPassword
            | Self::DiscardForm
            | Self::RemoveConnection { .. }
            | Self::DatabaseQuestion
            | Self::DatabaseRollback(_)
            | Self::ExportReplace => false,
        }
    }
}

impl PromptKind {
    /// Whether nothing of its input is drawn, kept or left in memory.
    #[must_use]
    pub const fn is_secret(&self) -> bool {
        matches!(self, Self::Secret | Self::FormSecret(_))
    }
}

/// What a secret prompt of the connection form asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormSecret {
    Password,
    /// A connection URL, which may hold a password.
    Url,
}

/// The `id` of the next prompt made.
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Bytes a secret prompt has room for before its text moves.
const SECRET_ROOM: usize = 256;
/// As `SECRET_ROOM`, for a URL.
const URL_ROOM: usize = 4096;

/// One line of input read in the minibuffer: a label, the text typed after
/// it and the cursor in it as a char index on a grapheme boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// Unique among the prompts made while Querion runs.
    id: u64,
    kind: PromptKind,
    label: String,
    line: LineInput,
    browse: Option<Browse>,
    completion: Option<Completion>,
    /// `C-r` was pressed: the next key names the register to insert.
    naming_register: bool,
}

/// Where `up` / `down` are in the history: the index of the line shown
/// and the input typed before browsing, which lines must start with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Browse {
    at: usize,
    typed: String,
}

/// Names matching what was typed before the first `tab`, the input
/// before the name, and the one shown, if cycling started.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Completion {
    head: String,
    matches: Vec<String>,
    shown: Option<usize>,
}

impl Prompt {
    pub(crate) fn new(kind: PromptKind, label: impl Into<String>) -> Self {
        let mut line = LineInput::default();
        if kind == PromptKind::FormSecret(FormSecret::Url) {
            line.reserve(URL_ROOM);
        } else if kind.is_secret() {
            line.reserve(SECRET_ROOM);
        }
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            kind,
            label: label.into(),
            line,
            browse: None,
            completion: None,
            naming_register: false,
        }
    }

    /// With `input` typed, the cursor after it.
    pub(crate) fn with_input(kind: PromptKind, label: impl Into<String>, input: String) -> Self {
        let mut prompt = Self::new(kind, label);
        prompt.set_input(input);
        prompt
    }

    pub(crate) const fn id(&self) -> u64 {
        self.id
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
        self.line.text()
    }

    /// In chars from the start of the input.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.line.cursor()
    }

    /// Whether `C-r` waits for a register name.
    #[must_use]
    pub const fn naming_register(&self) -> bool {
        self.naming_register
    }

    pub(crate) const fn set_naming_register(&mut self, naming: bool) {
        self.naming_register = naming;
    }

    fn edited(&mut self) {
        self.browse = None;
        self.completion = None;
    }

    pub(crate) fn insert(&mut self, text: &str) {
        self.line.insert(text);
        self.edited();
    }

    /// `text` made one line, then inserted: one trailing line break is
    /// cut, other line breaks and tabs become a space each, other
    /// control characters are dropped.
    pub(crate) fn insert_pasted(&mut self, text: &str) {
        let text = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix(['\n', '\r']))
            .unwrap_or(text);
        let mut one_line = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    chars.next_if_eq(&'\n');
                    one_line.push(' ');
                }
                '\n' | '\t' => one_line.push(' '),
                c if c.is_control() => {}
                c => one_line.push(c),
            }
        }
        self.insert(&one_line);
        line::wipe(one_line);
    }

    pub(crate) fn backspace(&mut self) {
        self.line.backspace();
        self.edited();
    }

    pub(crate) fn delete(&mut self) {
        self.line.delete();
        self.edited();
    }

    pub(crate) fn left(&mut self) {
        self.line.left();
        self.edited();
    }

    pub(crate) fn right(&mut self) {
        self.line.right();
        self.edited();
    }

    pub(crate) fn home(&mut self) {
        self.line.home();
        self.edited();
    }

    pub(crate) fn end(&mut self) {
        self.line.end();
        self.edited();
    }

    pub(crate) fn clear_to_start(&mut self) {
        self.line.clear_to_start();
        self.edited();
    }

    /// Back over spaces, then over the word before them.
    pub(crate) fn delete_word_back(&mut self) {
        self.line.delete_word_back();
        self.edited();
    }

    fn set_input(&mut self, input: String) {
        self.line.set(input);
    }

    /// `back` goes to older lines. Only lines starting with what was typed
    /// before browsing are shown; past the newest the typed input returns.
    pub(crate) fn browse(&mut self, history: &VecDeque<String>, back: bool) {
        self.completion = None;
        if let Some(input) = browse(history, &mut self.browse, self.line.text(), back) {
            self.set_input(input);
        }
    }

    /// First press: the longest prefix every name starting with the input
    /// shares; once that adds nothing, each press shows the next match,
    /// `back` the previous one. Nothing happens without a match or when
    /// the input has a space or `!`.
    pub(crate) fn complete<'a>(&mut self, names: impl Iterator<Item = &'a str>, back: bool) {
        self.complete_after(0, names, back);
    }

    /// As `complete`, for the input from byte `at` on, the text before it
    /// kept.
    pub(crate) fn complete_after<'a>(
        &mut self,
        at: usize,
        names: impl Iterator<Item = &'a str>,
        back: bool,
    ) {
        let typed = self.line.text().get(at..).unwrap_or_default();
        if self.completion.is_none() && typed.contains([' ', '!']) {
            self.browse = None;
            return;
        }
        self.complete_path(at, names, back);
    }

    /// The only match was completed in whole: `tab` starts anew after it.
    pub(crate) fn finish_single_completion(&mut self) {
        self.completion
            .take_if(|completion| completion.matches.len() == 1);
    }

    /// As `complete_after`, for input that may have spaces and `!`.
    pub(crate) fn complete_path<'a>(
        &mut self,
        at: usize,
        names: impl Iterator<Item = &'a str>,
        back: bool,
    ) {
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
            let input = format!("{}{}", completion.head, completion.matches[next]);
            self.set_input(input);
            return;
        }
        let Some((head, typed)) = self.line.text().split_at_checked(at) else {
            return;
        };
        let (head, typed) = (head.to_owned(), typed.to_owned());
        let mut matches: Vec<String> = names
            .filter(|name| name.starts_with(&typed))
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
            head,
            matches,
            shown: None,
        };
        if common.len() > typed.len() {
            self.set_input(format!("{}{common}", completion.head));
        } else {
            let n = if back {
                completion.matches.len() - 1
            } else {
                0
            };
            completion.shown = Some(n);
            self.set_input(format!("{}{}", completion.head, completion.matches[n]));
        }
        self.completion = Some(completion);
    }
}

impl Drop for Prompt {
    fn drop(&mut self) {
        if self.kind.is_secret() {
            self.line.wipe();
        }
    }
}

/// One step through `history`, oldest first, from where `state` is (the
/// present input `current` when not browsing): the input to show, or
/// `None` to keep it. Only lines starting with what was typed before
/// browsing count; past the newest the typed input returns.
pub(crate) fn browse(
    history: &VecDeque<String>,
    state: &mut Option<Browse>,
    current: &str,
    back: bool,
) -> Option<String> {
    let browse = state.take().unwrap_or_else(|| Browse {
        at: history.len(),
        typed: current.to_owned(),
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
            *state = Some(Browse { at, ..browse });
            Some(line.clone())
        }
        None if back => {
            *state = Some(browse);
            None
        }
        None => Some(browse.typed),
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
    fn a_paste_becomes_one_line_at_the_cursor() {
        let mut p = prompt("[]");
        p.left();
        p.insert_pasted("a\r\nb\rc\td\u{7}\ne\n");
        assert_eq!(p.input(), "[a b c d e]");
        assert_eq!(p.cursor(), 10);
        let mut p = prompt("");
        p.insert_pasted("x\r\n");
        assert_eq!(p.input(), "x");
        p.insert_pasted("\r");
        assert_eq!(p.input(), "x");
        p.insert_pasted("\n\n");
        assert_eq!(p.input(), "x ");
    }

    #[test]
    fn a_paste_restarts_browsing_and_completion() {
        let history = VecDeque::from(["write".to_owned(), "quit".to_owned()]);
        let mut p = prompt("");
        p.browse(&history, true);
        assert_eq!(p.input(), "quit");
        p.insert_pasted("!");
        p.browse(&history, true);
        assert_eq!(p.input(), "quit!");
        let mut p = prompt("");
        p.complete(["ab", "ac"].into_iter(), false);
        p.complete(["ab", "ac"].into_iter(), false);
        assert_eq!(p.input(), "ab");
        p.insert_pasted("c");
        p.complete(["abc", "abcd"].into_iter(), false);
        assert_eq!(p.input(), "abc");
        p.complete(["abc", "abcd"].into_iter(), false);
        assert_eq!(p.input(), "abcd");
    }

    #[test]
    fn only_questions_take_no_text() {
        assert!(PromptKind::Secret.takes_text());
        assert!(PromptKind::Search(SearchKind::Forward).takes_text());
        assert!(!PromptKind::Quit { save: true }.takes_text());
        assert!(!PromptKind::GitAbort.takes_text());
    }

    #[test]
    fn wipe_empties_the_line() {
        let mut line = LineInput::default();
        line.insert("hunter2");
        line.wipe();
        assert_eq!(line.text(), "");
        assert_eq!(line.cursor(), 0);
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

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Instant;

use querion_core::{Rope, Selection, Transaction};

use crate::document::Document;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::mode::Mode;
use crate::mouse::Wanted;
use crate::request::Request;
use crate::rows::{Top, ViewRows};
use crate::view::{View, ViewId};

/// A named action; it keeps no state between runs.
#[derive(Debug, Clone, Copy)]
pub struct Command {
    pub name: &'static str,
    pub doc: &'static str,
    pub run: Handler,
    pub scope: Scope,
}

/// The function a command runs.
#[derive(Debug, Clone, Copy)]
pub enum Handler {
    Plain(fn(&mut Context<'_>)),
    Fallible(fn(&mut Context<'_>) -> Result<(), EditorError>),
}

impl Handler {
    /// # Errors
    ///
    /// What a `Fallible` handler returns.
    pub fn call(self, ctx: &mut Context<'_>) -> Result<(), EditorError> {
        match self {
            Self::Plain(run) => {
                run(ctx);
                Ok(())
            }
            Self::Fallible(run) => run(ctx),
        }
    }
}

/// Where a command may run from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Anywhere, a panel included: pickers, the palette, docks, view
    /// moves, the `:` line, saving.
    Global,
    /// Only from a view: editing, motions and what acts on the text.
    Text,
}

#[derive(Debug, Clone, Default)]
pub struct Registry {
    commands: BTreeMap<&'static str, Command>,
}

impl Registry {
    /// # Errors
    ///
    /// `DuplicateCommand` if the name is taken; the registry is unchanged.
    pub fn register(&mut self, command: Command) -> Result<(), EditorError> {
        if self.commands.contains_key(command.name) {
            return Err(EditorError::DuplicateCommand(command.name));
        }
        self.commands.insert(command.name, command);
        Ok(())
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Command> {
        self.commands.get(name)
    }

    /// In name order.
    pub fn iter(&self) -> impl Iterator<Item = &Command> {
        self.commands.values()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

/// What one run of a command was invoked with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invocation {
    pub count: Option<NonZeroUsize>,
    pub register: Option<char>,
    /// The character a command such as `find_next_char` acts on, once
    /// the key after it gave one.
    pub char: Option<char>,
    /// The character after `char` for a command that takes two, such as
    /// `surround_replace`.
    pub second_char: Option<char>,
    /// When the input event that triggered the run arrived.
    pub now: Instant,
}

impl Invocation {
    #[must_use]
    pub const fn new(now: Instant) -> Self {
        Self {
            count: None,
            register: None,
            char: None,
            second_char: None,
            now,
        }
    }
}

/// The editor and the arguments of one command run. Effects go through
/// its methods, which act on the focused view.
#[derive(Debug)]
pub struct Context<'a> {
    editor: &'a mut Editor,
    /// The registered command being run; `None` for a typed command.
    command: Option<&'static str>,
    count: Option<NonZeroUsize>,
    register: Option<char>,
    char: Option<char>,
    second_char: Option<char>,
    now: Instant,
}

impl<'a> Context<'a> {
    pub(crate) const fn new(
        editor: &'a mut Editor,
        command: Option<&'static str>,
        invocation: Invocation,
    ) -> Self {
        Self {
            editor,
            command,
            count: invocation.count,
            register: invocation.register,
            char: invocation.char,
            second_char: invocation.second_char,
            now: invocation.now,
        }
    }

    #[must_use]
    pub const fn editor(&self) -> &Editor {
        self.editor
    }

    /// 1 when none was given.
    #[must_use]
    pub fn count(&self) -> usize {
        self.count.map_or(1, NonZeroUsize::get)
    }

    #[must_use]
    pub const fn count_given(&self) -> Option<NonZeroUsize> {
        self.count
    }

    #[must_use]
    pub const fn register(&self) -> Option<char> {
        self.register
    }

    #[must_use]
    pub const fn char_arg(&self) -> Option<char> {
        self.char
    }

    /// Makes the command wait for the next key: the character it types
    /// runs the command again with the same count and register and that
    /// character as `char_arg`. Does nothing for a typed command.
    pub fn wait_for_char(&mut self) {
        if let Some(name) = self.command {
            self.editor.wait_for_char(name, self.count, self.register);
        }
    }

    #[must_use]
    pub const fn second_char_arg(&self) -> Option<char> {
        self.second_char
    }

    /// Makes the command, run with a `char_arg`, wait for one more key:
    /// the character it types runs the command again with the same
    /// count, register and `char_arg`, and that character as
    /// `second_char_arg`. Does nothing for a typed command or without a
    /// `char_arg`.
    pub fn wait_for_second_char(&mut self) {
        if let (Some(name), Some(first)) = (self.command, self.char) {
            self.editor
                .wait_for_second_char(name, self.count, self.register, first);
        }
    }

    #[must_use]
    pub const fn now(&self) -> Instant {
        self.now
    }

    #[must_use]
    pub fn mode(&self) -> Mode {
        self.editor.mode()
    }

    #[must_use]
    pub fn view_id(&self) -> ViewId {
        self.editor.focused()
    }

    #[must_use]
    pub fn view(&self) -> &View {
        self.editor.focused_view()
    }

    #[must_use]
    pub fn document(&self) -> &Document {
        self.editor.focused_document()
    }

    /// The rows the focused view shows, when its lines wrap.
    pub(crate) fn wrapped_layout(&self) -> Option<ViewRows<'_>> {
        self.editor
            .layout_of(self.editor.focused_view())
            .filter(ViewRows::wraps)
    }

    #[must_use]
    pub fn text(&self) -> &Rope {
        self.document().text()
    }

    #[must_use]
    pub fn selection(&self) -> &Selection {
        self.view().selection()
    }

    /// # Errors
    ///
    /// As `Editor::apply`.
    pub fn apply(&mut self, tx: &Transaction) -> Result<(), EditorError> {
        let view = self.editor.focused();
        self.editor.apply(view, tx, self.now)
    }

    /// # Errors
    ///
    /// As `Editor::apply_joined`.
    pub(crate) fn apply_joined(&mut self, tx: &Transaction) -> Result<(), EditorError> {
        let view = self.editor.focused();
        self.editor.apply_joined(view, tx, self.now)
    }

    /// # Errors
    ///
    /// As `Editor::set_selection`.
    pub fn set_selection(&mut self, selection: Selection) -> Result<(), EditorError> {
        let view = self.editor.focused();
        self.editor.set_selection(view, selection)
    }

    /// # Errors
    ///
    /// As `Editor::undo`.
    pub fn undo(&mut self) -> Result<bool, EditorError> {
        let view = self.editor.focused();
        self.editor.undo(view)
    }

    /// # Errors
    ///
    /// As `Editor::redo`.
    pub fn redo(&mut self) -> Result<bool, EditorError> {
        let view = self.editor.focused();
        self.editor.redo(view)
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.editor.set_mode(mode);
    }

    pub fn request(&mut self, request: Request) {
        self.editor.request(request);
    }

    /// Adds the focused view's document and selection to its jump list.
    pub fn push_jump(&mut self) {
        let view = self.editor.focused();
        self.editor.push_jump(view);
    }

    /// Remembers the wanted grapheme column of each range of `selection`,
    /// the one a vertical motion just left; `None` forgets it.
    pub(crate) fn set_sticky(&mut self, sticky: Option<(Selection, Vec<usize>)>) {
        let view = self.editor.focused();
        self.editor.set_sticky(view, sticky);
    }

    /// As `set_sticky` with the wanted x of each range on its row, for
    /// vertical motions over wrapped rows.
    pub(crate) fn set_sticky_x(&mut self, sticky: Option<(Selection, Vec<f32>)>) {
        let view = self.editor.focused();
        self.editor.set_sticky_x(view, sticky);
    }

    /// As `set_sticky` and `set_sticky_x` for what `Wanted` holds.
    pub(crate) fn set_wanted(&mut self, sticky: Option<(Selection, Wanted)>) {
        match sticky {
            Some((selection, Wanted::Columns(columns))) => {
                self.set_sticky(Some((selection, columns)));
            }
            Some((selection, Wanted::Xs(xs))) => self.set_sticky_x(Some((selection, xs))),
            None => self.set_sticky(None),
        }
    }

    /// Makes `top` the focused view's first row.
    pub(crate) fn set_top(&mut self, top: Top) {
        let view = self.editor.focused();
        if let Some(v) = self.editor.store.view_mut(view) {
            v.top = top;
        }
    }

    /// Makes this run the motion `repeat_last_motion` runs again, with
    /// the same count and characters. Does nothing for a typed command.
    pub(crate) fn repeatable(&mut self) {
        if let Some(name) = self.command {
            let invocation = Invocation {
                count: self.count,
                register: self.register,
                char: self.char,
                second_char: self.second_char,
                now: self.now,
            };
            self.editor.last_motion = Some((name, invocation));
        }
    }

    /// Remembers the selections expands replaced to reach `selection`;
    /// `None` forgets them.
    pub(crate) fn set_expansions(&mut self, expansions: Option<(Selection, Vec<Selection>)>) {
        let view = self.editor.focused();
        self.editor.set_expansions(view, expansions);
    }

    pub(crate) const fn tab_width(&self) -> usize {
        self.editor.settings.tab_width()
    }

    pub(crate) const fn editor_mut(&mut self) -> &mut Editor {
        self.editor
    }

    /// Queues a save of the focused document, to `to` if given.
    ///
    /// # Errors
    ///
    /// As `Editor::save_request`.
    pub(crate) fn save(&mut self, to: Option<PathBuf>, force: bool) -> Result<(), EditorError> {
        let document = self.view().document();
        self.editor.save_document(document, to, force, self.now)
    }

    /// # Errors
    ///
    /// `ReadOnly` when the focused document is read-only.
    pub(crate) fn check_writable(&mut self) -> Result<(), EditorError> {
        let document = self.view().document();
        self.editor.writable(document).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noop(_: &mut Context<'_>) {}

    const fn command(name: &'static str) -> Command {
        Command {
            name,
            doc: "Does nothing.",
            run: Handler::Plain(noop),
            scope: Scope::Text,
        }
    }

    #[test]
    fn duplicate_name_is_an_error() {
        let mut registry = Registry::default();
        assert_eq!(registry.register(command("a")), Ok(()));
        assert_eq!(
            registry.register(command("a")),
            Err(EditorError::DuplicateCommand("a"))
        );
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn iterates_in_name_order() {
        let mut registry = Registry::default();
        assert!(registry.is_empty());
        for name in ["move_up", "delete", "insert_mode"] {
            assert_eq!(registry.register(command(name)), Ok(()));
        }
        let names: Vec<_> = registry.iter().map(|c| c.name).collect();
        assert_eq!(names, ["delete", "insert_mode", "move_up"]);
        assert_eq!(registry.get("delete").map(|c| c.doc), Some("Does nothing."));
        assert!(registry.get("missing").is_none());
        assert!(!registry.is_empty());
    }

    #[test]
    fn plain_handler_runs_and_succeeds() {
        fn insert(ctx: &mut Context<'_>) {
            ctx.set_mode(Mode::Insert);
        }
        let mut editor = Editor::new();
        let mut ctx = Context::new(&mut editor, None, Invocation::new(Instant::now()));
        assert_eq!(Handler::Plain(insert).call(&mut ctx), Ok(()));
        assert_eq!(ctx.mode(), Mode::Insert);
    }

    #[test]
    fn fallible_handler_returns_its_result() {
        fn fail(ctx: &mut Context<'_>) -> Result<(), EditorError> {
            ctx.set_mode(Mode::Insert);
            Err(EditorError::LastView)
        }
        let mut editor = Editor::new();
        let mut ctx = Context::new(&mut editor, None, Invocation::new(Instant::now()));
        assert_eq!(
            Handler::Fallible(fail).call(&mut ctx),
            Err(EditorError::LastView)
        );
        assert_eq!(ctx.mode(), Mode::Insert);
    }
}

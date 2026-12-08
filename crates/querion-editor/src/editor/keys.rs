use std::num::NonZeroUsize;
use std::time::Instant;

use querion_config::{EXPERIMENTAL_PREFIX, Key, KeyCode, Modifiers};
use querion_core::Selection;

use crate::command::{Context, Invocation, Scope};
use crate::error::EditorError;
use crate::input::{Action, KeyPress, Pending};
use crate::keymap::{KeyLayer, Keymap};
use crate::mode::Mode;
use crate::prompt::PromptKind;
use crate::view::ViewId;

use super::{Editor, Held, yes_key};

impl Editor {
    #[must_use]
    pub const fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// Drops the pending keys of every window.
    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = keymap;
        for window in self.all_windows_mut() {
            window.pending.clear();
        }
    }

    /// Drops the keys typed towards a binding.
    pub(crate) fn clear_pending(&mut self) {
        self.window.pending.clear();
    }

    /// The count and keys typed so far towards a binding.
    #[must_use]
    pub const fn pending(&self) -> &Pending {
        &self.window.pending
    }

    pub(crate) fn wait_for_char(
        &mut self,
        name: &'static str,
        count: Option<NonZeroUsize>,
        register: Option<char>,
    ) {
        self.window.pending.wait_for_char(name, count, register);
    }

    pub(crate) fn wait_for_second_char(
        &mut self,
        name: &'static str,
        count: Option<NonZeroUsize>,
        register: Option<char>,
        first: char,
    ) {
        self.window
            .pending
            .wait_for_second_char(name, count, register, first);
    }

    pub(crate) fn set_sticky(&mut self, view: ViewId, sticky: Option<(Selection, Vec<usize>)>) {
        if let Some(v) = self.store.view_mut(view) {
            v.sticky = sticky;
            v.sticky_x = None;
        }
    }

    pub(crate) fn set_sticky_x(&mut self, view: ViewId, sticky: Option<(Selection, Vec<f32>)>) {
        if let Some(v) = self.store.view_mut(view) {
            v.sticky_x = sticky;
            v.sticky = None;
        }
    }

    pub(crate) fn set_expansions(
        &mut self,
        view: ViewId,
        expansions: Option<(Selection, Vec<Selection>)>,
    ) {
        if let Some(v) = self.store.view_mut(view) {
            v.expansions = expansions;
        }
    }

    /// One key press. While a prompt is open it edits the prompt's line
    /// and the keymap is not used: printable text goes in; `backspace`,
    /// `del`, `left`, `right`, `home` / `C-a`, `end` / `C-e`, `C-u` (clear
    /// to start) and `C-w` (word back) edit; `up` / `down` go through the
    /// history, `tab` / `S-tab` complete the command name, `C-v` / `C-V`
    /// paste the clipboard and `C-r` then a name a register, `ret` runs
    /// the line, `esc` / `C-c` and `backspace` on an empty line cancel. The
    /// quit question takes `y`, `n` and `esc` / `C-c`.
    ///
    /// Otherwise, in normal mode with no keys pending, digits make up
    /// the count. Other keys join the pending keys and are looked up in
    /// the keymap: a command runs with the count, a prefix waits for the
    /// next key. An unbound key types its text in insert mode when it is
    /// the first key and has no `C-` or `A-`; otherwise its fallback is
    /// tried, and if that is unbound too the key and the pending input
    /// are dropped.
    ///
    /// # Errors
    ///
    /// As `run` and `insert_text`.
    pub fn key(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        if let Some(waiting) = &mut self.window.waiting {
            if press.key == Key::new(KeyCode::Esc, Modifiers::NONE) {
                return self.cancel_paste();
            }
            return waiting.hold(Held::Key(press.clone(), now));
        }
        let result = self.dispatch_key(press, now);
        self.settle_panels();
        self.settle_dashboard();
        self.settle_popups();
        self.settle_console_errors();
        self.offer_primary();
        self.open_offer();
        result
    }

    /// A key while a prompt of `kind` is open.
    pub(super) fn open_prompt_key(
        &mut self,
        kind: &PromptKind,
        press: &KeyPress,
        now: Instant,
    ) -> Result<(), EditorError> {
        if kind.takes_text()
            && let Some(result) = self.prompt_paste_key(press)
        {
            return result;
        }
        match kind {
            PromptKind::Command
            | PromptKind::Search(_)
            | PromptKind::DatabaseFile
            | PromptKind::Statement(_)
            | PromptKind::ContainerUser
            | PromptKind::ExportPath
            | PromptKind::EnvFile
            | PromptKind::CellValue
            | PromptKind::FormField(_) => self.line_key(press, now),
            PromptKind::Quit { save } => self.quit_key(press, *save),
            PromptKind::Recover => {
                self.recover_key(press);
                Ok(())
            }
            PromptKind::Answer | PromptKind::Secret => {
                self.question_key(press);
                Ok(())
            }
            PromptKind::KeepPassword => {
                self.keep_password_key(press);
                Ok(())
            }
            PromptKind::FormSecret(_)
            | PromptKind::KeepFormPassword
            | PromptKind::DiscardForm
            | PromptKind::RemoveConnection(_)
            | PromptKind::ForgetPassword(_) => {
                self.connection_prompt_key(kind, press);
                Ok(())
            }
            PromptKind::DatabaseQuestion => {
                self.window.prompt = None;
                self.answer_database_question(yes_key(press));
                Ok(())
            }
            PromptKind::ExportReplace => {
                self.window.prompt = None;
                self.answer_export_replace(yes_key(press));
                Ok(())
            }
            PromptKind::DatabaseRollback(then) => {
                let then = *then;
                self.window.prompt = None;
                if yes_key(press) {
                    self.roll_back_then(then)
                } else {
                    Ok(())
                }
            }
            PromptKind::DatabaseSubmit(document) => {
                let document = *document;
                self.window.prompt = None;
                if yes_key(press) {
                    self.submit(document);
                }
                Ok(())
            }
            PromptKind::DropChanges(then) => {
                let then = *then;
                self.window.prompt = None;
                if yes_key(press) {
                    self.drop_changes_then(then)
                } else {
                    Ok(())
                }
            }
        }
    }

    pub(crate) fn dispatch_key(
        &mut self,
        press: &KeyPress,
        now: Instant,
    ) -> Result<(), EditorError> {
        self.window.message = None;
        if self.window.picker.is_some() {
            self.close_popups();
            let result = self.picker_key(press, now);
            self.refresh_live_query();
            return result;
        }
        if let Some(kind) = self
            .window
            .prompt
            .as_ref()
            .map(|prompt| prompt.kind().clone())
        {
            return self.open_prompt_key(&kind, press, now);
        }
        if self.window.panel_focus.is_some() {
            self.close_popups();
            return self.panel_key(press, now);
        }
        if self.window.pending.is_empty()
            && let Some(result) = self.popup_key(press, now)
        {
            return result;
        }
        if let Some(result) = self.dashboard_key(press.key, now) {
            return result;
        }
        if self.window.pending.is_empty()
            && let Some(result) = self.grid_key(press)
        {
            return result;
        }
        let before = (
            self.focused_view().document(),
            self.focused_document().version(),
        );
        let layer = if self.window.mode == Mode::Insert {
            None
        } else if self.database.grids.contains_key(&before.0) {
            Some(KeyLayer::Grid)
        } else {
            None
        };
        match self
            .window
            .pending
            .feed(&self.keymap, self.window.mode, layer, press)
        {
            Action::Run {
                name,
                count,
                register,
                char,
                second_char,
            } => {
                let result = self.run(
                    name,
                    Invocation {
                        count,
                        register,
                        char,
                        second_char,
                        now,
                    },
                );
                self.window.pending.forget_ran();
                if layer == Some(KeyLayer::Grid) && result.is_ok() {
                    self.grid_moved(name);
                }
                let after = (
                    self.focused_view().document(),
                    self.focused_document().version(),
                );
                if self.window.mode == Mode::Insert && after.0 == before.0 && after != before {
                    self.popups_edited();
                }
                result
            }
            Action::Type(text) => self.type_text(text, now).map(|_| ()),
            Action::Wait | Action::Drop => Ok(()),
            Action::UnknownRegister(name) => Err(EditorError::UnknownRegister(name)),
        }
    }

    /// Runs a registered command. Unless the mode after it is insert, the
    /// focused document's history is sealed afterwards, also when the
    /// command fails.
    ///
    /// # Errors
    ///
    /// `UnknownCommand`, or the command's own error.
    pub fn run(&mut self, name: &str, invocation: Invocation) -> Result<(), EditorError> {
        let command = *self
            .registry
            .get(name)
            .ok_or_else(|| EditorError::UnknownCommand(name.to_owned()))?;
        if !self.command_on(command.name) {
            let rest = &command.name[EXPERIMENTAL_PREFIX.len()..];
            let experiment = self.experiments.of_command(command.name).unwrap_or(rest);
            return Err(EditorError::ExperimentOff(experiment.to_owned()));
        }
        if command.scope == Scope::Text {
            self.leave_panel();
        }
        let result = command
            .run
            .call(&mut Context::new(self, Some(command.name), invocation));
        self.after_command(result)
    }

    pub(super) fn after_command(
        &mut self,
        result: Result<(), EditorError>,
    ) -> Result<(), EditorError> {
        if self.window.mode != Mode::Insert {
            self.seal_focused();
        }
        self.scroll_to_cursor(self.window.focused);
        result
    }
}

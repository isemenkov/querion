use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;

use querion_config::{Key, KeyCode, Modifiers};
use querion_core::Selection;

use crate::command::{Context, Invocation};
use crate::document::DocumentId;
use crate::error::EditorError;
use crate::input::{KeyPress, has_command_modifier, printable};
use crate::prompt::{Prompt, PromptKind};
use crate::request::{Place, Request};
use crate::typed;
use crate::window::WindowState;

use super::{Editor, PendingJump, complete_prompt};

impl Editor {
    /// The status message, shown until the next key.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.window.message.as_deref()
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.window.message = Some(message.into());
    }

    pub(crate) fn clear_message(&mut self) {
        self.window.message = None;
    }

    /// The line being read in the minibuffer, if any.
    #[must_use]
    pub const fn prompt(&self) -> Option<&Prompt> {
        self.window.prompt.as_ref()
    }

    /// Replaces any open prompt or picker; clears the message and the
    /// pending keys.
    pub(crate) fn open_prompt(&mut self, prompt: Prompt) {
        self.displace_question();
        self.end_preview();
        self.window.picker = None;
        self.window.prompt = Some(prompt);
        self.window.message = None;
        self.window.pending.clear();
    }

    /// A pattern prompt closed this way puts the selection back.
    pub fn close_prompt(&mut self) {
        self.window.prompt = None;
        self.end_preview();
        self.open_offer();
    }

    /// Asks whether to restore the documents named, now or as soon as the
    /// open prompt closes; without names says there is nothing to recover.
    pub fn offer_recovery(&mut self, names: &[String]) {
        let Some(first) = names.first() else {
            self.window.offer = None;
            self.set_message("nothing to recover");
            return;
        };
        let question = match names.len() {
            1 => format!("1 unsaved document from a crash: {first}. Restore? y/n, esc later"),
            n => format!(
                "{n} unsaved documents from a crash: {first} and {} more. Restore? y/n, esc later",
                n - 1
            ),
        };
        self.window.offer = Some(question);
        self.open_offer();
    }

    pub(crate) fn open_offer(&mut self) {
        if self.open_question() {
            return;
        }
        if self.window.prompt.is_none()
            && self.window.picker.is_none()
            && let Some(question) = self.window.offer.take()
        {
            self.open_prompt(Prompt::new(PromptKind::Recover, question));
        }
    }

    /// Accepted `:` lines of this session, oldest first.
    pub fn history(&self) -> impl Iterator<Item = &str> {
        self.histories.commands()
    }

    /// Runs a `:` line: `name[!] [argument]`, the name a typed command or
    /// alias, or a registered command given no `!` and no argument. A
    /// blank line does nothing.
    ///
    /// # Errors
    ///
    /// `UnknownCommand`, `NoArgument`, `MissingArgument`, or the command's
    /// own error.
    pub fn run_typed(&mut self, line: &str, now: Instant) -> Result<(), EditorError> {
        let Some(line) = typed::parse(line) else {
            return Ok(());
        };
        if let Some(command) = typed::find(line.name) {
            if !self.command_on(command.name) {
                let experiment = self.experiments.of_command(command.name).unwrap_or("");
                return Err(EditorError::ExperimentOff(experiment.to_owned()));
            }
            typed::check(command, line)?;
            let result = command
                .run
                .call(&mut Context::new(self, None, Invocation::new(now)), line);
            return self.after_command(result);
        }
        if self.registry.get(line.name).is_none() || line.bang {
            let bang = if line.bang { "!" } else { "" };
            return Err(EditorError::UnknownCommand(format!("{}{bang}", line.name)));
        }
        if line.argument.is_some() {
            return Err(EditorError::NoArgument(line.name.to_owned()));
        }
        self.run(line.name, Invocation::new(now))
    }

    /// Shows the document already open at `path` at `place`, or queues
    /// its opening.
    ///
    /// # Errors
    ///
    /// `NoRoom` for a split. Nothing changes then.
    pub(crate) fn open_path(&mut self, path: PathBuf, place: Place) -> Result<(), EditorError> {
        if let Some(id) = self.document_at(&path) {
            if place == Place::Focused {
                self.show(id, true);
                return Ok(());
            }
            return self.show_at(id, place, true);
        }
        if place == Place::Focused && self.restoring.contains(&path) {
            self.push_jump(self.window.focused);
            self.window.pending_jump = Some(PendingJump {
                view: self.window.focused,
                path,
                selection: Selection::point(0),
                line: None,
            });
            return Ok(());
        }
        if let Place::Split { from, axis } = place {
            self.room(from, axis)?;
        }
        self.window.pending_jump = None;
        self.request(Request::Open { path, place });
        Ok(())
    }

    /// Quits at once with nothing modified and no transaction open;
    /// otherwise asks first.
    pub(crate) fn ask_quit(&mut self) {
        if self.ask_to_drop_changes(crate::database::edit::DropThen::Quit) {
            return;
        }
        let open = self.sessions_in_transaction();
        if self.ask_to_roll_back(&open, crate::database::console::RollbackThen::Quit) {
            return;
        }
        let modified = self.modified_documents();
        let Some(&first) = modified.first() else {
            self.request(Request::Quit { force: false });
            return;
        };
        let unsavable = modified.iter().find_map(|&id| {
            let doc = &self.store[id];
            match (doc.read_only(), doc.path()) {
                (Some(why), _) => Some((doc.name(), why.reason())),
                (None, None) => Some((doc.name(), "no file")),
                (None, Some(_)) => None,
            }
        });
        let (save, question) = if let Some((name, why)) = unsavable {
            (
                false,
                format!("{name} cannot be saved ({why}). Quit without saving? n/esc"),
            )
        } else {
            let name = self.store[first].name();
            let names = match modified.len() {
                1 => name,
                n => format!("{name} and {} more", n - 1),
            };
            (true, format!("{names} unsaved. Save all and quit? y/n"))
        };
        self.open_prompt(Prompt::new(PromptKind::Quit { save }, question));
    }

    /// A save of the document's current text, its history sealed first: to
    /// `to` as a new path, or to its own file.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`; `ReadOnly`; `NoPath` without `to` for a document
    /// without a file.
    pub(crate) fn save_request(
        &mut self,
        document: DocumentId,
        to: Option<PathBuf>,
        force: bool,
    ) -> Result<Request, EditorError> {
        let doc = self.writable(document)?;
        let (path, rename) = match to {
            Some(path) => (path, true),
            None => (doc.path().ok_or(EditorError::NoPath)?.to_path_buf(), false),
        };
        doc.history.seal();
        Ok(Request::Save {
            document,
            version: doc.version,
            revision: doc.history.current(),
            path,
            text: doc.rope.clone(),
            force,
            rename,
        })
    }

    /// A key in the `:` line or a pattern prompt; a pattern prompt shows
    /// what its new input selects.
    pub(super) fn line_key(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        let typed = self
            .window
            .prompt
            .as_ref()
            .map(|prompt| prompt.input().to_owned());
        let result = self.line_edit(press, now);
        self.after_line_edit(typed.as_deref());
        result
    }

    pub(super) fn after_line_edit(&mut self, typed: Option<&str>) {
        let Some(prompt) = &self.window.prompt else {
            return;
        };
        if let PromptKind::Search(kind) = *prompt.kind()
            && typed != Some(prompt.input())
        {
            self.preview_search(kind);
        }
    }

    pub(super) fn line_edit(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        if let Some(result) = self.prompt_key(press.key, now) {
            return result;
        }
        if !has_command_modifier(press.key)
            && let Some(text) = printable(press.text.as_deref())
        {
            if let Some(prompt) = &mut self.window.prompt {
                prompt.insert(text);
            }
            return Ok(());
        }
        match press.fallback {
            Some(fallback) => self.prompt_key(fallback, now).unwrap_or(Ok(())),
            None => Ok(()),
        }
    }

    /// `None` when `key` is not a prompt key.
    pub(super) fn prompt_key(&mut self, key: Key, now: Instant) -> Option<Result<(), EditorError>> {
        let own_history = self.database_prompt_history();
        let Self {
            window:
                WindowState {
                    prompt: Some(prompt),
                    ..
                },
            histories,
            registry,
            experiments,
            settings,
            ..
        } = self
        else {
            return None;
        };
        let kind = prompt.kind().clone();
        let search = matches!(kind, PromptKind::Search(_));
        let ssh = kind == PromptKind::FormField(crate::database::ConnectionField::Ssh);
        let database_file = matches!(kind, PromptKind::DatabaseFile | PromptKind::EnvFile);
        let statement = matches!(kind, PromptKind::Statement(_));
        let history: &VecDeque<String> = match &own_history {
            Some(own) => own,
            None => histories.lines(search),
        };
        let unlisted = matches!(kind, PromptKind::ContainerUser | PromptKind::FormField(_));
        let ctrl = key.mods == Modifiers::CTRL;
        let plain = key.mods.is_empty();
        match key.code {
            KeyCode::Enter if plain => {
                let line = prompt.input().to_owned();
                self.window.prompt = None;
                return Some(self.accept_line(&kind, &line, now));
            }
            KeyCode::Esc if plain => self.window.prompt = None,
            KeyCode::Char('c') if ctrl => self.window.prompt = None,
            KeyCode::Backspace if plain && prompt.input().is_empty() => self.window.prompt = None,
            KeyCode::Backspace if plain => prompt.backspace(),
            KeyCode::Delete if plain => prompt.delete(),
            KeyCode::Left if plain => prompt.left(),
            KeyCode::Right if plain => prompt.right(),
            KeyCode::Home if plain => prompt.home(),
            KeyCode::Char('a') if ctrl => prompt.home(),
            KeyCode::End if plain => prompt.end(),
            KeyCode::Char('e') if ctrl => prompt.end(),
            KeyCode::Char('u') if ctrl => prompt.clear_to_start(),
            KeyCode::Char('w') if ctrl => prompt.delete_word_back(),
            KeyCode::Tab if ssh && (plain || key.mods == Modifiers::SHIFT) => {
                self.complete_ssh_host(!plain);
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Tab if unlisted => {}
            KeyCode::Up | KeyCode::Down if kind == PromptKind::EnvFile => {}
            KeyCode::Up if plain => prompt.browse(history, true),
            KeyCode::Down if plain => prompt.browse(history, false),
            KeyCode::Tab if database_file && (plain || key.mods == Modifiers::SHIFT) => {
                self.complete_database_file(!plain);
            }
            KeyCode::Tab if search || ssh || database_file || statement => {}
            KeyCode::Tab if plain || key.mods == Modifiers::SHIFT => {
                complete_prompt(
                    prompt,
                    registry,
                    experiments,
                    settings.theme_names(),
                    !plain,
                );
            }
            _ => return None,
        }
        if self.window.prompt.is_none() {
            self.end_preview();
            if let PromptKind::FormField(_) | PromptKind::EnvFile = kind {
                self.show_form();
            }
        }
        Some(Ok(()))
    }

    /// `ret` on `line` in a prompt of `kind`, closed already.
    pub(super) fn accept_line(
        &mut self,
        kind: &PromptKind,
        line: &str,
        now: Instant,
    ) -> Result<(), EditorError> {
        match kind {
            PromptKind::DatabaseFile => self.accept_database_file(line),
            PromptKind::Statement(session) => self.accept_statement(*session, line),
            PromptKind::FormField(field) => self.accept_field(*field, line),
            PromptKind::ContainerUser => self.accept_container_user(line),
            PromptKind::ExportPath => self.accept_export_path(line),
            PromptKind::CellValue => self.accept_cell_value(line),
            PromptKind::EnvFile => self.accept_env_file(line),
            PromptKind::FormSecret(_) => {}
            PromptKind::Search(kind) => {
                self.histories.remember_search(line);
                return self.accept_search(*kind, line, now);
            }
            PromptKind::Command
            | PromptKind::Quit { .. }
            | PromptKind::Recover
            | PromptKind::Answer
            | PromptKind::Secret
            | PromptKind::KeepPassword
            | PromptKind::ForgetPassword(_)
            | PromptKind::KeepFormPassword
            | PromptKind::DiscardForm
            | PromptKind::RemoveConnection(_)
            | PromptKind::DatabaseQuestion
            | PromptKind::DatabaseRollback(_)
            | PromptKind::ExportReplace
            | PromptKind::DatabaseSubmit(_)
            | PromptKind::DropChanges(_) => {
                self.histories.remember_command(line);
                return self.run_typed(line, now);
            }
        }
        Ok(())
    }

    pub(super) fn quit_key(&mut self, press: &KeyPress, save: bool) -> Result<(), EditorError> {
        let answer = |key: Key| match key.code {
            KeyCode::Char('y') if key.mods.is_empty() && save => Some(true),
            KeyCode::Char('n') if key.mods.is_empty() => Some(false),
            _ => None,
        };
        let cancel = |key: Key| {
            (key.code == KeyCode::Esc && key.mods.is_empty())
                || (key.code == KeyCode::Char('c') && key.mods == Modifiers::CTRL)
        };
        let keys = std::iter::once(press.key).chain(press.fallback);
        for key in keys {
            if cancel(key) {
                self.window.prompt = None;
                return Ok(());
            }
            if let Some(yes) = answer(key) {
                self.window.prompt = None;
                if yes {
                    let now = Instant::now();
                    for document in self.modified_documents() {
                        self.save_document(document, None, false, now)?;
                    }
                }
                self.quit_after_saves(!yes);
                return Ok(());
            }
        }
        Ok(())
    }

    pub(super) fn recover_key(&mut self, press: &KeyPress) {
        for key in std::iter::once(press.key).chain(press.fallback) {
            let plain = key.mods.is_empty();
            match key.code {
                KeyCode::Char('y') if plain => {
                    self.window.prompt = None;
                    self.request(Request::Recover { restore: true });
                }
                KeyCode::Char('n') if plain => {
                    self.window.prompt = None;
                    self.request(Request::Recover { restore: false });
                }
                KeyCode::Esc if plain => self.window.prompt = None,
                KeyCode::Char('c') if key.mods == Modifiers::CTRL => self.window.prompt = None,
                _ => continue,
            }
            return;
        }
    }
}

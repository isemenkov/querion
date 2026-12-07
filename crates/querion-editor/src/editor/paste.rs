use std::collections::VecDeque;
use std::time::Instant;

use querion_config::{KeyCode, Modifiers};
use querion_core::Rope;
use querion_core::grapheme::next_grapheme_boundary;

use crate::command::{Context, Invocation};
use crate::commands;
use crate::error::EditorError;
use crate::input::{KeyPress, Named, register_named};
use crate::prompt::{Prompt, PromptKind};
use crate::register::{CLIPBOARD, ClipText, PRIMARY, Registers, SelectionTarget};
use crate::request::{PasteError, Request};

use super::{Editor, Held, PasteInto, Waiting};

impl Editor {
    /// The paste keys of a text prompt: `C-v` / `C-V` paste the system
    /// clipboard, `C-r` then a name inserts that register; `None` for
    /// other keys. After `C-r` the next key is always taken: one naming
    /// no register drops the `C-r`, an error for a character.
    pub(super) fn prompt_paste_key(&mut self, press: &KeyPress) -> Option<Result<(), EditorError>> {
        let prompt = self.window.prompt.as_mut()?;
        if prompt.naming_register() {
            prompt.set_naming_register(false);
            return Some(match register_named(press) {
                Named::Register(name) => self.paste_into_prompt(name),
                Named::Unknown(c) => Err(EditorError::UnknownRegister(c)),
                Named::Nothing => Ok(()),
            });
        }
        for key in std::iter::once(press.key).chain(press.fallback) {
            if key.mods != Modifiers::CTRL {
                continue;
            }
            match key.code {
                KeyCode::Char('v' | 'V') => return Some(self.paste_into_prompt(CLIPBOARD)),
                KeyCode::Char('r') => {
                    prompt.set_naming_register(true);
                    return Some(Ok(()));
                }
                _ => {}
            }
        }
        None
    }

    /// Register `name`'s values, joined with spaces, into the open
    /// prompt. A system register Querion does not hold is asked for and
    /// waited for.
    pub(super) fn paste_into_prompt(&mut self, name: char) -> Result<(), EditorError> {
        let Some(id) = self.window.prompt.as_ref().map(Prompt::id) else {
            return Ok(());
        };
        if let Some(target) = SelectionTarget::of_register(name) {
            if self.registers.available() && !self.registers.owns(target) {
                self.start_paste(target, PasteInto::Prompt(id));
                return Ok(());
            }
            self.tell_unavailable();
        }
        let values = self
            .registers
            .get(name)
            .ok_or(EditorError::EmptyRegister(name))?;
        let mut joined = String::new();
        for (idx, value) in values.iter().enumerate() {
            if idx > 0 {
                joined.push(' ');
            }
            joined.extend(value.chunks());
        }
        self.insert_into_prompt(id, &joined);
        crate::line::wipe(joined);
        Ok(())
    }

    /// `text` as one line at the cursor of prompt `id`, if it is open; a
    /// pattern prompt previews the new pattern.
    pub(super) fn insert_into_prompt(&mut self, id: u64, text: &str) {
        let Some(prompt) = self
            .window
            .prompt
            .as_mut()
            .filter(|prompt| prompt.id() == id)
        else {
            return;
        };
        let typed =
            matches!(prompt.kind(), PromptKind::Search(_)).then(|| prompt.input().to_owned());
        prompt.insert_pasted(text);
        if typed.is_some() {
            self.after_line_edit(typed.as_deref());
        }
    }

    #[must_use]
    pub const fn registers(&self) -> &Registers {
        &self.registers
    }

    /// Whether Querion holds `target`; while it does, pastes from it use the
    /// kept value at once.
    pub const fn set_selection_owned(&mut self, target: SelectionTarget, owned: bool) {
        self.registers.set_owned(target, owned);
    }

    /// Whether the system clipboard can be reached; without it `+` and `*`
    /// are registers inside Querion.
    pub const fn set_clipboard_available(&mut self, available: bool) {
        self.registers.set_available(available);
    }

    /// The `seq` of the system paste input waits for.
    #[must_use]
    pub fn waiting_paste(&self) -> Option<u64> {
        self.window.waiting.as_ref().map(|waiting| waiting.seq)
    }

    /// Stores `values` in the register; for `+` and `*` also offers them
    /// to other apps.
    pub(crate) fn write_register(&mut self, name: char, values: Vec<Rope>) {
        if let Some(target) = SelectionTarget::of_register(name) {
            if self.registers.available() {
                let separator = self.focused_document().line_ending();
                self.request(Request::SetSelection {
                    target,
                    text: ClipText::new(values.clone(), separator),
                });
            } else {
                self.tell_unavailable();
            }
        }
        self.registers.set(name, values);
    }

    /// The message that the system clipboard cannot be reached, once.
    pub(crate) fn tell_unavailable(&mut self) {
        if self.registers.tell_unavailable() {
            self.set_message(PasteError::Unavailable.to_string());
        }
    }

    /// Asks for `target`'s text; input is held until it comes.
    pub(crate) fn start_paste(&mut self, target: SelectionTarget, into: PasteInto) {
        let seq = self.next_paste;
        self.next_paste += 1;
        self.window.pending.clear();
        self.window.waiting = Some(Waiting {
            seq,
            into,
            held: VecDeque::new(),
        });
        self.request(Request::Paste { target, seq });
    }

    /// The text of the system paste `seq`, pasted at the selection as the
    /// command that asked would have, or into the prompt that asked while
    /// it is open; then the held input runs in order. A result for
    /// another `seq` is dropped.
    ///
    /// # Errors
    ///
    /// The paste's error, else the first error of the held input.
    pub(crate) fn paste_result_here(
        &mut self,
        seq: u64,
        target: SelectionTarget,
        result: Result<String, PasteError>,
        now: Instant,
    ) -> Result<(), EditorError> {
        let Some(waiting) = self.window.waiting.take_if(|waiting| waiting.seq == seq) else {
            return Ok(());
        };
        let pasted = match result {
            Ok(text) => {
                if !text.is_empty() {
                    self.registers
                        .set(target.register(), vec![Rope::from_str(&text)]);
                }
                match waiting.into {
                    PasteInto::Selection { placement, count } => {
                        let invocation = Invocation {
                            count,
                            register: None,
                            char: None,
                            second_char: None,
                            now,
                        };
                        let result = commands::paste_text(
                            &mut Context::new(self, None, invocation),
                            &text,
                            placement,
                        );
                        self.after_command(result)
                    }
                    PasteInto::Prompt(id) => {
                        self.insert_into_prompt(id, &text);
                        Ok(())
                    }
                }
            }
            Err(err) => Err(EditorError::Paste(err)),
        };
        self.fit_focused();
        let replayed = self.replay(waiting.held);
        self.offer_primary();
        pasted.and(replayed)
    }

    /// Gives up the system paste `seq`: nothing is pasted, the held input
    /// runs.
    ///
    /// # Errors
    ///
    /// `Paste(TimedOut)` when it was still waited for; errors of the held
    /// input are dropped then.
    pub(crate) fn paste_timeout_here(&mut self, seq: u64) -> Result<(), EditorError> {
        let Some(waiting) = self.window.waiting.take_if(|waiting| waiting.seq == seq) else {
            return Ok(());
        };
        self.fit_focused();
        self.replay(waiting.held).ok();
        self.offer_primary();
        Err(EditorError::Paste(PasteError::TimedOut))
    }

    pub(super) fn cancel_paste(&mut self) -> Result<(), EditorError> {
        let Some(waiting) = self.window.waiting.take() else {
            return Ok(());
        };
        self.fit_focused();
        let replayed = self.replay(waiting.held);
        self.offer_primary();
        replayed
    }

    /// Runs held input; a paste it starts holds the rest again.
    pub(super) fn replay(&mut self, held: VecDeque<Held>) -> Result<(), EditorError> {
        let mut first = Ok(());
        for event in held {
            let result = match event {
                Held::Key(press, at) => self.key(&press, at),
                Held::Text(text, at) => self.insert_text(&text, at).map(drop),
            };
            if first.is_ok() {
                first = result;
            }
        }
        first
    }

    /// Offers the focused primary range as the primary selection when it
    /// is longer than one grapheme and not the one offered last.
    pub(crate) fn offer_primary(&mut self) {
        if !self.settings.primary_selection() || self.window.waiting.is_some() {
            return;
        }
        let view = self.focused_view();
        let document = view.document;
        let range = view.selection.primary();
        let doc = &self.store[document];
        let text = doc.rope.slice(..);
        if range.is_empty() || next_grapheme_boundary(text, range.from()) >= range.to() {
            return;
        }
        let offered = (document, doc.version, range);
        if self.offered == Some(offered) {
            return;
        }
        self.offered = Some(offered);
        let values = vec![Rope::from(text.slice(range.from()..range.to()))];
        if self.registers.available() {
            let separator = doc.line_ending;
            self.request(Request::SetSelection {
                target: SelectionTarget::Primary,
                text: ClipText::new(values.clone(), separator),
            });
        }
        self.registers.set(PRIMARY, values);
    }
}

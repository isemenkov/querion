use std::fmt;
use std::num::NonZeroUsize;

use querion_config::{Key, KeyCode, Modifiers};

use crate::keymap::{KeyLayer, Keymap, Lookup};
use crate::mode::Mode;
use crate::register::is_register;

/// Counts above this are cut to it, so a command looping `count` times
/// cannot stall the UI thread.
pub const MAX_COUNT: usize = 100_000;

/// In normal and select mode, names the register for the next command.
pub const REGISTER_PREFIX: Key = Key::new(KeyCode::Char('"'), Modifiers::NONE);
/// In insert mode, inserts the register named next.
pub const INSERT_REGISTER: Key = Key::new(KeyCode::Char('r'), Modifiers::CTRL);

pub(crate) const INSERT_REGISTER_COMMAND: &str = "insert_register";

/// One key press as the window reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    /// The key at the same place on a US layout, tried when `key` finds
    /// no binding and the press does not type text.
    pub fallback: Option<Key>,
    /// What the key types, if anything.
    pub text: Option<String>,
}

impl KeyPress {
    #[must_use]
    pub const fn new(key: Key) -> Self {
        Self {
            key,
            fallback: None,
            text: None,
        }
    }
}

/// A count, a register and keys that start a longer binding, waiting for
/// the next key; or a command waiting for the character the next key
/// types.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pending {
    count: Option<NonZeroUsize>,
    register: Option<char>,
    /// The register prefix key, waiting for the name.
    naming: Option<Key>,
    keys: Vec<Key>,
    /// The command waiting for a character; `keys` are the keys that ran
    /// it.
    waiting: Option<&'static str>,
    /// The character the waiting command already has, when it waits for
    /// a second one.
    first: Option<char>,
    /// The keys of the binding being run, for a wait it starts.
    ran: Vec<Key>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action<'a> {
    Run {
        name: &'static str,
        count: Option<NonZeroUsize>,
        register: Option<char>,
        char: Option<char>,
        second_char: Option<char>,
    },
    Type(&'a str),
    Wait,
    Drop,
    UnknownRegister(char),
}

impl Pending {
    #[must_use]
    pub const fn count(&self) -> Option<NonZeroUsize> {
        self.count
    }

    #[must_use]
    pub const fn register(&self) -> Option<char> {
        self.register
    }

    #[must_use]
    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    /// The command waiting for a character, if any.
    #[must_use]
    pub const fn waiting(&self) -> Option<&'static str> {
        self.waiting
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count.is_none()
            && self.register.is_none()
            && self.naming.is_none()
            && self.keys.is_empty()
            && self.waiting.is_none()
    }

    pub(crate) fn clear(&mut self) {
        self.count = None;
        self.register = None;
        self.naming = None;
        self.keys.clear();
        self.waiting = None;
        self.first = None;
        self.ran.clear();
    }

    /// Makes `name` wait for the next key's character, to run again with
    /// it and with `count` and `register`.
    pub(crate) fn wait_for_char(
        &mut self,
        name: &'static str,
        count: Option<NonZeroUsize>,
        register: Option<char>,
    ) {
        let keys = std::mem::take(&mut self.ran);
        self.clear();
        self.waiting = Some(name);
        self.count = count;
        self.register = register;
        self.keys = keys;
    }

    /// Makes `name`, run with the character `first`, wait for the next
    /// key's character, to run again with both and with `count` and
    /// `register`.
    pub(crate) fn wait_for_second_char(
        &mut self,
        name: &'static str,
        count: Option<NonZeroUsize>,
        register: Option<char>,
        first: char,
    ) {
        self.wait_for_char(name, count, register);
        self.first = Some(first);
    }

    /// Called after a command run from a key returned.
    pub(crate) fn forget_ran(&mut self) {
        self.ran.clear();
    }

    /// The waiting command, run with the character `press` types; a key
    /// without one cancels the wait. The keys that ran the command stay
    /// for a second wait it starts.
    fn supply(&mut self, name: &'static str, press: &KeyPress) -> Action<'static> {
        let (count, register, first) = (self.count, self.register, self.first);
        let keys = std::mem::take(&mut self.keys);
        self.clear();
        let Some(c) = char_argument(press) else {
            return Action::Drop;
        };
        self.ran = keys;
        let (char, second_char) = match first {
            Some(first) => (Some(first), Some(c)),
            None => (Some(c), None),
        };
        Action::Run {
            name,
            count,
            register,
            char,
            second_char,
        }
    }

    /// The register named by the key after a register prefix.
    fn name(&mut self, press: &KeyPress) -> Action<'static> {
        let prefix = self.naming.take();
        let name = match register_named(press) {
            Named::Register(name) => name,
            Named::Unknown(first) => {
                self.clear();
                return Action::UnknownRegister(first);
            }
            Named::Nothing => {
                self.clear();
                return Action::Drop;
            }
        };
        if prefix == Some(INSERT_REGISTER) {
            self.clear();
            return Action::Run {
                name: INSERT_REGISTER_COMMAND,
                count: None,
                register: Some(name),
                char: None,
                second_char: None,
            };
        }
        self.register = Some(name);
        Action::Wait
    }

    /// A key in `mode`; with `layer` its keys are looked up before the
    /// mode's.
    pub(crate) fn feed<'p>(
        &mut self,
        keymap: &Keymap,
        mode: Mode,
        layer: Option<KeyLayer>,
        press: &'p KeyPress,
    ) -> Action<'p> {
        if let Some(name) = self.waiting {
            return self.supply(name, press);
        }
        if self.naming.is_some() {
            return self.name(press);
        }
        let prefix = register_prefix(mode);
        if self.keys.is_empty() && press.key == prefix {
            self.naming = Some(prefix);
            return Action::Wait;
        }
        if mode != Mode::Insert
            && self.keys.is_empty()
            && let Some(digit) = count_digit(press.key)
        {
            match self.count {
                Some(count) => {
                    let extended = count
                        .get()
                        .saturating_mul(10)
                        .saturating_add(digit)
                        .min(MAX_COUNT);
                    self.count = NonZeroUsize::new(extended);
                    return Action::Wait;
                }
                None if digit != 0 => {
                    self.count = NonZeroUsize::new(digit);
                    return Action::Wait;
                }
                None => {}
            }
        }
        self.keys.push(press.key);
        if let Some(action) = self.look_up(keymap, mode, layer) {
            return action;
        }
        if mode == Mode::Insert
            && self.keys.len() == 1
            && !has_command_modifier(press.key)
            && let Some(text) = printable(press.text.as_deref())
        {
            self.clear();
            return Action::Type(text);
        }
        if let Some(fallback) = press.fallback {
            if let Some(last) = self.keys.last_mut() {
                *last = fallback;
            }
            if let Some(action) = self.look_up(keymap, mode, layer) {
                return action;
            }
        }
        self.clear();
        Action::Drop
    }

    /// A key while a panel has focus: no count or register prefix, the
    /// panel's keys looked up after `layer`'s, nothing typed.
    pub(crate) fn feed_panel(
        &mut self,
        keymap: &Keymap,
        press: &KeyPress,
        layer: Option<KeyLayer>,
    ) -> Action<'static> {
        if let Some(name) = self.waiting {
            return self.supply(name, press);
        }
        self.keys.push(press.key);
        if let Some(action) = self.take(keymap.lookup_panel_in(layer, &self.keys)) {
            return action;
        }
        if let Some(fallback) = press.fallback {
            if let Some(last) = self.keys.last_mut() {
                *last = fallback;
            }
            if let Some(action) = self.take(keymap.lookup_panel_in(layer, &self.keys)) {
                return action;
            }
        }
        self.clear();
        Action::Drop
    }

    fn look_up(
        &mut self,
        keymap: &Keymap,
        mode: Mode,
        layer: Option<KeyLayer>,
    ) -> Option<Action<'static>> {
        if let Some(layer) = layer
            && let Some(action) = self.take(keymap.lookup_layer(layer, &self.keys))
        {
            return Some(action);
        }
        self.take(keymap.lookup(mode, &self.keys))
    }

    fn take(&mut self, lookup: Lookup) -> Option<Action<'static>> {
        match lookup {
            Lookup::Command(name) => {
                let (count, register) = (self.count, self.register);
                let keys = std::mem::take(&mut self.keys);
                self.clear();
                self.ran = keys;
                Some(Action::Run {
                    name,
                    count,
                    register,
                    char: None,
                    second_char: None,
                })
            }
            Lookup::Prefix => Some(Action::Wait),
            Lookup::None => None,
        }
    }
}

/// The count, the register, then the keys, separated by spaces: `3 "a g`;
/// a register prefix waiting for the name shows alone: `"`, `C-r`. A
/// command waiting for a character shows the keys that ran it, or its
/// name when it was not run from a key, then the character it already
/// has when it waits for a second one: `m r (`.
impl fmt::Display for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        if let Some(count) = self.count {
            parts.push(count.to_string());
        }
        if let Some(name) = self.register {
            parts.push(format!("{REGISTER_PREFIX}{name}"));
        }
        if let Some(prefix) = self.naming {
            parts.push(prefix.to_string());
        }
        parts.extend(self.keys.iter().map(ToString::to_string));
        if let Some(name) = self.waiting
            && self.keys.is_empty()
        {
            parts.push(name.to_owned());
        }
        if let Some(first) = self.first {
            parts.push(shown_char(first));
        }
        f.write_str(&parts.join(" "))
    }
}

/// A character a command was given as the key that types it.
fn shown_char(c: char) -> String {
    match c {
        '\n' => Key::new(KeyCode::Enter, Modifiers::NONE).to_string(),
        '\t' => Key::new(KeyCode::Tab, Modifiers::NONE).to_string(),
        c => Key::new(KeyCode::Char(c), Modifiers::NONE).to_string(),
    }
}

/// What the key after a register prefix names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Named {
    Register(char),
    /// Not a register: the character the key gives.
    Unknown(char),
    /// The key gives no character.
    Nothing,
}

/// The register `press` names: its key's character or, when that is no
/// register, its fallback's; keys with `C-` or `A-` name none.
pub(crate) fn register_named(press: &KeyPress) -> Named {
    let mut named = [Some(press.key), press.fallback]
        .into_iter()
        .flatten()
        .filter(|key| !has_command_modifier(*key))
        .filter_map(|key| match key.code {
            KeyCode::Char(c) => Some(c),
            _ => None,
        })
        .peekable();
    let Some(&first) = named.peek() else {
        return Named::Nothing;
    };
    named
        .find(|&c| is_register(c))
        .map_or(Named::Unknown(first), Named::Register)
}

/// The key that names a register in `mode`.
pub(crate) const fn register_prefix(mode: Mode) -> Key {
    match mode {
        Mode::Normal | Mode::Select => REGISTER_PREFIX,
        Mode::Insert => INSERT_REGISTER,
    }
}

/// An unmodified ASCII digit.
pub(crate) fn count_digit(key: Key) -> Option<usize> {
    match key.code {
        KeyCode::Char(c) if key.mods.is_empty() => c.to_digit(10).map(|d| d as usize),
        _ => None,
    }
}

/// The character a key gives a command waiting for one: `\n` for `ret`,
/// `\t` for `tab`, else the first character of its text; none for a key
/// with `C-` or `A-` or without printable text.
pub(crate) fn char_argument(press: &KeyPress) -> Option<char> {
    if has_command_modifier(press.key) {
        return None;
    }
    match press.key.code {
        KeyCode::Enter if press.key.mods.is_empty() => Some('\n'),
        KeyCode::Tab if press.key.mods.is_empty() => Some('\t'),
        _ => printable(press.text.as_deref()).and_then(|text| text.chars().next()),
    }
}

pub(crate) fn has_command_modifier(key: Key) -> bool {
    key.mods.contains(Modifiers::CTRL) || key.mods.contains(Modifiers::ALT)
}

pub(crate) fn printable(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

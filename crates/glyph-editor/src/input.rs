use std::fmt;
use std::num::NonZeroUsize;

use glyph_config::{Key, KeyCode, Modifiers};

use crate::keymap::{Keymap, Lookup};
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
/// the next key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pending {
    count: Option<NonZeroUsize>,
    register: Option<char>,
    /// The register prefix key, waiting for the name.
    naming: Option<Key>,
    keys: Vec<Key>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action<'a> {
    Run {
        name: &'static str,
        count: Option<NonZeroUsize>,
        register: Option<char>,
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

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count.is_none()
            && self.register.is_none()
            && self.naming.is_none()
            && self.keys.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.count = None;
        self.register = None;
        self.naming = None;
        self.keys.clear();
    }

    /// The register named by the key after a register prefix.
    fn name(&mut self, press: &KeyPress) -> Action<'static> {
        let prefix = self.naming.take();
        let named = [Some(press.key), press.fallback]
            .into_iter()
            .flatten()
            .filter(|key| !has_command_modifier(*key))
            .filter_map(|key| match key.code {
                KeyCode::Char(c) => Some(c),
                _ => None,
            })
            .collect::<Vec<_>>();
        let Some(&first) = named.first() else {
            self.clear();
            return Action::Drop;
        };
        let Some(name) = named.into_iter().find(|&c| is_register(c)) else {
            self.clear();
            return Action::UnknownRegister(first);
        };
        if prefix == Some(INSERT_REGISTER) {
            self.clear();
            return Action::Run {
                name: INSERT_REGISTER_COMMAND,
                count: None,
                register: Some(name),
            };
        }
        self.register = Some(name);
        Action::Wait
    }

    pub(crate) fn feed<'p>(
        &mut self,
        keymap: &Keymap,
        mode: Mode,
        press: &'p KeyPress,
    ) -> Action<'p> {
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
        if let Some(action) = self.look_up(keymap, mode) {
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
            if let Some(action) = self.look_up(keymap, mode) {
                return action;
            }
        }
        self.clear();
        Action::Drop
    }

    fn look_up(&mut self, keymap: &Keymap, mode: Mode) -> Option<Action<'static>> {
        match keymap.lookup(mode, &self.keys) {
            Lookup::Command(name) => {
                let (count, register) = (self.count, self.register);
                self.clear();
                Some(Action::Run {
                    name,
                    count,
                    register,
                })
            }
            Lookup::Prefix => Some(Action::Wait),
            Lookup::None => None,
        }
    }
}

/// The count, the register, then the keys, separated by spaces: `3 "a g`;
/// a register prefix waiting for the name shows alone: `"`, `C-r`.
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
        f.write_str(&parts.join(" "))
    }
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

pub(crate) fn has_command_modifier(key: Key) -> bool {
    key.mods.contains(Modifiers::CTRL) || key.mods.contains(Modifiers::ALT)
}

pub(crate) fn printable(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

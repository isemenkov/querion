use std::fmt;
use std::num::NonZeroUsize;

use glyph_config::{Key, KeyCode, Modifiers};

use crate::keymap::{Keymap, Lookup};
use crate::mode::Mode;

/// Counts above this are cut to it, so a command looping `count` times
/// cannot stall the UI thread.
pub const MAX_COUNT: usize = 100_000;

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

/// A count prefix and keys that start a longer binding, waiting for the
/// next key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pending {
    count: Option<NonZeroUsize>,
    keys: Vec<Key>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action<'a> {
    Run {
        name: &'static str,
        count: Option<NonZeroUsize>,
    },
    Type(&'a str),
    Wait,
    Drop,
}

impl Pending {
    #[must_use]
    pub const fn count(&self) -> Option<NonZeroUsize> {
        self.count
    }

    #[must_use]
    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count.is_none() && self.keys.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.count = None;
        self.keys.clear();
    }

    pub(crate) fn feed<'p>(
        &mut self,
        keymap: &Keymap,
        mode: Mode,
        press: &'p KeyPress,
    ) -> Action<'p> {
        if mode == Mode::Normal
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
                let count = self.count;
                self.clear();
                Some(Action::Run { name, count })
            }
            Lookup::Prefix => Some(Action::Wait),
            Lookup::None => None,
        }
    }
}

/// The count, then the keys, separated by spaces: `3 g`.
impl fmt::Display for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        if let Some(count) = self.count {
            write!(f, "{count}")?;
            first = false;
        }
        for key in &self.keys {
            if !first {
                f.write_str(" ")?;
            }
            write!(f, "{key}")?;
            first = false;
        }
        Ok(())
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

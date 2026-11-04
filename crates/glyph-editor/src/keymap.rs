use std::collections::BTreeMap;
use std::ops::Bound;

use glyph_config::{ConfigError, Key, KeySequence, KeymapFile};

use crate::command::Registry;
use crate::input::{INSERT_REGISTER, REGISTER_PREFIX, count_digit};
use crate::mode::Mode;

const MODES: [(&str, Mode); 2] = [("normal", Mode::Normal), ("insert", Mode::Insert)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    Command(&'static str),
    /// The keys start at least one longer binding.
    Prefix,
    None,
}

/// Key sequences per mode, each bound to a registered command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keymap {
    normal: BTreeMap<KeySequence, &'static str>,
    insert: BTreeMap<KeySequence, &'static str>,
}

impl Keymap {
    /// `user` merged over `defaults`, every mode and command name checked.
    ///
    /// # Errors
    ///
    /// Every unknown mode and command, every normal-mode binding that
    /// starts with a digit or `"` and every insert-mode binding that
    /// starts with `C-r`, with the file and line it is on, in file and
    /// line order; nothing is resolved then.
    pub fn resolve(
        defaults: &KeymapFile,
        user: &KeymapFile,
        registry: &Registry,
    ) -> Result<Self, Vec<ConfigError>> {
        let merged = defaults.merge(user);
        let mut keymap = Self::default();
        let mut errors = Vec::new();
        for table in &merged.modes {
            let Some(mode) = MODES
                .iter()
                .find(|(name, _)| *name == table.mode)
                .map(|(_, mode)| *mode)
            else {
                errors.push(ConfigError::at(
                    &table.at,
                    format!("no mode named {}, use normal or insert", table.mode),
                ));
                continue;
            };
            for binding in &table.bindings {
                let Some(name) = &binding.command else {
                    continue;
                };
                if mode == Mode::Normal
                    && let Some(&first) = binding.keys.keys().first()
                    && count_digit(first).is_some()
                {
                    errors.push(ConfigError::at(
                        &binding.at,
                        format!("{first} is the count prefix in normal mode"),
                    ));
                    continue;
                }
                let prefix = match mode {
                    Mode::Normal => REGISTER_PREFIX,
                    Mode::Insert => INSERT_REGISTER,
                };
                if binding.keys.keys().first() == Some(&prefix) {
                    errors.push(ConfigError::at(
                        &binding.at,
                        format!("{prefix} is the register prefix in {} mode", table.mode),
                    ));
                    continue;
                }
                match registry.get(name) {
                    Some(command) => {
                        keymap
                            .mode_mut(mode)
                            .insert(binding.keys.clone(), command.name);
                    }
                    None => errors.push(ConfigError::at(
                        &binding.at,
                        format!("no command named {name}"),
                    )),
                }
            }
        }
        if errors.is_empty() {
            Ok(keymap)
        } else {
            errors.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
            Err(errors)
        }
    }

    /// No keys look up as `None`.
    #[must_use]
    pub fn lookup(&self, mode: Mode, keys: &[Key]) -> Lookup {
        if keys.is_empty() {
            return Lookup::None;
        }
        let map = self.mode(mode);
        if let Some(name) = map.get(keys) {
            return Lookup::Command(name);
        }
        let next = map
            .range::<[Key], _>((Bound::Excluded(keys), Bound::Unbounded))
            .next();
        match next {
            Some((longer, _)) if longer.starts_with(keys) => Lookup::Prefix,
            _ => Lookup::None,
        }
    }

    /// In key order.
    pub fn bindings(&self, mode: Mode) -> impl Iterator<Item = (&KeySequence, &'static str)> {
        self.mode(mode).iter().map(|(keys, name)| (keys, *name))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.normal.len() + self.insert.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    const fn mode(&self, mode: Mode) -> &BTreeMap<KeySequence, &'static str> {
        match mode {
            Mode::Normal => &self.normal,
            Mode::Insert => &self.insert,
        }
    }

    const fn mode_mut(&mut self, mode: Mode) -> &mut BTreeMap<KeySequence, &'static str> {
        match mode {
            Mode::Normal => &mut self.normal,
            Mode::Insert => &mut self.insert,
        }
    }
}

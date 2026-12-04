use std::collections::BTreeMap;
use std::ops::Bound;

use querion_config::{
    Binding, ConfigError, EXPERIMENTAL_PREFIX, Key, KeySequence, KeymapFile, Location,
};

use crate::command::{Registry, Scope};
use crate::input::{count_digit, register_prefix};
use crate::mode::Mode;

const MODES: [(&str, Mode); 3] = [
    ("normal", Mode::Normal),
    ("select", Mode::Select),
    ("insert", Mode::Insert),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    Command(&'static str),
    /// The keys start at least one longer binding.
    Prefix,
    None,
}

/// The table of panel keys in a keymap file.
const PANEL: &str = "panel";

/// The table of git log keys in a keymap file.
const GIT_LOG: &str = "git-log";

/// The table of result grid keys in a keymap file.
const GRID: &str = "database-grid";

/// The table of schema tree keys in a keymap file.
const TREE: &str = "database-tree";

/// The keys looked up before the mode's own while the focused view
/// shows a document of their kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyLayer {
    GitLog,
    Grid,
    /// Looked up before the `[panel]` keys while the Database panel is
    /// focused.
    Tree,
}

/// Key sequences per mode, each bound to a registered command, the keys
/// of a focused panel and the keys of the git log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keymap {
    normal: BTreeMap<KeySequence, &'static str>,
    select: BTreeMap<KeySequence, &'static str>,
    insert: BTreeMap<KeySequence, &'static str>,
    /// The `[panel]` bindings with the normal-mode bindings of global
    /// commands they do not overlap.
    panel: BTreeMap<KeySequence, &'static str>,
    /// The `[git-log]` bindings, looked up before the mode's own while
    /// the focused view shows the git log in normal or select mode.
    git_log: BTreeMap<KeySequence, &'static str>,
    /// The `[database-grid]` bindings, looked up as the git log's while
    /// the focused view shows a result grid.
    grid: BTreeMap<KeySequence, &'static str>,
    /// The `[database-tree]` bindings, looked up before the panel's own
    /// while the Database panel is focused.
    tree: BTreeMap<KeySequence, &'static str>,
}

/// Where a select-mode binding came from, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Layer {
    DefaultNormal,
    UserNormal,
    DefaultSelect,
    UserSelect,
}

#[derive(Debug, Clone)]
struct Entry {
    keys: KeySequence,
    command: &'static str,
    at: Location,
    layer: Layer,
}

impl Keymap {
    /// `user` merged over `defaults`, every mode and command name checked;
    /// `resolve_with_warnings` without the warnings.
    ///
    /// # Errors
    ///
    /// As `resolve_with_warnings`.
    pub fn resolve(
        defaults: &KeymapFile,
        user: &KeymapFile,
        registry: &Registry,
    ) -> Result<Self, Vec<ConfigError>> {
        Self::resolve_with_warnings(defaults, user, registry).map(|(keymap, _)| keymap)
    }

    /// `user` merged over `defaults`, every mode and command name checked,
    /// with a warning for every binding to an unregistered `exp_` command,
    /// which is left out. The select-mode map is the resolved normal-mode
    /// map with the `[select]` bindings of `defaults`, then of `user`, over
    /// it per sequence; an empty command there unbinds an inherited
    /// sequence.
    ///
    /// # Errors
    ///
    /// Every unknown mode and command, every normal- or select-mode
    /// binding that starts with a digit or `"`, every insert-mode binding
    /// that starts with `C-r`, every select-mode binding that overlaps an
    /// inherited one, every `[git-log]`, `[database-grid]` and `[database-tree]`
    /// binding that starts with a digit or `"` and every `[panel]` binding to a command that edits text,
    /// with the file and line it is on, in file and line order; nothing
    /// is resolved then. A focused panel looks keys up in its `[panel]`
    /// bindings, then in the normal-mode bindings of global commands that
    /// overlap none of them.
    pub fn resolve_with_warnings(
        defaults: &KeymapFile,
        user: &KeymapFile,
        registry: &Registry,
    ) -> Result<(Self, Vec<ConfigError>), Vec<ConfigError>> {
        let (user, mut warnings) = without_gone_experiments(user, registry);
        let merged = defaults.merge(&user);
        let default_normal = defaults.modes.iter().find(|m| m.mode == "normal");
        let mut keymap = Self::default();
        let mut errors = Vec::new();
        let mut normal = Vec::new();
        let mut panel = BTreeMap::new();
        for table in &merged.modes {
            if table.mode == PANEL {
                panel_bindings(&table.bindings, registry, &mut panel, &mut errors);
                continue;
            }
            if table.mode == GIT_LOG || table.mode == GRID || table.mode == TREE {
                let (place, map) = match table.mode.as_str() {
                    GIT_LOG => ("the git log", &mut keymap.git_log),
                    GRID => ("the result grid", &mut keymap.grid),
                    _ => ("the schema tree", &mut keymap.tree),
                };
                for binding in &table.bindings {
                    let Some(name) = &binding.command else {
                        continue;
                    };
                    match check(binding, name, Mode::Normal, place, registry) {
                        Ok(command) => {
                            map.insert(binding.keys.clone(), command);
                        }
                        Err(error) => errors.push(error),
                    }
                }
                continue;
            }
            let Some(mode) = mode_named(&table.mode) else {
                errors.push(ConfigError::at(
                    &table.at,
                    format!(
                        "no mode named {}, use normal, select, insert, panel, git-log, database-grid or database-tree",
                        table.mode
                    ),
                ));
                continue;
            };
            if mode == Mode::Select {
                continue;
            }
            for binding in &table.bindings {
                let Some(name) = &binding.command else {
                    continue;
                };
                let place = format!("{} mode", table.mode);
                let command = match check(binding, name, mode, &place, registry) {
                    Ok(command) => command,
                    Err(error) => {
                        errors.push(error);
                        continue;
                    }
                };
                keymap.mode_mut(mode).insert(binding.keys.clone(), command);
                if mode == Mode::Normal {
                    let default = default_normal.is_some_and(|t| t.bindings.contains(binding));
                    normal.push(Entry {
                        keys: binding.keys.clone(),
                        command,
                        at: binding.at.clone(),
                        layer: if default {
                            Layer::DefaultNormal
                        } else {
                            Layer::UserNormal
                        },
                    });
                }
            }
        }
        keymap.select = select_map(normal, defaults, &user, registry, &mut errors);
        let inherited: Vec<(KeySequence, &'static str)> = keymap
            .normal
            .iter()
            .filter(|(keys, name)| {
                registry
                    .get(name)
                    .is_some_and(|command| command.scope == Scope::Global)
                    && !panel.keys().any(|own| overlap(own, keys))
            })
            .map(|(keys, name)| (keys.clone(), *name))
            .collect();
        panel.extend(inherited);
        keymap.panel = panel;
        if errors.is_empty() {
            warnings.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
            Ok((keymap, warnings))
        } else {
            errors.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
            Err(errors)
        }
    }

    /// No keys look up as `None`.
    #[must_use]
    pub fn lookup(&self, mode: Mode, keys: &[Key]) -> Lookup {
        lookup_in(self.mode(mode), keys)
    }

    /// In key order.
    pub fn bindings(&self, mode: Mode) -> impl Iterator<Item = (&KeySequence, &'static str)> {
        self.mode(mode).iter().map(|(keys, name)| (keys, *name))
    }

    /// `lookup` in a focused panel's keys.
    #[must_use]
    pub fn lookup_panel(&self, keys: &[Key]) -> Lookup {
        lookup_in(&self.panel, keys)
    }

    /// A focused panel's keys in key order.
    pub fn panel_bindings(&self) -> impl Iterator<Item = (&KeySequence, &'static str)> {
        self.panel.iter().map(|(keys, name)| (keys, *name))
    }

    /// `lookup` in the git log's own keys.
    #[must_use]
    pub fn lookup_git_log(&self, keys: &[Key]) -> Lookup {
        lookup_in(&self.git_log, keys)
    }

    /// The git log's own keys in key order.
    pub fn git_log_bindings(&self) -> impl Iterator<Item = (&KeySequence, &'static str)> {
        self.git_log.iter().map(|(keys, name)| (keys, *name))
    }

    /// `lookup` in the result grid's own keys.
    #[must_use]
    pub fn lookup_grid(&self, keys: &[Key]) -> Lookup {
        lookup_in(&self.grid, keys)
    }

    /// The result grid's own keys in key order.
    pub fn grid_bindings(&self) -> impl Iterator<Item = (&KeySequence, &'static str)> {
        self.grid.iter().map(|(keys, name)| (keys, *name))
    }

    /// The schema tree's own keys in key order.
    pub fn tree_bindings(&self) -> impl Iterator<Item = (&KeySequence, &'static str)> {
        self.tree.iter().map(|(keys, name)| (keys, *name))
    }

    /// `lookup` in the layer's keys.
    #[must_use]
    pub fn lookup_layer(&self, layer: KeyLayer, keys: &[Key]) -> Lookup {
        match layer {
            KeyLayer::GitLog => self.lookup_git_log(keys),
            KeyLayer::Grid => self.lookup_grid(keys),
            KeyLayer::Tree => lookup_in(&self.tree, keys),
        }
    }

    /// `lookup_panel` with `layer`'s keys looked up first.
    #[must_use]
    pub fn lookup_panel_in(&self, layer: Option<KeyLayer>, keys: &[Key]) -> Lookup {
        if let Some(layer) = layer {
            match self.lookup_layer(layer, keys) {
                Lookup::None => {}
                found => return found,
            }
        }
        self.lookup_panel(keys)
    }

    /// Bindings of every mode; a select-mode binding inherited from normal
    /// mode counts in both.
    #[must_use]
    pub fn len(&self) -> usize {
        self.normal.len() + self.select.len() + self.insert.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    const fn mode(&self, mode: Mode) -> &BTreeMap<KeySequence, &'static str> {
        match mode {
            Mode::Normal => &self.normal,
            Mode::Select => &self.select,
            Mode::Insert => &self.insert,
        }
    }

    const fn mode_mut(&mut self, mode: Mode) -> &mut BTreeMap<KeySequence, &'static str> {
        match mode {
            Mode::Normal => &mut self.normal,
            Mode::Select => &mut self.select,
            Mode::Insert => &mut self.insert,
        }
    }
}

fn lookup_in(map: &BTreeMap<KeySequence, &'static str>, keys: &[Key]) -> Lookup {
    if keys.is_empty() {
        return Lookup::None;
    }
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

/// The `[panel]` bindings, each to a registered global command.
fn panel_bindings(
    bindings: &[Binding],
    registry: &Registry,
    panel: &mut BTreeMap<KeySequence, &'static str>,
    errors: &mut Vec<ConfigError>,
) {
    for binding in bindings {
        let Some(name) = &binding.command else {
            continue;
        };
        match registry.get(name) {
            None => errors.push(ConfigError::at(
                &binding.at,
                format!("no command named {name}"),
            )),
            Some(command) if command.scope == Scope::Text => errors.push(ConfigError::at(
                &binding.at,
                format!("{name} edits text and cannot run in a panel"),
            )),
            Some(command) => {
                panel.insert(binding.keys.clone(), command.name);
            }
        }
    }
}

fn mode_named(name: &str) -> Option<Mode> {
    MODES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, mode)| *mode)
}

/// The registered command `binding` runs in `mode`.
fn check(
    binding: &Binding,
    name: &str,
    mode: Mode,
    place: &str,
    registry: &Registry,
) -> Result<&'static str, ConfigError> {
    let first = binding.keys.keys().first().copied();
    if mode != Mode::Insert
        && let Some(first) = first
        && count_digit(first).is_some()
    {
        return Err(ConfigError::at(
            &binding.at,
            format!("{first} is the count prefix in {place}"),
        ));
    }
    let prefix = register_prefix(mode);
    if first == Some(prefix) {
        return Err(ConfigError::at(
            &binding.at,
            format!("{prefix} is the register prefix in {place}"),
        ));
    }
    registry
        .get(name)
        .map(|command| command.name)
        .ok_or_else(|| ConfigError::at(&binding.at, format!("no command named {name}")))
}

/// `user` without its bindings to unregistered `exp_` commands, such as
/// those of a removed experiment, with a warning for each.
fn without_gone_experiments(
    user: &KeymapFile,
    registry: &Registry,
) -> (KeymapFile, Vec<ConfigError>) {
    let mut kept = user.clone();
    let mut warnings = Vec::new();
    for table in &mut kept.modes {
        table.bindings.retain(|binding| {
            let gone = binding.command.as_deref().filter(|name| {
                name.starts_with(EXPERIMENTAL_PREFIX) && registry.get(name).is_none()
            });
            if let Some(name) = gone {
                warnings.push(ConfigError::at(
                    &binding.at,
                    format!("no command named {name}, ignored"),
                ));
            }
            gone.is_none()
        });
    }
    (kept, warnings)
}

fn overlap(a: &KeySequence, b: &KeySequence) -> bool {
    a.starts_with(b.keys()) || b.starts_with(a.keys())
}

/// The normal-mode entries with the `[select]` tables of `defaults` and
/// `user` over them. A select binding replaces the binding of its
/// sequence and the select bindings of a lower layer it overlaps; one
/// overlapping an inherited normal binding is an error, except that a
/// built-in select binding gives way to a user's normal binding.
fn select_map(
    normal: Vec<Entry>,
    defaults: &KeymapFile,
    user: &KeymapFile,
    registry: &Registry,
    errors: &mut Vec<ConfigError>,
) -> BTreeMap<KeySequence, &'static str> {
    let mut entries = normal;
    for (file, layer) in [(defaults, Layer::DefaultSelect), (user, Layer::UserSelect)] {
        let Some(table) = file.modes.iter().find(|m| m.mode == "select") else {
            continue;
        };
        for binding in &table.bindings {
            let keys = &binding.keys;
            let Some(name) = &binding.command else {
                entries.retain(|e| e.keys != *keys);
                continue;
            };
            let command = match check(binding, name, Mode::Select, "select mode", registry) {
                Ok(command) => command,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            entries.retain(|e| {
                e.keys != *keys && !(e.layer >= Layer::DefaultSelect && overlap(&e.keys, keys))
            });
            let inherited = entries.iter().find(|e| overlap(&e.keys, keys));
            if let Some(other) = inherited {
                if layer == Layer::DefaultSelect && other.layer == Layer::UserNormal {
                    continue;
                }
                let place = if other.at.file == binding.at.file {
                    format!("on line {}", other.at.line)
                } else {
                    format!("from {}", other.at.file.display())
                };
                errors.push(ConfigError::at(
                    &binding.at,
                    format!(
                        "{keys} and {} {place} overlap in select: a key cannot both run a command and start a longer sequence",
                        other.keys
                    ),
                ));
                continue;
            }
            entries.push(Entry {
                keys: keys.clone(),
                command,
                at: binding.at.clone(),
                layer,
            });
        }
    }
    entries.into_iter().map(|e| (e.keys, e.command)).collect()
}

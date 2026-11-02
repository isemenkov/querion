use std::path::Path;
use std::sync::Arc;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::error::{ConfigError, Location, line_of};
use crate::key::KeySequence;

const DEFAULT: &str = include_str!("default_keymap.toml");
const DEFAULT_FILE: &str = "built-in keymap";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub keys: KeySequence,
    /// `None` unbinds the default binding of `keys`.
    pub command: Option<String>,
    pub at: Location,
}

/// The bindings of one mode table, in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeBindings {
    pub mode: String,
    pub at: Location,
    pub bindings: Vec<Binding>,
}

/// A parsed `keymap.toml`: mode tables in file order. Within one mode no
/// two bindings have the same sequence and no bound sequence is a prefix
/// of another.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeymapFile {
    pub modes: Vec<ModeBindings>,
}

/// # Errors
///
/// A TOML syntax error alone, otherwise every bad mode table, value,
/// key sequence, duplicate and prefix conflict. The file is rejected
/// whole.
pub fn parse(source: &str, file: &Path) -> Result<KeymapFile, Vec<ConfigError>> {
    let file: Arc<Path> = Arc::from(file);
    let root = DeTable::parse(source)
        .map_err(|error| vec![ConfigError::from_toml(&file, source, &error)])?;
    let locate = |offset: usize| Location {
        file: Arc::clone(&file),
        line: line_of(source, offset),
    };
    let mut errors = Vec::new();
    let mut modes = Vec::new();
    for (name, value) in root.get_ref() {
        let at = locate(name.span().start);
        let Some(table) = value.get_ref().as_table() else {
            errors.push(ConfigError::at(
                &at,
                format!("{} must be a table of bindings", name.get_ref()),
            ));
            continue;
        };
        let bindings = mode_bindings(name.get_ref(), table, &locate, &mut errors);
        modes.push(ModeBindings {
            mode: name.get_ref().to_string(),
            at,
            bindings,
        });
    }
    modes.sort_by_key(|mode| mode.at.line);
    if errors.is_empty() {
        Ok(KeymapFile { modes })
    } else {
        errors.sort_by_key(|error| error.line);
        Err(errors)
    }
}

fn mode_bindings(
    mode: &str,
    table: &DeTable<'_>,
    locate: &impl Fn(usize) -> Location,
    errors: &mut Vec<ConfigError>,
) -> Vec<Binding> {
    let mut bindings: Vec<Binding> = Vec::new();
    let mut entries: Vec<(&Spanned<_>, &Spanned<DeValue<'_>>)> = table.iter().collect();
    entries.sort_by_key(|(key, _)| key.span().start);
    for (key, value) in entries {
        let at = locate(key.span().start);
        let text: &str = key.get_ref();
        let command = match value.get_ref() {
            DeValue::String(command) if command.is_empty() => None,
            DeValue::String(command) => Some(command.to_string()),
            other => {
                errors.push(ConfigError::at(
                    &at,
                    format!(
                        "{text} must be bound to a command name in quotes, not a {}",
                        other.type_str()
                    ),
                ));
                continue;
            }
        };
        let keys = match KeySequence::parse(text) {
            Ok(keys) => keys,
            Err(error) => {
                errors.push(ConfigError::at(&at, format!("{text:?}: {error}")));
                continue;
            }
        };
        if let Some(conflict) = conflict(&bindings, &keys, command.is_some()) {
            errors.push(ConfigError::at(&at, conflict.message(&keys, mode)));
            continue;
        }
        bindings.push(Binding { keys, command, at });
    }
    bindings
}

enum Conflict<'a> {
    Same(&'a Binding),
    Prefix(&'a Binding),
}

impl Conflict<'_> {
    fn message(&self, keys: &KeySequence, mode: &str) -> String {
        match self {
            Self::Same(earlier) => {
                format!("{keys} is already in {mode} on line {}", earlier.at.line)
            }
            Self::Prefix(earlier) => format!(
                "{keys} and {} on line {} overlap in {mode}: a key cannot both run a command and start a longer sequence",
                earlier.keys, earlier.at.line
            ),
        }
    }
}

fn conflict<'a>(earlier: &'a [Binding], keys: &KeySequence, binds: bool) -> Option<Conflict<'a>> {
    if let Some(same) = earlier.iter().find(|b| b.keys == *keys) {
        return Some(Conflict::Same(same));
    }
    if !binds {
        return None;
    }
    earlier
        .iter()
        .filter(|b| b.command.is_some())
        .find(|b| b.keys.starts_with(keys.keys()) || keys.starts_with(b.keys.keys()))
        .map(Conflict::Prefix)
}

/// The default keymap shipped in the binary, parsed with the same code
/// as a user file.
#[must_use]
pub fn defaults() -> KeymapFile {
    parse(DEFAULT, Path::new(DEFAULT_FILE)).unwrap_or_default()
}

impl KeymapFile {
    /// `user` over `self`, per mode: a user binding replaces the binding
    /// with its sequence and removes those that are its prefix or extend
    /// it; an unbinding removes only its own sequence. Modes only `user`
    /// has are added, unbindings dropped.
    #[must_use]
    pub fn merge(&self, user: &Self) -> Self {
        let mut merged = self.clone();
        for over in &user.modes {
            let Some(base) = merged.modes.iter_mut().find(|m| m.mode == over.mode) else {
                merged.modes.push(ModeBindings {
                    mode: over.mode.clone(),
                    at: over.at.clone(),
                    bindings: over
                        .bindings
                        .iter()
                        .filter(|b| b.command.is_some())
                        .cloned()
                        .collect(),
                });
                continue;
            };
            for binding in &over.bindings {
                let keys = &binding.keys;
                if binding.command.is_some() {
                    base.bindings.retain(|b| {
                        !b.keys.starts_with(keys.keys()) && !keys.starts_with(b.keys.keys())
                    });
                    base.bindings.push(binding.clone());
                } else {
                    base.bindings.retain(|b| b.keys != *keys);
                }
            }
        }
        merged
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::key::{Key, KeyCode, Modifiers};

    const FILE: &str = "/c/glyph/keymap.toml";

    fn seq(text: &str) -> KeySequence {
        KeySequence::parse(text).unwrap_or_else(|_| KeySequence::from(Vec::new()))
    }

    fn table(file: &KeymapFile, mode: &str) -> Vec<(String, Option<String>, usize)> {
        file.modes
            .iter()
            .find(|m| m.mode == mode)
            .map(|m| {
                m.bindings
                    .iter()
                    .map(|b| (b.keys.to_string(), b.command.clone(), b.at.line))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn bound(keys: &str, command: &str, line: usize) -> (String, Option<String>, usize) {
        (keys.to_owned(), Some(command.to_owned()), line)
    }

    fn ok(source: &str) -> KeymapFile {
        let parsed = parse(source, Path::new(FILE));
        assert!(parsed.is_ok(), "{parsed:?}");
        parsed.unwrap_or_default()
    }

    fn errors(source: &str) -> Vec<String> {
        match parse(source, Path::new(FILE)) {
            Ok(file) => vec![format!("parsed: {file:?}")],
            Err(errors) => errors.iter().map(ToString::to_string).collect(),
        }
    }

    #[test]
    fn bindings_keep_their_lines() {
        let file = ok(
            "# keys\n\n[normal]\nh = \"move_char_left\"\n\n# go\n\"g h\" = \"goto_line_start\"\n\"$\" = \"goto_line_end\"\n[insert]\nesc = \"normal_mode\"\n",
        );
        assert_eq!(
            table(&file, "normal"),
            [
                bound("h", "move_char_left", 4),
                bound("g h", "goto_line_start", 7),
                bound("$", "goto_line_end", 8),
            ]
        );
        assert_eq!(table(&file, "insert"), [bound("esc", "normal_mode", 10)]);
        let modes: Vec<_> = file
            .modes
            .iter()
            .map(|m| (m.mode.as_str(), m.at.line))
            .collect();
        assert_eq!(modes, [("normal", 3), ("insert", 9)]);
        assert_eq!(file.modes[0].at.file.as_ref(), Path::new(FILE));
        assert_eq!(file.modes[0].bindings[0].keys, seq("h"));
    }

    #[test]
    fn multi_line_inline_table() {
        let file = ok("normal = {\n  h = \"move_char_left\",\n  l = \"move_char_right\",\n}\n");
        assert_eq!(
            table(&file, "normal"),
            [
                bound("h", "move_char_left", 2),
                bound("l", "move_char_right", 3)
            ]
        );
    }

    #[test]
    fn empty_value_unbinds() {
        let file = ok("[normal]\nu = \"\"\n");
        assert_eq!(table(&file, "normal"), [("u".to_owned(), None, 2)]);
    }

    #[test]
    fn empty_source_has_no_modes() {
        assert_eq!(ok(""), KeymapFile::default());
    }

    #[test]
    fn syntax_error_alone() {
        assert_eq!(
            errors("[normal]\nh = \"move_char_left\"\nj = \n"),
            [format!(
                "{FILE}:3: string values must be quoted, expected literal string"
            )]
        );
    }

    #[test]
    fn mode_must_be_a_table() {
        assert_eq!(
            errors("normal = \"h\"\n"),
            [format!("{FILE}:1: normal must be a table of bindings")]
        );
    }

    #[test]
    fn value_must_be_a_string() {
        assert_eq!(
            errors("[normal]\nh = 3\n"),
            [format!(
                "{FILE}:2: h must be bound to a command name in quotes, not a integer"
            )]
        );
        assert_eq!(
            errors("[normal]\ng.h = \"goto_line_start\"\n"),
            [format!(
                "{FILE}:2: g must be bound to a command name in quotes, not a table"
            )]
        );
    }

    #[test]
    fn bad_key_names_the_key() {
        assert_eq!(
            errors("[normal]\n\"S-a\" = \"append_mode\"\n"),
            [format!(
                "{FILE}:2: \"S-a\": S-a: S- goes only with named keys, write the character it types (A)"
            )]
        );
        assert_eq!(
            errors("[normal]\n\"g  h\" = \"x\"\n"),
            [format!("{FILE}:2: \"g  h\": empty key")]
        );
    }

    #[test]
    fn prefix_conflict_in_both_orders() {
        let short_first = errors("[normal]\ng = \"a\"\n\"g h\" = \"b\"\n");
        assert_eq!(
            short_first,
            [format!(
                "{FILE}:3: g h and g on line 2 overlap in normal: a key cannot both run a command and start a longer sequence"
            )]
        );
        let long_first = errors("[normal]\n\"g h\" = \"b\"\ng = \"a\"\n");
        assert_eq!(
            long_first,
            [format!(
                "{FILE}:3: g and g h on line 2 overlap in normal: a key cannot both run a command and start a longer sequence"
            )]
        );
    }

    #[test]
    fn same_sequence_spelled_twice() {
        assert_eq!(
            errors("[normal]\n\"C-A-x\" = \"a\"\n\"A-C-x\" = \"b\"\n"),
            [format!("{FILE}:3: C-A-x is already in normal on line 2")]
        );
    }

    #[test]
    fn unbinding_does_not_conflict_with_extensions() {
        let file = ok("[normal]\ng = \"\"\n\"g h\" = \"a\"\n");
        assert_eq!(
            table(&file, "normal"),
            [("g".to_owned(), None, 2), bound("g h", "a", 3)]
        );
    }

    #[test]
    fn modes_are_checked_apart() {
        let file = ok("[normal]\ng = \"a\"\n[insert]\n\"g h\" = \"b\"\n");
        assert_eq!(table(&file, "normal"), [bound("g", "a", 2)]);
        assert_eq!(table(&file, "insert"), [bound("g h", "b", 4)]);
    }

    #[test]
    fn every_error_is_reported() {
        assert_eq!(
            errors(
                "[normal]\nh = 1\n\"S-x\" = \"a\"\nfoo = \"b\"\nj = \"c\"\nj2 = \"d\"\n[insert]\n\"g\" = \"e\"\n\"g h\" = \"f\"\nvisual = 4\n"
            ),
            [
                format!("{FILE}:2: h must be bound to a command name in quotes, not a integer"),
                format!(
                    "{FILE}:3: \"S-x\": S-x: S- goes only with named keys, write the character it types (X)"
                ),
                format!("{FILE}:4: \"foo\": foo is not a key"),
                format!("{FILE}:6: \"j2\": j2 is not a key"),
                format!(
                    "{FILE}:9: g h and g on line 8 overlap in insert: a key cannot both run a command and start a longer sequence"
                ),
                format!(
                    "{FILE}:10: visual must be bound to a command name in quotes, not a integer"
                ),
            ]
        );
    }

    #[test]
    fn default_keymap_parses() {
        let parsed = parse(DEFAULT, Path::new(DEFAULT_FILE));
        assert!(parsed.is_ok(), "{parsed:?}");
        let file = defaults();
        assert_eq!(Some(&file), parsed.as_ref().ok());
        assert!(table(&file, "normal").iter().any(
            |(keys, command, _)| keys == "g h" && command.as_deref() == Some("goto_line_start")
        ));
        assert!(
            file.modes
                .iter()
                .all(|m| m.bindings.iter().all(|b| b.command.is_some()))
        );
        assert_eq!(
            file.modes[0].at.file.as_ref(),
            PathBuf::from(DEFAULT_FILE).as_path()
        );
    }

    fn user(source: &str) -> KeymapFile {
        let parsed = parse(source, Path::new("user.toml"));
        assert!(parsed.is_ok(), "{parsed:?}");
        parsed.unwrap_or_default()
    }

    fn names(file: &KeymapFile, mode: &str) -> Vec<(String, String)> {
        let mut names: Vec<_> = table(file, mode)
            .into_iter()
            .map(|(keys, command, _)| (keys, command.unwrap_or_default()))
            .collect();
        names.sort();
        names
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs: Vec<_> = list
            .iter()
            .map(|(k, c)| ((*k).to_owned(), (*c).to_owned()))
            .collect();
        pairs.sort();
        pairs
    }

    #[test]
    fn user_binding_replaces_the_same_sequence() {
        let base = user("[normal]\nu = \"undo\"\nh = \"left\"\n");
        let merged = base.merge(&user("[normal]\nu = \"redo\"\n"));
        assert_eq!(
            names(&merged, "normal"),
            pairs(&[("h", "left"), ("u", "redo")])
        );
        let u = merged.modes[0].bindings.iter().find(|b| b.keys == seq("u"));
        assert_eq!(u.map(|b| b.at.file.as_ref()), Some(Path::new("user.toml")));
    }

    #[test]
    fn user_binding_removes_default_prefixes_and_extensions() {
        let base = user("[normal]\n\"g h\" = \"start\"\n\"g l\" = \"end\"\nh = \"left\"\n");
        let merged = base.merge(&user("[normal]\ng = \"goto\"\n"));
        assert_eq!(
            names(&merged, "normal"),
            pairs(&[("g", "goto"), ("h", "left")])
        );
        let base = user("[normal]\ng = \"goto\"\nh = \"left\"\n");
        let merged = base.merge(&user("[normal]\n\"g g\" = \"top\"\n"));
        assert_eq!(
            names(&merged, "normal"),
            pairs(&[("g g", "top"), ("h", "left")])
        );
    }

    #[test]
    fn empty_value_unbinds_only_its_sequence() {
        let base = user("[normal]\n\"g h\" = \"start\"\n\"g l\" = \"end\"\nu = \"undo\"\n");
        let merged = base.merge(&user(
            "[normal]\nu = \"\"\n\"g h\" = \"\"\ng = \"\"\nq = \"\"\n",
        ));
        assert_eq!(names(&merged, "normal"), pairs(&[("g l", "end")]));
    }

    #[test]
    fn other_modes_are_untouched() {
        let base = user("[normal]\nu = \"undo\"\n[insert]\nesc = \"normal_mode\"\n");
        let merged = base.merge(&user("[insert]\nesc = \"\"\nret = \"newline\"\n"));
        assert_eq!(names(&merged, "normal"), pairs(&[("u", "undo")]));
        assert_eq!(names(&merged, "insert"), pairs(&[("ret", "newline")]));
    }

    #[test]
    fn user_only_mode_is_added_without_unbindings() {
        let base = user("[normal]\nu = \"undo\"\n");
        let merged = base.merge(&user("[visual]\nx = \"\"\ny = \"yank\"\n"));
        assert_eq!(names(&merged, "visual"), pairs(&[("y", "yank")]));
        let visual = merged.modes.iter().find(|m| m.mode == "visual");
        assert_eq!(visual.map(|m| m.at.line), Some(1));
        assert_eq!(merged.merge(&KeymapFile::default()), merged);
    }

    #[test]
    fn named_keys_are_parsed_into_codes() {
        let file = ok("[insert]\n\"C-A-x\" = \"a\"\n");
        assert_eq!(
            file.modes[0].bindings[0].keys.keys(),
            [Key::new(
                KeyCode::Char('x'),
                Modifiers::CTRL | Modifiers::ALT
            )]
        );
    }
}

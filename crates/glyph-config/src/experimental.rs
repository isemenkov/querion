use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use toml::Spanned;
use toml_edit::{DocumentMut, Item, Value};

use crate::error::{ConfigError, Location, line_of};

/// An experimental feature `[experimental]` can turn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Experiment {
    /// Lower-case letters, digits and `_`; its commands are named
    /// `exp_<name>` or `exp_<name>_<action>`.
    pub name: &'static str,
    /// One line on what it turns on, written above its name in
    /// `config.toml`.
    pub about: &'static str,
}

/// The experimental features `[experimental]` can turn on.
pub const EXPERIMENTS: &[Experiment] = &[
    Experiment {
        name: "explorer",
        about: "A file explorer over the panes: one directory at a time, filter, deep search, preview.",
    },
    Experiment {
        name: "git",
        about: "Git repository work: a status picker that stages and unstages files, commit and amend, push, pull and fetch, switching and creating branches, resolving merge conflicts.",
    },
    Experiment {
        name: "git_diff",
        about: "Git diff signs, hunks and inline changes against HEAD and the index.",
    },
    Experiment {
        name: "git_log",
        about: "A read-only git log with a drawn commit graph, a branch and tag picker and commit details.",
    },
    Experiment {
        name: "symbols",
        about: "A symbol outline of the focused file that shows each symbol's code as you move, and a workspace symbol search.",
    },
];

/// What every experimental command's name starts with.
pub const EXPERIMENTAL_PREFIX: &str = "exp_";

/// The enabled experiments among a list of known ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Experiments {
    known: &'static [Experiment],
    on: Vec<&'static str>,
}

impl Default for Experiments {
    fn default() -> Self {
        Self::none(EXPERIMENTS)
    }
}

impl Experiments {
    /// Every one of `known` off.
    #[must_use]
    pub const fn none(known: &'static [Experiment]) -> Self {
        Self {
            known,
            on: Vec::new(),
        }
    }

    #[must_use]
    pub const fn known(&self) -> &'static [Experiment] {
        self.known
    }

    /// # Panics
    ///
    /// In debug builds, when `name` is not a known experiment.
    #[must_use]
    pub fn is_on(&self, name: &str) -> bool {
        debug_assert!(
            is_known(self.known, name),
            "no experimental feature named {name}"
        );
        self.on.contains(&name)
    }

    /// Turns `name` on or off; false and nothing changes when it is not
    /// known.
    pub fn set(&mut self, name: &str, on: bool) -> bool {
        let Some(known) = self
            .known
            .iter()
            .map(|experiment| experiment.name)
            .find(|&known| known == name)
        else {
            return false;
        };
        self.on.retain(|&enabled| enabled != known);
        if on {
            self.on.push(known);
        }
        true
    }

    /// The known experiment the `exp_` command `command` belongs to: the
    /// longest name it is `exp_<name>` or starts with `exp_<name>_` of.
    #[must_use]
    pub fn of_command(&self, command: &str) -> Option<&'static str> {
        let rest = command.strip_prefix(EXPERIMENTAL_PREFIX)?;
        self.known
            .iter()
            .map(|experiment| experiment.name)
            .filter(|name| {
                rest.strip_prefix(name)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with('_'))
            })
            .max_by_key(|name| name.len())
    }
}

/// The `[experimental]` table: experiment names as written, each set to
/// on or off.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(transparent)]
pub struct UserExperiments(BTreeMap<String, Spanned<bool>>);

impl UserExperiments {
    /// `below` with every known name of the table set.
    #[must_use]
    pub fn apply(&self, below: &Experiments) -> Experiments {
        let mut experiments = below.clone();
        for (name, on) in &self.0 {
            experiments.set(name, *on.get_ref());
        }
        experiments
    }

    /// A warning with its line for every name of the table not in
    /// `known`; `source` is the text the table was parsed from.
    pub(crate) fn unknown(
        &self,
        known: &[Experiment],
        source: &str,
        file: &Path,
    ) -> Vec<ConfigError> {
        let file: Arc<Path> = Arc::from(file);
        let mut unknown: Vec<(usize, &str)> = self
            .0
            .iter()
            .filter(|(name, _)| !is_known(known, name))
            .map(|(name, on)| (line_of(source, on.span().start), name.as_str()))
            .collect();
        unknown.sort_unstable();
        unknown
            .into_iter()
            .map(|(line, name)| {
                let at = Location {
                    file: Arc::clone(&file),
                    line,
                };
                ConfigError::at(
                    &at,
                    format!("no experimental feature named {name}, ignored"),
                )
            })
            .collect()
    }
}

fn is_known(known: &[Experiment], name: &str) -> bool {
    known.iter().any(|experiment| experiment.name == name)
}

/// The new text of `config.toml` from [`sync`], with what changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    pub text: String,
    /// The known names that were missing, in the known list's order.
    pub added: Vec<&'static str>,
    /// The unknown names set to `false` that were dropped, in file order.
    pub removed: Vec<String>,
}

/// `config.toml` with every one of `known` missing from `[experimental]`
/// added at the table's end as `name = false` under a `# about` line, in
/// the table's own form (header, dotted keys or inline), and every
/// unknown name set to `false` dropped with the lines above it. Without
/// the table it is appended and the rest stays byte for byte; without a
/// file (`source` is `None`) the text is the table alone. `None` when
/// nothing changes or `source` is no TOML document.
#[must_use]
pub fn sync(source: Option<&str>, known: &[Experiment]) -> Option<Synced> {
    let Some(source) = source else {
        return Some(Synced {
            text: table(known),
            added: known.iter().map(|experiment| experiment.name).collect(),
            removed: Vec::new(),
        });
    };
    let mut document: DocumentMut = source.parse().ok()?;
    let Some(item) = document.get_mut("experimental") else {
        let mut text = source.to_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        if !text.trim().is_empty() && !text.ends_with("\n\n") {
            text.push('\n');
        }
        text.push_str(&table(known));
        return Some(Synced {
            text,
            added: known.iter().map(|experiment| experiment.name).collect(),
            removed: Vec::new(),
        });
    };
    let (added, removed) = match item {
        Item::Table(table) => {
            let removed = drop_gone(
                table.iter().map(|(name, item)| (name, item.as_bool())),
                known,
            );
            for name in &removed {
                table.remove(name);
            }
            let added = missing(known, |name| table.contains_key(name));
            for experiment in &added {
                table.insert(experiment.name, toml_edit::value(false));
                if let Some(mut key) = table.key_mut(experiment.name) {
                    key.leaf_decor_mut()
                        .set_prefix(format!("# {}\n", experiment.about));
                }
            }
            (added, removed)
        }
        Item::Value(Value::InlineTable(table)) => {
            let removed = drop_gone(
                table.iter().map(|(name, value)| (name, value.as_bool())),
                known,
            );
            for name in &removed {
                table.remove(name);
            }
            let added = missing(known, |name| table.contains_key(name));
            for experiment in &added {
                let mut value = Value::from(false);
                if let Some((_, last)) = table.iter_mut().last()
                    && let Some(suffix) = last.decor().suffix().cloned()
                {
                    last.decor_mut().set_suffix("");
                    value.decor_mut().set_suffix(suffix);
                }
                table.insert(experiment.name, value);
            }
            (added, removed)
        }
        _ => return None,
    };
    if added.is_empty() && removed.is_empty() {
        return None;
    }
    Some(Synced {
        text: document.to_string(),
        added: added.iter().map(|experiment| experiment.name).collect(),
        removed,
    })
}

fn table(known: &[Experiment]) -> String {
    known
        .iter()
        .fold(String::from("[experimental]\n"), |mut text, experiment| {
            let _ = write!(
                text,
                "# {}\n{} = false\n",
                experiment.about, experiment.name
            );
            text
        })
}

fn drop_gone<'a>(
    entries: impl Iterator<Item = (&'a str, Option<bool>)>,
    known: &[Experiment],
) -> Vec<String> {
    entries
        .filter(|&(name, on)| on == Some(false) && !is_known(known, name))
        .map(|(name, _)| name.to_owned())
        .collect()
}

fn missing(known: &[Experiment], present: impl Fn(&str) -> bool) -> Vec<Experiment> {
    known
        .iter()
        .filter(|experiment| !present(experiment.name))
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: &[Experiment] = &[
        Experiment {
            name: "demo",
            about: "A demo.",
        },
        Experiment {
            name: "demo_more",
            about: "More of the demo.",
        },
        Experiment {
            name: "other",
            about: "Something else.",
        },
    ];

    fn on(names: &[&str]) -> Experiments {
        let mut experiments = Experiments::none(KNOWN);
        for name in names {
            assert!(experiments.set(name, true), "{name}");
        }
        experiments
    }

    #[test]
    fn the_known_list_is_well_formed() {
        for Experiment { name, about } in EXPERIMENTS {
            assert!(
                !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{name}"
            );
            assert!(
                !about.trim().is_empty() && !about.contains(['\n', '\r']),
                "{name}: {about:?}"
            );
        }
        let mut sorted: Vec<&str> = EXPERIMENTS.iter().map(|e| e.name).collect();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), EXPERIMENTS.len());
        assert_eq!(Experiments::default(), Experiments::none(EXPERIMENTS));
    }

    #[test]
    fn every_experiment_starts_off() {
        let experiments = Experiments::none(KNOWN);
        assert_eq!(experiments.known(), KNOWN);
        assert!(KNOWN.iter().all(|e| !experiments.is_on(e.name)));
    }

    #[test]
    fn set_turns_known_names_on_and_off() {
        let mut experiments = on(&["demo"]);
        assert!(experiments.is_on("demo"));
        assert!(!experiments.is_on("other"));
        assert!(experiments.set("demo", true));
        assert!(experiments.set("demo", false));
        assert!(!experiments.is_on("demo"));
        assert!(!experiments.set("gone", true));
        assert_eq!(experiments, Experiments::none(KNOWN));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "no experimental feature named gone")]
    fn asking_for_an_unknown_name_panics_in_debug() {
        let _ = Experiments::none(KNOWN).is_on("gone");
    }

    #[test]
    fn commands_belong_to_the_longest_matching_name() {
        let experiments = Experiments::none(KNOWN);
        assert_eq!(experiments.of_command("exp_demo"), Some("demo"));
        assert_eq!(experiments.of_command("exp_demo_run"), Some("demo"));
        assert_eq!(experiments.of_command("exp_demo_more"), Some("demo_more"));
        assert_eq!(
            experiments.of_command("exp_demo_more_run"),
            Some("demo_more")
        );
        assert_eq!(experiments.of_command("exp_other"), Some("other"));
        assert_eq!(experiments.of_command("exp_demonic"), None);
        assert_eq!(experiments.of_command("exp_gone"), None);
        assert_eq!(experiments.of_command("demo"), None);
        assert_eq!(experiments.of_command("exp_"), None);
    }

    const AB: &[Experiment] = &[
        Experiment {
            name: "a",
            about: "about a",
        },
        Experiment {
            name: "b",
            about: "about b",
        },
    ];

    fn synced(source: Option<&str>) -> Synced {
        sync(source, AB).unwrap_or_else(|| panic!("no change to {source:?}"))
    }

    #[test]
    fn without_a_file_the_text_is_the_table() {
        assert_eq!(
            synced(None),
            Synced {
                text: "[experimental]\n# about a\na = false\n# about b\nb = false\n".into(),
                added: vec!["a", "b"],
                removed: Vec::new(),
            }
        );
        assert_eq!(
            sync(None, &[]).map(|synced| synced.text),
            Some("[experimental]\n".into())
        );
    }

    #[test]
    fn a_file_without_the_table_gets_it_at_the_end() {
        let table = "[experimental]\n# about a\na = false\n# about b\nb = false\n";
        let source = "# mine\nfont-size = 20 # big\n\n[colors]\ncursor = \"#ff0000\"\n";
        assert_eq!(synced(Some(source)).text, format!("{source}\n{table}"));
        assert_eq!(synced(Some("x = 1")).text, format!("x = 1\n\n{table}"));
        assert_eq!(synced(Some("x = 1\n\n")).text, format!("x = 1\n\n{table}"));
        assert_eq!(synced(Some("")).text, table);
        assert_eq!(synced(Some("\n")).text, format!("\n{table}"));
    }

    #[test]
    fn missing_names_are_added_after_the_present_ones() {
        let source =
            "x = 1\n\n[experimental]\n# mine\na = true # on\n\n[colors]\ncursor = \"#ff0000\"\n";
        assert_eq!(
            synced(Some(source)),
            Synced {
                text: "x = 1\n\n[experimental]\n# mine\na = true # on\n# about b\nb = false\n\n[colors]\ncursor = \"#ff0000\"\n".into(),
                added: vec!["b"],
                removed: Vec::new(),
            }
        );
        assert_eq!(
            synced(Some("[experimental]\n")).text,
            "[experimental]\n# about a\na = false\n# about b\nb = false\n"
        );
    }

    #[test]
    fn dotted_and_inline_tables_keep_their_form() {
        assert_eq!(
            synced(Some("x = 1\nexperimental.a = true\n")).text,
            "x = 1\nexperimental.a = true\n# about b\nexperimental.b = false\n"
        );
        assert_eq!(
            synced(Some("experimental = {a=true}\n")).text,
            "experimental = {a=true, b = false}\n"
        );
        assert_eq!(
            synced(Some("experimental = {}\n")).text,
            "experimental = { a = false, b = false }\n"
        );
        assert_eq!(
            synced(Some("experimental = { a = true }\nx = 1\n")).text,
            "experimental = { a = true, b = false }\nx = 1\n"
        );
    }

    #[test]
    fn nothing_changes_when_every_name_is_there() {
        for source in [
            "[experimental]\na = true\nb = false\n",
            "experimental.b = true\nexperimental.a = false\n",
            "experimental = { b = false, a = false, z = true }\n",
        ] {
            assert_eq!(sync(Some(source), AB), None, "{source}");
        }
        assert_eq!(sync(Some("x = "), AB), None);
    }

    #[test]
    fn gone_names_set_to_false_are_dropped_with_their_comment() {
        let source =
            "[experimental]\n# about z\nz = false\na = false\n# about y\ny = true\nb = true\n";
        assert_eq!(
            synced(Some(source)),
            Synced {
                text: "[experimental]\na = false\n# about y\ny = true\nb = true\n".into(),
                added: Vec::new(),
                removed: vec!["z".into()],
            }
        );
        assert_eq!(
            synced(Some("experimental = { z = false, a = true }\n")).text,
            "experimental = { a = true, b = false }\n"
        );
    }

    #[test]
    fn results_parse_to_the_same_settings_with_the_added_names_off() {
        use crate::config::{Config, UserConfig};
        let file = Path::new("/c/glyph/config.toml");
        for source in [
            None,
            Some(""),
            Some("font-size = 20\n"),
            Some("[experimental]\na = true\n"),
            Some("[experimental]\nb = true\nz = false\n"),
            Some("experimental.a = true\n[colors]\ncursor = \"#ff0000\"\n"),
            Some("experimental = { b = true, z = true }\n"),
        ] {
            let before = UserConfig::parse_known(source.unwrap_or(""), file, AB)
                .unwrap_or_else(|e| panic!("{e}"))
                .0;
            let text = synced(source).text;
            let after = UserConfig::parse_known(&text, file, AB)
                .unwrap_or_else(|e| panic!("{text}: {e}"))
                .0;
            let below = Config {
                experimental: Experiments::none(AB),
                ..Config::defaults()
            };
            assert_eq!(after.apply(&below), before.apply(&below), "{text}");
            assert_eq!(
                after.experimental.map(|table| table.0.len()),
                Some(2 + usize::from(text.contains("z = true"))),
                "{text}"
            );
            assert_eq!(sync(Some(&text), AB), None, "{text}");
        }
    }
}

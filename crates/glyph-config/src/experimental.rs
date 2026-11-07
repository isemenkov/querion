use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use toml::Spanned;

use crate::error::{ConfigError, Location, line_of};

/// The experimental features `[experimental]` can turn on. A name is
/// lower-case letters, digits and `_`; its commands are named
/// `exp_<name>` or `exp_<name>_<action>`.
pub const EXPERIMENTS: &[&str] = &["dashboard"];

/// What every experimental command's name starts with.
pub const EXPERIMENTAL_PREFIX: &str = "exp_";

/// The enabled experiments among a list of known ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Experiments {
    known: &'static [&'static str],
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
    pub const fn none(known: &'static [&'static str]) -> Self {
        Self {
            known,
            on: Vec::new(),
        }
    }

    #[must_use]
    pub const fn known(&self) -> &'static [&'static str] {
        self.known
    }

    /// # Panics
    ///
    /// In debug builds, when `name` is not a known experiment.
    #[must_use]
    pub fn is_on(&self, name: &str) -> bool {
        debug_assert!(
            self.known.contains(&name),
            "no experimental feature named {name}"
        );
        self.on.contains(&name)
    }

    /// Turns `name` on or off; false and nothing changes when it is not
    /// known.
    pub fn set(&mut self, name: &str, on: bool) -> bool {
        let Some(&known) = self.known.iter().find(|&&known| known == name) else {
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
            .copied()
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
    pub(crate) fn unknown(&self, known: &[&str], source: &str, file: &Path) -> Vec<ConfigError> {
        let file: Arc<Path> = Arc::from(file);
        let mut unknown: Vec<(usize, &str)> = self
            .0
            .iter()
            .filter(|(name, _)| !known.contains(&name.as_str()))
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

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: &[&str] = &["demo", "demo_more", "other"];

    fn on(names: &[&str]) -> Experiments {
        let mut experiments = Experiments::none(KNOWN);
        for name in names {
            assert!(experiments.set(name, true), "{name}");
        }
        experiments
    }

    #[test]
    fn the_known_list_is_well_formed() {
        for name in EXPERIMENTS {
            assert!(
                !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{name}"
            );
        }
        let mut sorted = EXPERIMENTS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), EXPERIMENTS.len());
        assert_eq!(Experiments::default(), Experiments::none(EXPERIMENTS));
    }

    #[test]
    fn every_experiment_starts_off() {
        let experiments = Experiments::none(KNOWN);
        assert_eq!(experiments.known(), KNOWN);
        assert!(KNOWN.iter().all(|name| !experiments.is_on(name)));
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
}

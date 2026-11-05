use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use toml::Spanned;

use crate::config::parse_toml;
use crate::error::{ConfigError, Location, line_of};

const DEFAULT: &str = include_str!("default_languages.toml");
const DEFAULT_FILE: &str = "built-in languages";

/// A `[[language]]` of `languages.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language {
    pub name: String,
    /// A built-in grammar's name.
    pub grammar: String,
    /// File name extensions without the dot, such as `rs` or `d.ts`.
    pub file_types: Vec<String>,
    /// Whole file names, such as `Cargo.lock`.
    pub file_names: Vec<String>,
}

/// The languages in effect, in file order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Languages {
    languages: Vec<Language>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    language: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Entry {
    name: Spanned<String>,
    grammar: Spanned<String>,
    #[serde(default)]
    file_types: Vec<String>,
    #[serde(default)]
    file_names: Vec<String>,
}

impl Languages {
    /// The built-in languages, one per compiled-in grammar.
    #[must_use]
    pub fn builtin() -> Self {
        Self::parse_with(DEFAULT, Path::new(DEFAULT_FILE), None).unwrap_or_default()
    }

    /// `grammars` are the built-in grammar names a language may use;
    /// `file` only labels the errors.
    ///
    /// # Errors
    ///
    /// A syntax error, unknown key or bad value alone, otherwise every
    /// unknown grammar and repeated name. The file is rejected whole.
    pub fn parse(source: &str, file: &Path, grammars: &[&str]) -> Result<Self, Vec<ConfigError>> {
        Self::parse_with(source, file, Some(grammars))
    }

    fn parse_with(
        source: &str,
        file: &Path,
        grammars: Option<&[&str]>,
    ) -> Result<Self, Vec<ConfigError>> {
        let parsed: File = parse_toml(source, file).map_err(|error| vec![error])?;
        let file: Arc<Path> = Arc::from(file);
        let locate = |offset: usize| Location {
            file: Arc::clone(&file),
            line: line_of(source, offset),
        };
        let mut errors = Vec::new();
        let mut languages: Vec<(Language, usize)> = Vec::new();
        for entry in parsed.language {
            let at = locate(entry.name.span().start);
            let name = entry.name.into_inner();
            if let Some((_, line)) = languages.iter().find(|(language, _)| language.name == name) {
                errors.push(ConfigError::at(
                    &at,
                    format!("language {name} is already on line {line}"),
                ));
                continue;
            }
            let grammar_at = locate(entry.grammar.span().start);
            let grammar = entry.grammar.into_inner();
            if let Some(known) = grammars
                && !known.contains(&grammar.as_str())
            {
                errors.push(ConfigError::at(
                    &grammar_at,
                    format!(
                        "{name}: no built-in grammar {grammar:?}, use one of {}",
                        known.join(", ")
                    ),
                ));
                continue;
            }
            languages.push((
                Language {
                    name,
                    grammar,
                    file_types: entry.file_types,
                    file_names: entry.file_names,
                },
                at.line,
            ));
        }
        if errors.is_empty() {
            Ok(Self {
                languages: languages
                    .into_iter()
                    .map(|(language, _)| language)
                    .collect(),
            })
        } else {
            Err(errors)
        }
    }

    /// `user`'s languages over these: one with a name already here
    /// replaces it in place, a new one comes after.
    #[must_use]
    pub fn merged(&self, user: &Self) -> Self {
        let mut languages = self.languages.clone();
        for language in &user.languages {
            match languages.iter_mut().find(|own| own.name == language.name) {
                Some(own) => own.clone_from(language),
                None => languages.push(language.clone()),
            }
        }
        Self { languages }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Language> {
        self.languages.iter()
    }

    /// The language of a file: the last one naming its file name, else
    /// the last one with a matching extension.
    #[must_use]
    pub fn language_for(&self, path: &Path) -> Option<&Language> {
        let name = path.file_name()?.to_str()?;
        let mut languages = self.languages.iter().rev();
        languages
            .clone()
            .find(|language| language.file_names.iter().any(|file| file == name))
            .or_else(|| {
                languages.find(|language| {
                    language
                        .file_types
                        .iter()
                        .any(|extension| has_extension(name, extension))
                })
            })
    }
}

fn has_extension(name: &str, extension: &str) -> bool {
    name.strip_suffix(extension)
        .and_then(|rest| rest.strip_suffix('.'))
        .is_some_and(|stem| !stem.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "/c/glyph/languages.toml";
    const GRAMMARS: [&str; 3] = ["json", "rust", "toml"];

    fn parse(source: &str) -> Result<Languages, Vec<String>> {
        Languages::parse(source, Path::new(FILE), &GRAMMARS)
            .map_err(|errors| errors.iter().map(ToString::to_string).collect())
    }

    fn grammar_of<'a>(languages: &'a Languages, path: &str) -> Option<&'a str> {
        languages
            .language_for(Path::new(path))
            .map(|language| language.grammar.as_str())
    }

    #[test]
    fn builtin_has_the_three_grammars() {
        let builtin = Languages::builtin();
        let names: Vec<&str> = builtin.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, GRAMMARS);
        assert_eq!(
            Languages::parse(DEFAULT, Path::new(DEFAULT_FILE), &GRAMMARS),
            Ok(builtin.clone())
        );
        assert_eq!(grammar_of(&builtin, "/a/main.rs"), Some("rust"));
        assert_eq!(grammar_of(&builtin, "Cargo.toml"), Some("toml"));
        assert_eq!(grammar_of(&builtin, "/a/Cargo.lock"), Some("toml"));
        assert_eq!(grammar_of(&builtin, "x.json"), Some("json"));
        assert_eq!(grammar_of(&builtin, "x.md"), None);
        assert_eq!(grammar_of(&builtin, "x.RS"), None);
        assert_eq!(grammar_of(&builtin, ".rs"), None);
        assert_eq!(grammar_of(&builtin, "rs"), None);
        assert_eq!(grammar_of(&builtin, "/"), None);
    }

    #[test]
    fn user_entries_replace_by_name_and_add() {
        let user = parse(
            "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\", \"rs.in\"]\n\n[[language]]\nname = \"jsonc\"\ngrammar = \"json\"\nfile-types = [\"jsonc\"]\nfile-names = [\".babelrc\"]\n",
        );
        let Ok(user) = user else {
            panic!("{user:?}");
        };
        let merged = Languages::builtin().merged(&user);
        let names: Vec<&str> = merged.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["json", "rust", "toml", "jsonc"]);
        assert_eq!(grammar_of(&merged, "a.rs.in"), Some("rust"));
        assert_eq!(grammar_of(&merged, "a.jsonc"), Some("json"));
        assert_eq!(grammar_of(&merged, "/h/.babelrc"), Some("json"));
    }

    #[test]
    fn later_entries_win_and_names_beat_extensions() {
        let languages = parse(
            "[[language]]\nname = \"a\"\ngrammar = \"json\"\nfile-types = [\"x\"]\n\n[[language]]\nname = \"b\"\ngrammar = \"toml\"\nfile-types = [\"x\"]\n\n[[language]]\nname = \"c\"\ngrammar = \"rust\"\nfile-names = [\"f.x\"]\n",
        );
        let Ok(languages) = languages else {
            panic!("{languages:?}");
        };
        assert_eq!(grammar_of(&languages, "a.x"), Some("toml"));
        assert_eq!(grammar_of(&languages, "f.x"), Some("rust"));
    }

    #[test]
    fn unknown_grammars_and_repeated_names_are_all_reported() {
        assert_eq!(
            parse(
                "[[language]]\nname = \"py\"\ngrammar = \"python\"\n\n[[language]]\nname = \"rust\"\ngrammar = \"rust\"\n\n[[language]]\nname = \"rust\"\ngrammar = \"rust\"\n"
            ),
            Err(vec![
                format!(
                    "{FILE}:3: py: no built-in grammar \"python\", use one of json, rust, toml"
                ),
                format!("{FILE}:10: language rust is already on line 6"),
            ])
        );
    }

    #[test]
    fn bad_values_and_keys_have_a_line() {
        assert_eq!(
            parse("[[language]]\nname = \"a\"\ngrammar = 3\n"),
            Err(vec![format!(
                "{FILE}:3: language.grammar: invalid type: integer `3`, expected a string"
            )])
        );
        assert_eq!(
            parse("[[language]]\nname = \"a\"\ngrammar = \"rust\"\nserver = \"x\"\n"),
            Err(vec![format!(
                "{FILE}:4: language: unknown field `server`, expected one of `name`, `grammar`, `file-types`, `file-names`"
            )])
        );
        assert_eq!(
            parse("[lang]\n"),
            Err(vec![format!(
                "{FILE}:1: unknown field `lang`, expected `language`"
            )])
        );
    }

    #[test]
    fn empty_file_has_no_languages() {
        assert_eq!(parse(""), Ok(Languages::default()));
        assert_eq!(
            Languages::builtin().merged(&Languages::default()),
            Languages::builtin()
        );
    }
}

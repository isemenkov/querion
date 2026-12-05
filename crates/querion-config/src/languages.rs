use std::path::Path;
use std::sync::Arc;

use std::fmt;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use toml::Spanned;

use crate::config::parse_toml;
use crate::error::{ConfigError, Location, line_of};

const DEFAULT: &str = include_str!("default_languages.toml");
const DEFAULT_FILE: &str = "built-in languages";

/// Opening and closing characters typing pairs, in file order.
pub type Pairs = Vec<(char, char)>;

/// The pairs of a language that names none.
pub const DEFAULT_PAIRS: [(char, char); 6] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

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
    /// `None` for the default pairs, empty when pairing is off.
    pub auto_pairs: Option<Pairs>,
    pub formatter: Option<Formatter>,
    /// Whether saving formats first; `None` takes the global setting.
    pub auto_format: Option<bool>,
    /// The color forms found in its text; `None` for the default ones.
    pub color_formats: Option<Vec<ColorFormat>>,
}

/// A form of color written in a file that gets a swatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum ColorFormat {
    /// `#rrggbb` and `#rrggbbaa`.
    Hex,
    /// `#rgb` and `#rgba`.
    HexShort,
    /// CSS color functions such as `rgb()` and `oklch()`.
    Functions,
    /// CSS named colors such as `rebeccapurple`.
    Names,
}

/// The color formats of a language that names none, and of files with no
/// language.
pub const DEFAULT_COLOR_FORMATS: [ColorFormat; 2] = [ColorFormat::Hex, ColorFormat::Functions];

const COLOR_FORMATS: [(&str, ColorFormat); 4] = [
    ("hex", ColorFormat::Hex),
    ("hex-short", ColorFormat::HexShort),
    ("functions", ColorFormat::Functions),
    ("names", ColorFormat::Names),
];

impl TryFrom<String> for ColorFormat {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        COLOR_FORMATS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, format)| *format)
            .ok_or_else(|| {
                format!("{text:?} is not a color format, use hex, hex-short, functions or names")
            })
    }
}

impl Language {
    /// The color formats in effect for the language.
    #[must_use]
    pub fn color_formats(&self) -> &[ColorFormat] {
        self.color_formats
            .as_deref()
            .unwrap_or(&DEFAULT_COLOR_FORMATS)
    }
}

/// A `formatter`: a program given the text on stdin that writes the
/// formatted text to stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatter {
    pub command: String,
    /// `%{path}` in one stands for the document's absolute path.
    pub args: Vec<String>,
}

/// The placeholder a formatter argument may hold.
pub const PATH_PLACEHOLDER: &str = "%{path}";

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
    auto_pairs: Option<Spanned<PairsEntry>>,
    formatter: Option<FormatterEntry>,
    auto_format: Option<bool>,
    color_formats: Option<Vec<ColorFormat>>,
}

#[derive(Debug, Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "a table such as { command = \"pg_format\", args = [] }"
)]
struct FormatterEntry {
    command: Spanned<String>,
    #[serde(default)]
    args: Vec<Spanned<String>>,
}

/// The formatter of language `name`, or what is wrong with it.
fn checked_formatter(
    name: &str,
    entry: FormatterEntry,
    locate: &impl Fn(usize) -> Location,
) -> Result<Formatter, Vec<ConfigError>> {
    let command_at = locate(entry.command.span().start);
    let command = entry.command.into_inner();
    if command.trim().is_empty() {
        return Err(vec![ConfigError::at(
            &command_at,
            format!("{name}: the formatter command is empty"),
        )]);
    }
    let mut errors = Vec::new();
    let mut args = Vec::new();
    for arg in entry.args {
        let at = locate(arg.span().start);
        let arg = arg.into_inner();
        if let Some(unknown) = unknown_placeholder(&arg) {
            errors.push(ConfigError::at(
                &at,
                format!("{name}: unknown placeholder {unknown} in a formatter argument, use {PATH_PLACEHOLDER}"),
            ));
        }
        args.push(arg);
    }
    if errors.is_empty() {
        Ok(Formatter { command, args })
    } else {
        Err(errors)
    }
}

/// The first `%{…}` in `arg` that is not `%{path}`, or an unclosed `%{`.
fn unknown_placeholder(arg: &str) -> Option<String> {
    let mut rest = arg;
    while let Some(start) = rest.find("%{") {
        let after = &rest[start..];
        let Some(end) = after.find('}') else {
            return Some(after.to_owned());
        };
        let placeholder = &after[..=end];
        if placeholder != PATH_PLACEHOLDER {
            return Some(placeholder.to_owned());
        }
        rest = &after[placeholder.len()..];
    }
    None
}

#[derive(Debug)]
enum PairsEntry {
    Off,
    Table(Vec<(Spanned<String>, Spanned<String>)>),
}

impl<'de> Deserialize<'de> for PairsEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(PairsVisitor)
    }
}

struct PairsVisitor;

impl<'de> Visitor<'de> for PairsVisitor {
    type Value = PairsEntry;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("false or a table of pairs")
    }

    fn visit_bool<E: serde::de::Error>(self, on: bool) -> Result<PairsEntry, E> {
        if on {
            Err(E::custom(
                "true is the default, use false or a table of pairs such as { \"<\" = \">\" }",
            ))
        } else {
            Ok(PairsEntry::Off)
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<PairsEntry, A::Error> {
        let mut pairs = Vec::new();
        while let Some(pair) = map.next_entry::<Spanned<String>, Spanned<String>>()? {
            pairs.push(pair);
        }
        pairs.sort_by_key(|(open, _)| open.span().start);
        Ok(PairsEntry::Table(pairs))
    }
}

/// The pairs of language `name`, or every character that is not one.
fn checked_pairs(
    name: &str,
    pairs: Spanned<PairsEntry>,
    locate: &impl Fn(usize) -> Location,
) -> Result<Pairs, Vec<ConfigError>> {
    let at = locate(pairs.span().start);
    let table = match pairs.into_inner() {
        PairsEntry::Off => return Ok(Vec::new()),
        PairsEntry::Table(table) if table.is_empty() => {
            return Err(vec![ConfigError::at(
                &at,
                format!("{name}: auto-pairs is empty, use false to turn it off"),
            )]);
        }
        PairsEntry::Table(table) => table,
    };
    let mut pairs = Vec::new();
    let mut errors = Vec::new();
    for (open, close) in table {
        let checked = [("opening", &open), ("closing", &close)].map(|(role, text)| {
            one_char(text.get_ref()).ok_or_else(|| {
                ConfigError::at(
                    &locate(text.span().start),
                    format!(
                        "{name}: the {role} character {:?} of a pair is not one character",
                        text.get_ref()
                    ),
                )
            })
        });
        match checked {
            [Ok(open), Ok(close)] => pairs.push((open, close)),
            checked => errors.extend(checked.into_iter().filter_map(Result::err)),
        }
    }
    if errors.is_empty() {
        Ok(pairs)
    } else {
        Err(errors)
    }
}

fn one_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

impl Languages {
    /// The built-in languages: every compiled-in grammar has one or more.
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
    /// unknown grammar, repeated name and bad formatter or pairs. The file
    /// is rejected whole.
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
            let formatter = match entry
                .formatter
                .map(|formatter| checked_formatter(&name, formatter, &locate))
                .transpose()
            {
                Ok(formatter) => formatter,
                Err(found) => {
                    errors.extend(found);
                    continue;
                }
            };
            let auto_pairs = match entry
                .auto_pairs
                .map(|pairs| checked_pairs(&name, pairs, &locate))
                .transpose()
            {
                Ok(pairs) => pairs,
                Err(found) => {
                    errors.extend(found);
                    continue;
                }
            };
            languages.push((
                Language {
                    name,
                    grammar,
                    file_types: entry.file_types,
                    file_names: entry.file_names,
                    auto_pairs,
                    formatter,
                    auto_format: entry.auto_format,
                    color_formats: entry.color_formats,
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

    const FILE: &str = "/c/querion/languages.toml";
    const GRAMMARS: [&str; 3] = ["json", "sql", "toml"];

    fn parse(source: &str) -> Result<Languages, Vec<String>> {
        Languages::parse(source, Path::new(FILE), &GRAMMARS)
            .map_err(|errors| errors.iter().map(ToString::to_string).collect())
    }

    fn grammar_of<'a>(languages: &'a Languages, path: &str) -> Option<&'a str> {
        languages
            .language_for(Path::new(path))
            .map(|language| language.grammar.as_str())
    }

    fn language<'a>(languages: &'a Languages, name: &str) -> Option<&'a Language> {
        languages.iter().find(|language| language.name == name)
    }

    #[test]
    fn builtin_has_a_language_for_every_grammar() {
        let builtin = Languages::builtin();
        let names: Vec<&str> = builtin.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["json", "sql", "toml"]);
        let mut grammars: Vec<&str> = builtin.iter().map(|l| l.grammar.as_str()).collect();
        grammars.sort_unstable();
        grammars.dedup();
        assert_eq!(grammars, GRAMMARS);
        assert_eq!(
            Languages::parse(DEFAULT, Path::new(DEFAULT_FILE), &GRAMMARS),
            Ok(builtin.clone())
        );
        assert_eq!(grammar_of(&builtin, "Cargo.toml"), Some("toml"));
        assert_eq!(grammar_of(&builtin, "/a/Cargo.lock"), Some("toml"));
        assert_eq!(grammar_of(&builtin, "x.json"), Some("json"));
        assert_eq!(grammar_of(&builtin, "/a/main.rs"), None);
        assert_eq!(grammar_of(&builtin, "x.SQL"), None);
        assert_eq!(grammar_of(&builtin, ".sql"), None);
        assert_eq!(grammar_of(&builtin, "sql"), None);
        assert_eq!(grammar_of(&builtin, "/"), None);
        for path in [
            "schema.sql",
            "dump.psql",
            "dump.mysql",
            "init.pgsql",
            "tables.ddl",
            "rows.dml",
        ] {
            assert_eq!(grammar_of(&builtin, path), Some("sql"), "{path}");
        }
    }

    #[test]
    fn user_entries_replace_by_name_and_add() {
        let user = parse(
            "[[language]]\nname = \"sql\"\ngrammar = \"sql\"\nfile-types = [\"sql\", \"sql.in\"]\n\n[[language]]\nname = \"jsonc\"\ngrammar = \"json\"\nfile-types = [\"jsonc\"]\nfile-names = [\".babelrc\"]\n",
        );
        let Ok(user) = user else {
            panic!("{user:?}");
        };
        let merged = Languages::builtin().merged(&user);
        let names: Vec<&str> = merged.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["json", "sql", "toml", "jsonc"]);
        assert_eq!(grammar_of(&merged, "a.sql.in"), Some("sql"));
        assert_eq!(grammar_of(&merged, "a.psql"), None);
        assert_eq!(grammar_of(&merged, "a.jsonc"), Some("json"));
        assert_eq!(grammar_of(&merged, "/h/.babelrc"), Some("json"));
    }

    #[test]
    fn later_entries_win_and_names_beat_extensions() {
        let languages = parse(
            "[[language]]\nname = \"a\"\ngrammar = \"json\"\nfile-types = [\"x\"]\n\n[[language]]\nname = \"b\"\ngrammar = \"toml\"\nfile-types = [\"x\"]\n\n[[language]]\nname = \"c\"\ngrammar = \"sql\"\nfile-names = [\"f.x\"]\n",
        );
        let Ok(languages) = languages else {
            panic!("{languages:?}");
        };
        assert_eq!(grammar_of(&languages, "a.x"), Some("toml"));
        assert_eq!(grammar_of(&languages, "f.x"), Some("sql"));
    }

    #[test]
    fn unknown_grammars_and_repeated_names_are_all_reported() {
        assert_eq!(
            parse(
                "[[language]]\nname = \"py\"\ngrammar = \"cobol\"\n\n[[language]]\nname = \"sql\"\ngrammar = \"sql\"\n\n[[language]]\nname = \"sql\"\ngrammar = \"sql\"\n"
            ),
            Err(vec![
                format!("{FILE}:3: py: no built-in grammar \"cobol\", use one of json, sql, toml"),
                format!("{FILE}:10: language sql is already on line 6"),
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
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"sql\"\nlanguage-server = { command = \"sqls\" }\n"
            ),
            Err(vec![format!(
                "{FILE}:4: language: unknown field `language-server`, expected one of `name`, `grammar`, `file-types`, `file-names`, `auto-pairs`, `formatter`, `auto-format`, `color-formats`"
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
    fn formatters_take_a_command_and_args() {
        let languages = parse(
            "[[language]]\nname = \"a\"\ngrammar = \"sql\"\nformatter = { command = \"prettier\", args = [\"--stdin-filepath\", \"%{path}\"] }\nauto-format = true\n\n[[language]]\nname = \"b\"\ngrammar = \"sql\"\nformatter = { command = \"rustfmt\" }\nauto-format = false\n\n[[language]]\nname = \"c\"\ngrammar = \"sql\"\n",
        );
        let Ok(languages) = languages else {
            panic!("{languages:?}");
        };
        let a = language(&languages, "a");
        assert_eq!(
            a.and_then(|a| a.formatter.clone()),
            Some(Formatter {
                command: "prettier".to_owned(),
                args: vec!["--stdin-filepath".to_owned(), "%{path}".to_owned()],
            })
        );
        assert_eq!(a.and_then(|a| a.auto_format), Some(true));
        let b = language(&languages, "b");
        assert_eq!(
            b.and_then(|b| b.formatter.clone()),
            Some(Formatter {
                command: "rustfmt".to_owned(),
                args: Vec::new(),
            })
        );
        assert_eq!(b.and_then(|b| b.auto_format), Some(false));
        let c = language(&languages, "c");
        assert_eq!(
            c.map(|c| (c.formatter.is_none(), c.auto_format)),
            Some((true, None))
        );
    }

    #[test]
    fn bad_formatters_have_a_line() {
        let entry = |formatter: &str| {
            parse(&format!(
                "[[language]]\nname = \"a\"\ngrammar = \"sql\"\nformatter = {formatter}\n"
            ))
        };
        assert_eq!(
            entry("{ command = \" \" }"),
            Err(vec![format!("{FILE}:4: a: the formatter command is empty")])
        );
        assert_eq!(
            entry("{ command = \"f\", args = [\"%{file}\", \"x%{path}%{dir}\", \"%{path\"] }"),
            Err(vec![
                format!(
                    "{FILE}:4: a: unknown placeholder %{{file}} in a formatter argument, use %{{path}}"
                ),
                format!(
                    "{FILE}:4: a: unknown placeholder %{{dir}} in a formatter argument, use %{{path}}"
                ),
                format!(
                    "{FILE}:4: a: unknown placeholder %{{path in a formatter argument, use %{{path}}"
                ),
            ])
        );
        assert_eq!(
            entry("\"rustfmt\""),
            Err(vec![format!(
                "{FILE}:4: language.formatter: invalid type: string \"rustfmt\", expected a table such as {{ command = \"pg_format\", args = [] }}"
            )])
        );
        assert_eq!(
            parse("[[language]]\nname = \"a\"\ngrammar = \"sql\"\nauto-format = \"yes\"\n"),
            Err(vec![format!(
                "{FILE}:4: language.auto-format: invalid type: string \"yes\", expected a boolean"
            )])
        );
    }

    #[test]
    fn a_user_entry_replaces_the_formatter_and_auto_format() {
        let user = parse(
            "[[language]]\nname = \"sql\"\ngrammar = \"sql\"\nfile-types = [\"sql\"]\nformatter = { command = \"pg_format\", args = [\"-s\", \"2\"] }\nauto-format = true\n",
        );
        let Ok(user) = user else {
            panic!("{user:?}");
        };
        let builtin = Languages::builtin();
        assert_eq!(language(&builtin, "sql").and_then(|s| s.auto_format), None);
        let merged = builtin.merged(&user);
        let sql = language(&merged, "sql");
        assert_eq!(sql.and_then(|s| s.auto_format), Some(true));
        assert_eq!(
            sql.and_then(|s| s.formatter.as_ref()).map(|f| f.args.len()),
            Some(2)
        );
    }

    fn pairs_of(languages: &Languages, name: &str) -> Option<Pairs> {
        languages
            .iter()
            .find(|language| language.name == name)
            .and_then(|language| language.auto_pairs.clone())
    }

    #[test]
    fn builtin_languages_take_the_default_pairs() {
        let builtin = Languages::builtin();
        for name in GRAMMARS {
            assert_eq!(pairs_of(&builtin, name), None, "{name}");
        }
        assert!(DEFAULT_PAIRS.contains(&('\'', '\'')));
    }

    #[test]
    fn auto_pairs_is_false_or_a_table_in_file_order() {
        let languages = parse(
            "[[language]]\nname = \"a\"\ngrammar = \"sql\"\nauto-pairs = false\n\n[[language]]\nname = \"b\"\ngrammar = \"sql\"\nauto-pairs = { \"<\" = \">\", \"(\" = \")\", \"é\" = \"ü\" }\n",
        );
        let Ok(languages) = languages else {
            panic!("{languages:?}");
        };
        assert_eq!(pairs_of(&languages, "a"), Some(Vec::new()));
        assert_eq!(
            pairs_of(&languages, "b"),
            Some(vec![('<', '>'), ('(', ')'), ('é', 'ü')])
        );
    }

    #[test]
    fn bad_auto_pairs_have_a_line() {
        let head = "[[language]]\nname = \"a\"\ngrammar = \"sql\"\n";
        assert_eq!(
            parse(&format!("{head}auto-pairs = true\n")),
            Err(vec![format!(
                "{FILE}:4: language.auto-pairs: true is the default, use false or a table of pairs such as {{ \"<\" = \">\" }}"
            )])
        );
        assert_eq!(
            parse(&format!("{head}auto-pairs = \"()\"\n")),
            Err(vec![format!(
                "{FILE}:4: language.auto-pairs: invalid type: string \"()\", expected false or a table of pairs"
            )])
        );
        assert_eq!(
            parse(&format!("{head}auto-pairs = {{}}\n")),
            Err(vec![format!(
                "{FILE}:4: a: auto-pairs is empty, use false to turn it off"
            )])
        );
        assert_eq!(
            parse(&format!(
                "{head}[language.auto-pairs]\n\"(\" = \")\"\n\"/*\" = \"*/\"\n\"<\" = \"\"\n"
            )),
            Err(vec![
                format!("{FILE}:6: a: the opening character \"/*\" of a pair is not one character"),
                format!("{FILE}:6: a: the closing character \"*/\" of a pair is not one character"),
                format!("{FILE}:7: a: the closing character \"\" of a pair is not one character"),
            ])
        );
        assert!(
            parse(&format!(
                "{head}auto-pairs = {{ \"(\" = \")\", \"(\" = \"]\" }}\n"
            ))
            .is_err()
        );
        assert_eq!(
            parse(&format!("{head}auto-pairs = {{ \"(\" = 1 }}\n")),
            Err(vec![format!(
                "{FILE}:4: language.auto-pairs.(: invalid type: integer `1`, expected a string"
            )])
        );
    }

    #[test]
    fn color_formats_take_each_word_and_default_to_hex_and_functions() {
        for (word, format) in COLOR_FORMATS {
            let languages = parse(&format!(
                "[[language]]\nname = \"a\"\ngrammar = \"sql\"\ncolor-formats = [\"{word}\"]\n"
            ));
            assert_eq!(
                languages.map(|l| l.iter().next().map(|a| a.color_formats().to_vec())),
                Ok(Some(vec![format])),
                "{word}"
            );
        }
        let languages = parse(
            "[[language]]\nname = \"a\"\ngrammar = \"sql\"\n\n[[language]]\nname = \"b\"\ngrammar = \"sql\"\ncolor-formats = []\n",
        )
        .unwrap_or_default();
        let formats: Vec<&[ColorFormat]> = languages.iter().map(Language::color_formats).collect();
        assert_eq!(formats, [&DEFAULT_COLOR_FORMATS[..], &[]]);
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"sql\"\ncolor-formats = [\"hex\", \"rgb\"]\n"
            ),
            Err(vec![format!(
                "{FILE}:4: language.color-formats: \"rgb\" is not a color format, use hex, hex-short, functions or names"
            )])
        );
    }

    #[test]
    fn builtin_languages_find_the_default_color_forms() {
        let builtin = Languages::builtin();
        for name in GRAMMARS {
            assert_eq!(
                language(&builtin, name).map(|language| language.color_formats().to_vec()),
                Some(DEFAULT_COLOR_FORMATS.to_vec()),
                "{name}"
            );
        }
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

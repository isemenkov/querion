use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use std::fmt;

use semver::{Version, VersionReq};
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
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
    /// File names that mark a project root, such as `Cargo.toml`.
    pub roots: Vec<String>,
    /// In priority order: for a feature answered by one server, the
    /// first that answers it.
    pub language_servers: Vec<LanguageServer>,
    /// `None` for the default pairs, empty when pairing is off.
    pub auto_pairs: Option<Pairs>,
    /// Formats instead of the language server.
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

/// A `[language.language-server]`, or one of `[[language.language-server]]`:
/// a program Querion starts for the language's documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageServer {
    /// A program name looked up in `PATH`, or a path.
    pub command: String,
    pub args: Vec<String>,
    /// Sent as `initializationOptions`.
    pub initialization_options: Option<Value>,
    /// The features it is used for; `None` for every one.
    pub features: Option<Vec<ServerFeature>>,
    /// The features it is not used for.
    pub except_features: Vec<ServerFeature>,
    /// It runs only where each of these packages is installed in a
    /// version matching its requirement.
    pub when_package: Vec<PackageVersion>,
    /// It does not run where one of these packages is installed in a
    /// version matching its requirement.
    pub unless_package: Vec<PackageVersion>,
    /// File names that mark its project root in place of its language's;
    /// `None` for the language's root.
    pub roots: Option<Vec<String>>,
    /// Whether it runs only where one of its markers is found: its
    /// `roots`, else the language's.
    pub roots_required: bool,
}

impl LanguageServer {
    /// A server for every feature, wherever its language is.
    #[must_use]
    pub const fn new(command: String, args: Vec<String>) -> Self {
        Self {
            command,
            args,
            initialization_options: None,
            features: None,
            except_features: Vec::new(),
            when_package: Vec::new(),
            unless_package: Vec::new(),
            roots: None,
            roots_required: false,
        }
    }

    /// The file names that mark its root: its own, else the language's
    /// when it requires one; `None` for the language's root.
    #[must_use]
    pub fn markers<'a>(&'a self, language: &'a Language) -> Option<&'a Vec<String>> {
        self.roots
            .as_ref()
            .or_else(|| self.roots_required.then_some(&language.roots))
    }

    /// Whether the documents of its language ask it for `feature`.
    #[must_use]
    pub fn uses(&self, feature: ServerFeature) -> bool {
        self.features
            .as_ref()
            .is_none_or(|features| features.contains(&feature))
            && !self.except_features.contains(&feature)
    }

    /// Whether it runs for a document, given the installed version of a
    /// package there, `None` when it is not installed.
    #[must_use]
    pub fn applies(&self, installed: impl Fn(&str) -> Option<Version>) -> bool {
        let matches = |package: &PackageVersion| {
            installed(&package.name).is_some_and(|version| package.matches(&version))
        };
        self.when_package.iter().all(matches) && !self.unless_package.iter().any(matches)
    }

    /// Whether it names a package condition, which needs the installed
    /// versions to decide.
    #[must_use]
    pub fn has_package_conditions(&self) -> bool {
        !self.when_package.is_empty() || !self.unless_package.is_empty()
    }
}

/// A package and the versions a condition takes, such as `vue = "<2.7"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageVersion {
    pub name: String,
    pub requirement: VersionReq,
}

impl PackageVersion {
    /// Whether `version` matches, a pre-release as its release.
    #[must_use]
    pub fn matches(&self, version: &Version) -> bool {
        let mut release = version.clone();
        release.pre = semver::Prerelease::EMPTY;
        self.requirement.matches(&release)
    }
}

/// A feature a language server entry may be limited to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum ServerFeature {
    Diagnostics,
    Completion,
    Hover,
    SignatureHelp,
    GotoDefinition,
    GotoDeclaration,
    GotoTypeDefinition,
    GotoImplementation,
    References,
    Rename,
    CodeAction,
    Format,
    DocumentSymbols,
    WorkspaceSymbols,
    DocumentColors,
}

/// Every feature by its name in `languages.toml`.
pub const SERVER_FEATURES: [(&str, ServerFeature); 15] = [
    ("diagnostics", ServerFeature::Diagnostics),
    ("completion", ServerFeature::Completion),
    ("hover", ServerFeature::Hover),
    ("signature-help", ServerFeature::SignatureHelp),
    ("goto-definition", ServerFeature::GotoDefinition),
    ("goto-declaration", ServerFeature::GotoDeclaration),
    ("goto-type-definition", ServerFeature::GotoTypeDefinition),
    ("goto-implementation", ServerFeature::GotoImplementation),
    ("references", ServerFeature::References),
    ("rename", ServerFeature::Rename),
    ("code-action", ServerFeature::CodeAction),
    ("format", ServerFeature::Format),
    ("document-symbols", ServerFeature::DocumentSymbols),
    ("workspace-symbols", ServerFeature::WorkspaceSymbols),
    ("document-colors", ServerFeature::DocumentColors),
];

impl TryFrom<String> for ServerFeature {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        SERVER_FEATURES
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, feature)| *feature)
            .ok_or_else(|| {
                let names: Vec<&str> = SERVER_FEATURES.iter().map(|(name, _)| *name).collect();
                format!("{text:?} is not a feature, use one of {}", names.join(", "))
            })
    }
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
    #[serde(default)]
    roots: Vec<String>,
    language_server: Option<ServerEntries>,
    auto_pairs: Option<Spanned<PairsEntry>>,
    formatter: Option<FormatterEntry>,
    auto_format: Option<bool>,
    color_formats: Option<Vec<ColorFormat>>,
}

#[derive(Debug, Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "a table such as { command = \"rustfmt\", args = [] }"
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ServerEntry {
    command: Spanned<String>,
    #[serde(default)]
    args: Vec<String>,
    initialization_options: Option<Options>,
    features: Option<Spanned<Vec<ServerFeature>>>,
    #[serde(default)]
    except_features: Vec<ServerFeature>,
    #[serde(default)]
    when_package: BTreeMap<String, Spanned<String>>,
    #[serde(default)]
    unless_package: BTreeMap<String, Spanned<String>>,
    roots: Option<Vec<String>>,
    #[serde(default)]
    roots_required: bool,
}

/// `[language.language-server]` or `[[language.language-server]]`.
#[derive(Debug)]
struct ServerEntries(Vec<ServerEntry>);

impl<'de> Deserialize<'de> for ServerEntries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ServerEntriesVisitor)
    }
}

struct ServerEntriesVisitor;

impl<'de> Visitor<'de> for ServerEntriesVisitor {
    type Value = ServerEntries;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a table or an array of tables such as { command = \"clangd\" }")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<ServerEntries, A::Error> {
        ServerEntry::deserialize(MapAccessDeserializer::new(map))
            .map(|one| ServerEntries(vec![one]))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<ServerEntries, A::Error> {
        Vec::<ServerEntry>::deserialize(SeqAccessDeserializer::new(seq)).map(ServerEntries)
    }
}

/// The server of entry `entry` of language `name`, or what is wrong with
/// it.
fn checked_server(
    name: &str,
    entry: ServerEntry,
    locate: &impl Fn(usize) -> Location,
) -> Result<LanguageServer, Vec<ConfigError>> {
    let command_at = locate(entry.command.span().start);
    let command = entry.command.into_inner();
    if command.trim().is_empty() {
        return Err(vec![ConfigError::at(
            &command_at,
            format!("{name}: the language server command is empty"),
        )]);
    }
    let mut errors = Vec::new();
    let features = entry.features.map(|features| {
        let at = locate(features.span().start);
        let features = features.into_inner();
        if !entry.except_features.is_empty() {
            errors.push(ConfigError::at(
                &at,
                format!("{name}: {command} takes features or except-features, not both"),
            ));
        }
        features
    });
    let mut packages = |table: BTreeMap<String, Spanned<String>>| {
        table
            .into_iter()
            .filter_map(|(package, requirement)| {
                let at = locate(requirement.span().start);
                let text = requirement.into_inner();
                match VersionReq::parse(&text) {
                    Ok(requirement) => Some(PackageVersion {
                        name: package,
                        requirement,
                    }),
                    Err(err) => {
                        errors.push(ConfigError::at(
                            &at,
                            format!(
                                "{name}: {text:?} is not a version requirement of {package}: {err}"
                            ),
                        ));
                        None
                    }
                }
            })
            .collect::<Vec<_>>()
    };
    let when_package = packages(entry.when_package);
    let unless_package = packages(entry.unless_package);
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(LanguageServer {
        command,
        args: entry.args,
        initialization_options: entry.initialization_options.map(|o| o.0),
        features,
        except_features: entry.except_features,
        when_package,
        unless_package,
        roots: entry.roots,
        roots_required: entry.roots_required,
    })
}

/// Any TOML table, as JSON; a date or time in it has no JSON form.
#[derive(Debug)]
struct Options(Value);

const DATETIME_KEY: &str = "$__toml_private_datetime";

impl<'de> Deserialize<'de> for Options {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if has_datetime(&value) {
            return Err(D::Error::custom(
                "a date or time cannot be sent to a language server",
            ));
        }
        Ok(Self(value))
    }
}

fn has_datetime(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key(DATETIME_KEY) || map.values().any(has_datetime),
        Value::Array(items) => items.iter().any(has_datetime),
        _ => false,
    }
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
    /// unknown grammar, repeated name and empty server command. The file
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
            let mut language_servers = Vec::new();
            let mut bad = false;
            for server in entry.language_server.map_or_default(|servers| servers.0) {
                match checked_server(&name, server, &locate) {
                    Ok(server) => language_servers.push(server),
                    Err(found) => {
                        errors.extend(found);
                        bad = true;
                    }
                }
            }
            if bad {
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
                    roots: entry.roots,
                    language_servers,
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

    /// The language named `name`, to change.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Language> {
        self.languages
            .iter_mut()
            .find(|language| language.name == name)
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
    const GRAMMARS: [&str; 16] = [
        "css",
        "go",
        "html",
        "javascript",
        "json",
        "lua",
        "markdown",
        "php",
        "python",
        "rust",
        "scss",
        "sql",
        "toml",
        "tsx",
        "typescript",
        "vue",
    ];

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
    fn builtin_has_a_language_for_every_grammar() {
        let builtin = Languages::builtin();
        let names: Vec<&str> = builtin.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "css",
                "go",
                "html",
                "javascript",
                "javascriptreact",
                "json",
                "lua",
                "markdown",
                "php",
                "python",
                "rust",
                "scss",
                "sql",
                "toml",
                "typescript",
                "typescriptreact",
                "vue",
            ]
        );
        let mut grammars: Vec<&str> = builtin.iter().map(|l| l.grammar.as_str()).collect();
        grammars.sort_unstable();
        grammars.dedup();
        assert_eq!(grammars, GRAMMARS);
        assert_eq!(
            Languages::parse(DEFAULT, Path::new(DEFAULT_FILE), &GRAMMARS),
            Ok(builtin.clone())
        );
        assert_eq!(grammar_of(&builtin, "/a/main.rs"), Some("rust"));
        assert_eq!(grammar_of(&builtin, "Cargo.toml"), Some("toml"));
        assert_eq!(grammar_of(&builtin, "/a/Cargo.lock"), Some("toml"));
        assert_eq!(grammar_of(&builtin, "x.json"), Some("json"));
        assert_eq!(grammar_of(&builtin, "x.md"), Some("markdown"));
        assert_eq!(grammar_of(&builtin, "x.markdown"), Some("markdown"));
        assert_eq!(grammar_of(&builtin, "x.mdx"), None);
        assert_eq!(grammar_of(&builtin, "x.RS"), None);
        assert_eq!(grammar_of(&builtin, ".rs"), None);
        assert_eq!(grammar_of(&builtin, "rs"), None);
        assert_eq!(grammar_of(&builtin, "/"), None);
        let name_of = |path: &str| {
            builtin
                .language_for(Path::new(path))
                .map(|language| language.name.as_str())
        };
        for (path, name) in [
            ("main.go", "go"),
            ("a.py", "python"),
            ("a.pyi", "python"),
            ("init.lua", "lua"),
            ("index.php", "php"),
            ("view.phtml", "php"),
            ("a.js", "javascript"),
            ("a.mjs", "javascript"),
            ("a.cjs", "javascript"),
            ("a.jsx", "javascriptreact"),
            ("a.ts", "typescript"),
            ("a.d.ts", "typescript"),
            ("a.mts", "typescript"),
            ("a.cts", "typescript"),
            ("a.tsx", "typescriptreact"),
            ("index.html", "html"),
            ("old.htm", "html"),
            ("site.css", "css"),
            ("site.scss", "scss"),
            ("schema.sql", "sql"),
            ("dump.psql", "sql"),
            ("dump.mysql", "sql"),
            ("init.pgsql", "sql"),
            ("tables.ddl", "sql"),
            ("rows.dml", "sql"),
            ("App.vue", "vue"),
        ] {
            assert_eq!(name_of(path), Some(name), "{path}");
        }
        let server = |name: &str| {
            builtin
                .iter()
                .find(|language| language.name == name)
                .and_then(|language| language.language_servers.first().cloned())
        };
        assert_eq!(server("javascript"), server("typescriptreact"));
        assert_eq!(server("javascriptreact"), server("typescript"));
        assert_eq!(server("css"), server("scss"));
        assert!(server("html").is_some_and(|server| server.initialization_options.is_some()));
    }

    #[test]
    fn builtin_vue_runs_vetur_before_2_7_and_volar_with_the_shared_typescript_server() {
        let builtin = Languages::builtin();
        let server = |name: &str| {
            builtin
                .iter()
                .find(|language| language.name == name)
                .and_then(|language| language.language_servers.first().cloned())
        };
        let vue = builtin.iter().find(|language| language.name == "vue");
        let servers = vue.map_or_default(|vue| vue.language_servers.clone());
        let commands: Vec<&str> = servers
            .iter()
            .map(|server| server.command.as_str())
            .collect();
        assert_eq!(
            commands,
            ["vls", "vue-language-server", "typescript-language-server"]
        );
        let process = |server: &LanguageServer| {
            (
                server.command.clone(),
                server.args.clone(),
                server.initialization_options.clone(),
            )
        };
        assert_eq!(
            servers.get(2).map(process),
            server("typescript").as_ref().map(process)
        );
        let vue2 = |version: &str| {
            let version = Version::parse(version).ok();
            servers
                .iter()
                .filter(|server| server.applies(|_| version.clone()))
                .map(|server| server.command.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(vue2("2.6.12"), ["vls"]);
        let roots: Vec<Option<Vec<String>>> =
            servers.iter().map(|server| server.roots.clone()).collect();
        assert_eq!(
            roots,
            [
                Some(
                    [
                        "vetur.config.js",
                        "vue.config.js",
                        "jsconfig.json",
                        "tsconfig.json"
                    ]
                    .map(str::to_owned)
                    .to_vec()
                ),
                None,
                None
            ]
        );
        assert_eq!(
            vue2("3.5.13"),
            ["vue-language-server", "typescript-language-server"]
        );
        let vetur = servers
            .first()
            .and_then(|vls| vls.initialization_options.as_ref())
            .and_then(|options| options.pointer("/config/vetur"));
        let setting = |path: &str| vetur.and_then(|vetur| vetur.pointer(path)).cloned();
        assert_eq!(
            setting("/experimental/templateInterpolationService"),
            Some(Value::Bool(true))
        );
        let validation: Vec<(&str, Option<Value>)> = [
            "template",
            "templateProps",
            "interpolation",
            "style",
            "script",
        ]
        .into_iter()
        .map(|name| (name, setting(&format!("/validation/{name}"))))
        .collect();
        assert_eq!(
            validation,
            [
                ("template", Some(Value::Bool(true))),
                ("templateProps", Some(Value::Bool(true))),
                ("interpolation", Some(Value::Bool(false))),
                ("style", Some(Value::Bool(true))),
                ("script", Some(Value::Bool(true))),
            ]
        );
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
        assert_eq!(names.last(), Some(&"jsonc"));
        assert_eq!(names.len(), Languages::builtin().iter().count() + 1);
        assert!(names.contains(&"rust"));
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
                "[[language]]\nname = \"py\"\ngrammar = \"cobol\"\n\n[[language]]\nname = \"rust\"\ngrammar = \"rust\"\n\n[[language]]\nname = \"rust\"\ngrammar = \"rust\"\n"
            ),
            Err(vec![
                format!(
                    "{FILE}:3: py: no built-in grammar \"cobol\", use one of css, go, html, javascript, json, lua, markdown, php, python, rust, scss, sql, toml, tsx, typescript, vue"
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
                "{FILE}:4: language: unknown field `server`, expected one of `name`, `grammar`, `file-types`, `file-names`, `roots`, `language-server`, `auto-pairs`, `formatter`, `auto-format`, `color-formats`"
            )])
        );
        assert_eq!(
            parse("[lang]\n"),
            Err(vec![format!(
                "{FILE}:1: unknown field `lang`, expected `language`"
            )])
        );
    }

    fn server_of<'a>(languages: &'a Languages, name: &str) -> Option<&'a LanguageServer> {
        languages
            .iter()
            .find(|language| language.name == name)
            .and_then(|language| language.language_servers.first())
    }

    #[test]
    fn builtin_rust_runs_rust_analyzer() {
        let builtin = Languages::builtin();
        assert_eq!(
            server_of(&builtin, "rust"),
            Some(&LanguageServer::new("rust-analyzer".to_owned(), Vec::new()))
        );
        assert_eq!(server_of(&builtin, "json"), None);
        assert_eq!(server_of(&builtin, "toml"), None);
        let rust = builtin.iter().find(|language| language.name == "rust");
        assert_eq!(
            rust.map(|rust| rust.roots.clone()),
            Some(vec!["Cargo.toml".to_owned()])
        );
    }

    #[test]
    fn language_servers_parse_with_arguments_and_options() {
        let languages = parse(
            "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nroots = [\"Cargo.toml\", \"rust-project.json\"]\n\n[language.language-server]\ncommand = \"ra-multiplex\"\nargs = [\"client\", \"--x\"]\n\n[language.language-server.initialization-options]\ncheck.command = \"clippy\"\ncargo = { features = [\"a\", 1, 2.5, true] }\n",
        );
        let Ok(languages) = languages else {
            panic!("{languages:?}");
        };
        assert_eq!(
            server_of(&languages, "rust"),
            Some(&LanguageServer {
                initialization_options: Some(serde_json::json!({
                    "check": {"command": "clippy"},
                    "cargo": {"features": ["a", 1, 2.5, true]}
                })),
                ..LanguageServer::new(
                    "ra-multiplex".to_owned(),
                    vec!["client".to_owned(), "--x".to_owned()],
                )
            })
        );
        let roots: Vec<Vec<String>> = languages.iter().map(|l| l.roots.clone()).collect();
        assert_eq!(
            roots,
            [vec![
                "Cargo.toml".to_owned(),
                "rust-project.json".to_owned()
            ]]
        );
    }

    #[test]
    fn several_servers_keep_their_order_and_limits() {
        let languages = parse(
            "[[language]]\nname = \"vue\"\ngrammar = \"rust\"\n\n[[language.language-server]]\ncommand = \"vls\"\nwhen-package = { vue = \"<2.7\" }\n\n[[language.language-server]]\ncommand = \"vue-language-server\"\nunless-package = { vue = \"<2.7\" }\nexcept-features = [\"diagnostics\"]\n\n[[language.language-server]]\ncommand = \"typescript-language-server\"\nfeatures = [\"hover\", \"goto-definition\"]\n",
        );
        let Ok(languages) = languages else {
            panic!("{languages:?}");
        };
        let Some(vue) = languages.iter().next() else {
            panic!("no language");
        };
        let commands: Vec<&str> = vue
            .language_servers
            .iter()
            .map(|server| server.command.as_str())
            .collect();
        assert_eq!(
            commands,
            ["vls", "vue-language-server", "typescript-language-server"]
        );
        let [vls, volar, ts] = &vue.language_servers[..] else {
            panic!("{vue:?}");
        };
        assert!(volar.uses(ServerFeature::Hover));
        assert!(!volar.uses(ServerFeature::Diagnostics));
        assert!(ts.uses(ServerFeature::GotoDefinition));
        assert!(!ts.uses(ServerFeature::Completion));
        let version = |text: &'static str| {
            move |name: &str| (name == "vue").then(|| Version::parse(text).ok()).flatten()
        };
        assert!(vls.applies(version("2.6.12")));
        assert!(!volar.applies(version("2.6.12")));
        assert!(!vls.applies(version("2.7.0")));
        assert!(volar.applies(version("3.5.0-beta.1")));
        assert!(!vls.applies(|_| None));
        assert!(volar.applies(|_| None));
        assert!(ts.applies(|_| None));
        assert!(vls.has_package_conditions() && !ts.has_package_conditions());
    }

    #[test]
    fn roots_required_is_off_unless_set() {
        let languages = parse(
            "[[language]]\nname = \"php\"\ngrammar = \"php\"\nroots = [\"composer.json\"]\n[[language.language-server]]\ncommand = \"a\"\n[[language.language-server]]\ncommand = \"b\"\nroots = [\"artisan\"]\nroots-required = true\n[[language.language-server]]\ncommand = \"c\"\nroots-required = true\n",
        );
        let Ok(languages) = languages else {
            panic!("{languages:?}");
        };
        let Some(php) = languages.iter().next() else {
            panic!("no language");
        };
        let required: Vec<(bool, Option<&Vec<String>>)> = php
            .language_servers
            .iter()
            .map(|server| (server.roots_required, server.markers(php)))
            .collect();
        let artisan = vec!["artisan".to_owned()];
        let composer = vec!["composer.json".to_owned()];
        assert_eq!(
            required,
            [
                (false, None),
                (true, Some(&artisan)),
                (true, Some(&composer))
            ]
        );
    }

    #[test]
    fn roots_required_takes_a_boolean() {
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[language.language-server]\ncommand = \"x\"\nroots-required = \"yes\"\n"
            ),
            Err(vec![format!(
                "{FILE}:6: language.language-server.roots-required: invalid type: string \"yes\", expected a boolean"
            )])
        );
    }

    #[test]
    fn get_mut_changes_a_language_in_place() {
        let mut languages = Languages::builtin();
        if let Some(php) = languages.get_mut("php") {
            php.language_servers
                .push(LanguageServer::new("extra".to_owned(), Vec::new()));
        }
        let php = languages.iter().find(|language| language.name == "php");
        assert_eq!(
            php.and_then(|php| php.language_servers.last())
                .map(|server| server.command.as_str()),
            Some("extra")
        );
        assert!(languages.get_mut("no-such-language").is_none());
    }

    #[test]
    fn a_server_takes_its_own_root_markers() {
        let languages = parse(
            "[[language]]\nname = \"vue\"\ngrammar = \"rust\"\nroots = [\"package.json\"]\n\n[[language.language-server]]\ncommand = \"vls\"\nroots = [\"jsconfig.json\", \"vue.config.js\"]\n\n[[language.language-server]]\ncommand = \"other\"\nroots = []\n\n[[language.language-server]]\ncommand = \"plain\"\n",
        );
        let Ok(languages) = languages else {
            panic!("{languages:?}");
        };
        let roots: Vec<Option<Vec<String>>> = languages
            .iter()
            .flat_map(|language| &language.language_servers)
            .map(|server| server.roots.clone())
            .collect();
        assert_eq!(
            roots,
            [
                Some(vec!["jsconfig.json".to_owned(), "vue.config.js".to_owned()]),
                Some(Vec::new()),
                None
            ]
        );
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[[language.language-server]]\ncommand = \"x\"\nroots = \"jsconfig.json\"\n"
            ),
            Err(vec![format!(
                "{FILE}:6: language.language-server.roots: invalid type: string \"jsconfig.json\", expected a sequence"
            )])
        );
    }

    #[test]
    fn bad_limits_and_package_versions_have_a_line() {
        let entry = |body: &str| {
            parse(&format!(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[[language.language-server]]\ncommand = \"x\"\n{body}"
            ))
        };
        assert_eq!(
            entry("features = [\"hover\", \"lint\"]\n"),
            Err(vec![format!(
                "{FILE}:6: language.language-server.features: \"lint\" is not a feature, use one of diagnostics, completion, hover, signature-help, goto-definition, goto-declaration, goto-type-definition, goto-implementation, references, rename, code-action, format, document-symbols, workspace-symbols, document-colors"
            )])
        );
        assert_eq!(
            entry("features = [\"hover\"]\nexcept-features = [\"format\"]\n"),
            Err(vec![format!(
                "{FILE}:6: a: x takes features or except-features, not both"
            )])
        );
        assert_eq!(
            entry("when-package = { vue = \"two\" }\n"),
            Err(vec![format!(
                "{FILE}:6: a: \"two\" is not a version requirement of vue: unexpected character 't' while parsing major version number"
            )])
        );
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[[language.language-server]]\nargs = []\n"
            ),
            Err(vec![format!("{FILE}:4: missing field `command`")])
        );
    }

    #[test]
    fn a_user_entry_without_a_server_turns_it_off() {
        let user =
            parse("[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\n");
        let Ok(user) = user else {
            panic!("{user:?}");
        };
        let merged = Languages::builtin().merged(&user);
        assert_eq!(server_of(&merged, "rust"), None);
    }

    #[test]
    fn bad_servers_have_a_line() {
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[language.language-server]\ncommand = \" \"\n"
            ),
            Err(vec![format!(
                "{FILE}:5: a: the language server command is empty"
            )])
        );
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[language.language-server]\nargs = []\n"
            ),
            Err(vec![format!("{FILE}:4: missing field `command`")])
        );
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[language.language-server]\ncommand = \"x\"\nargs = \"-v\"\n"
            ),
            Err(vec![format!(
                "{FILE}:6: language.language-server.args: invalid type: string \"-v\", expected a sequence"
            )])
        );
        assert_eq!(
            parse("[[language]]\nname = \"a\"\ngrammar = \"rust\"\nlanguage-server = 1\n"),
            Err(vec![format!(
                "{FILE}:4: language.language-server: invalid type: integer `1`, expected a table or an array of tables such as {{ command = \"clangd\" }}"
            )])
        );
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[language.language-server]\ncommand = \"x\"\n[language.language-server.initialization-options]\nwhen = 1979-05-27\n"
            ),
            Err(vec![format!(
                "{FILE}:6: a date or time cannot be sent to a language server"
            )])
        );
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n[language.language-server]\ncommand = \"x\"\nenv = {}\n"
            ),
            Err(vec![format!(
                "{FILE}:6: language.language-server: unknown field `env`, expected one of `command`, `args`, `initialization-options`, `features`, `except-features`, `when-package`, `unless-package`, `roots`, `roots-required`"
            )])
        );
    }

    fn language<'a>(languages: &'a Languages, name: &str) -> Option<&'a Language> {
        languages.iter().find(|language| language.name == name)
    }

    #[test]
    fn formatters_take_a_command_and_args() {
        let languages = parse(
            "[[language]]\nname = \"a\"\ngrammar = \"rust\"\nformatter = { command = \"prettier\", args = [\"--stdin-filepath\", \"%{path}\"] }\nauto-format = true\n\n[[language]]\nname = \"b\"\ngrammar = \"rust\"\nformatter = { command = \"rustfmt\" }\nauto-format = false\n\n[[language]]\nname = \"c\"\ngrammar = \"rust\"\n",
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
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\nformatter = {formatter}\n"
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
                "{FILE}:4: language.formatter: invalid type: string \"rustfmt\", expected a table such as {{ command = \"rustfmt\", args = [] }}"
            )])
        );
        assert_eq!(
            parse("[[language]]\nname = \"a\"\ngrammar = \"rust\"\nauto-format = \"yes\"\n"),
            Err(vec![format!(
                "{FILE}:4: language.auto-format: invalid type: string \"yes\", expected a boolean"
            )])
        );
    }

    #[test]
    fn a_user_entry_replaces_the_formatter_and_auto_format() {
        let user = parse(
            "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\nformatter = { command = \"rustfmt\", args = [\"--edition\", \"2024\"] }\nauto-format = true\n",
        );
        let Ok(user) = user else {
            panic!("{user:?}");
        };
        let builtin = Languages::builtin();
        assert_eq!(language(&builtin, "rust").and_then(|r| r.auto_format), None);
        let merged = builtin.merged(&user);
        let rust = language(&merged, "rust");
        assert_eq!(rust.and_then(|r| r.auto_format), Some(true));
        assert_eq!(
            rust.and_then(|r| r.formatter.as_ref())
                .map(|f| f.args.len()),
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
    fn builtin_rust_pairs_no_single_quote() {
        let builtin = Languages::builtin();
        assert_eq!(
            pairs_of(&builtin, "rust"),
            Some(vec![
                ('(', ')'),
                ('[', ']'),
                ('{', '}'),
                ('"', '"'),
                ('`', '`')
            ])
        );
        assert_eq!(pairs_of(&builtin, "json"), None);
        assert_eq!(pairs_of(&builtin, "toml"), None);
        assert!(DEFAULT_PAIRS.contains(&('\'', '\'')));
    }

    #[test]
    fn auto_pairs_is_false_or_a_table_in_file_order() {
        let languages = parse(
            "[[language]]\nname = \"a\"\ngrammar = \"rust\"\nauto-pairs = false\n\n[[language]]\nname = \"b\"\ngrammar = \"rust\"\nauto-pairs = { \"<\" = \">\", \"(\" = \")\", \"é\" = \"ü\" }\n",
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
    fn a_user_rust_entry_replaces_the_builtin_pairs() {
        let user =
            parse("[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\n");
        let Ok(user) = user else {
            panic!("{user:?}");
        };
        assert_eq!(pairs_of(&Languages::builtin().merged(&user), "rust"), None);
    }

    #[test]
    fn bad_auto_pairs_have_a_line() {
        let head = "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n";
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
    fn datetimes_are_found_at_any_depth() {
        let datetime = serde_json::json!({DATETIME_KEY: "1979-05-27"});
        assert!(has_datetime(&datetime));
        assert!(has_datetime(
            &serde_json::json!({"a": [1, {"b": datetime}]})
        ));
        assert!(!has_datetime(
            &serde_json::json!({"a": [1, {"b": "1979-05-27"}]})
        ));
    }

    #[test]
    fn color_formats_take_each_word_and_default_to_hex_and_functions() {
        for (word, format) in COLOR_FORMATS {
            let languages = parse(&format!(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\ncolor-formats = [\"{word}\"]\n"
            ));
            assert_eq!(
                languages.map(|l| l.iter().next().map(|a| a.color_formats().to_vec())),
                Ok(Some(vec![format])),
                "{word}"
            );
        }
        let languages = parse(
            "[[language]]\nname = \"a\"\ngrammar = \"rust\"\n\n[[language]]\nname = \"b\"\ngrammar = \"rust\"\ncolor-formats = []\n",
        )
        .unwrap_or_default();
        let formats: Vec<&[ColorFormat]> = languages.iter().map(Language::color_formats).collect();
        assert_eq!(formats, [&DEFAULT_COLOR_FORMATS[..], &[]]);
        assert_eq!(
            parse(
                "[[language]]\nname = \"a\"\ngrammar = \"rust\"\ncolor-formats = [\"hex\", \"rgb\"]\n"
            ),
            Err(vec![format!(
                "{FILE}:4: language.color-formats: \"rgb\" is not a color format, use hex, hex-short, functions or names"
            )])
        );
    }

    #[test]
    fn css_languages_find_every_color_form_and_html_all_but_names() {
        let builtin = Languages::builtin();
        let formats =
            |name: &str| language(&builtin, name).map(|language| language.color_formats().to_vec());
        let all = vec![
            ColorFormat::Hex,
            ColorFormat::HexShort,
            ColorFormat::Functions,
            ColorFormat::Names,
        ];
        assert_eq!(formats("css"), Some(all.clone()));
        assert_eq!(formats("scss"), Some(all));
        assert_eq!(
            formats("html"),
            Some(vec![
                ColorFormat::Hex,
                ColorFormat::HexShort,
                ColorFormat::Functions
            ])
        );
        assert_eq!(formats("rust"), Some(DEFAULT_COLOR_FORMATS.to_vec()));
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

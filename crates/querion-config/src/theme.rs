use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::de::{self, MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer};

use crate::color::Color;
use crate::config::{Colors, UserColors, parse_toml};
use crate::error::ConfigError;

pub const DEFAULT_THEME: &str = "dark";

const BUILTIN: [(&str, &str); 1] = [(DEFAULT_THEME, include_str!("../themes/dark.toml"))];

/// A `themes/<name>.toml`: `[ui]` with the keys of `[colors]`, and
/// `[syntax]` from highlight names such as `function.method` to styles.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeFile {
    #[serde(default)]
    pub ui: UserColors,
    #[serde(default)]
    pub syntax: BTreeMap<String, SyntaxStyle>,
}

/// A theme's colors with the built-in defaults under its `[ui]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub colors: Colors,
    pub syntax: BTreeMap<String, SyntaxStyle>,
}

/// A `[syntax]` value: a color, written `"#rrggbb"`, or a table
/// `{ color, bold, italic }` whose keys are all optional. No color
/// draws in the text color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyntaxStyle {
    pub color: Option<Color>,
    pub bold: bool,
    pub italic: bool,
}

impl From<Color> for SyntaxStyle {
    fn from(color: Color) -> Self {
        Self {
            color: Some(color),
            ..Self::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SyntaxTable {
    color: Option<Color>,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    italic: bool,
}

struct SyntaxVisitor;

impl<'de> Visitor<'de> for SyntaxVisitor {
    type Value = SyntaxStyle;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a color or a table of color, bold and italic")
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<SyntaxStyle, E> {
        Color::try_from(text.to_owned())
            .map(SyntaxStyle::from)
            .map_err(E::custom)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<SyntaxStyle, A::Error> {
        let table = SyntaxTable::deserialize(MapAccessDeserializer::new(map))?;
        Ok(SyntaxStyle {
            color: table.color,
            bold: table.bold,
            italic: table.italic,
        })
    }
}

impl<'de> Deserialize<'de> for SyntaxStyle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(SyntaxVisitor)
    }
}

impl ThemeFile {
    /// `file` only labels the error.
    ///
    /// # Errors
    ///
    /// The first syntax error, unknown key or bad color, with its line
    /// and key.
    pub fn parse(source: &str, file: &Path) -> Result<Self, ConfigError> {
        parse_toml(source, file)
    }

    /// The names of the built-in themes.
    pub fn builtin_names() -> impl Iterator<Item = &'static str> {
        BUILTIN.iter().map(|(name, _)| *name)
    }

    /// The built-in theme of that name.
    #[must_use]
    pub fn builtin(name: &str) -> Option<Self> {
        BUILTIN
            .iter()
            .find(|(builtin, _)| *builtin == name)
            .and_then(|(_, source)| Self::parse(source, Path::new(name)).ok())
    }

    /// A missing `[ui]` key takes the built-in Dark color.
    #[must_use]
    pub fn resolve(&self) -> Theme {
        Theme {
            colors: self.ui.apply(&Colors::default()),
            syntax: self.syntax.clone(),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        ThemeFile::builtin(DEFAULT_THEME)
            .unwrap_or_default()
            .resolve()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "/c/querion/themes/x.toml";

    fn parse(source: &str) -> Result<ThemeFile, String> {
        ThemeFile::parse(source, Path::new(FILE)).map_err(|e| e.to_string())
    }

    #[test]
    fn builtin_dark_ui_is_the_default_colors() {
        for (name, source) in BUILTIN {
            assert!(ThemeFile::parse(source, Path::new(name)).is_ok(), "{name}");
        }
        let Some(dark) = ThemeFile::builtin(DEFAULT_THEME) else {
            panic!("no built-in {DEFAULT_THEME}");
        };
        assert_eq!(dark.resolve().colors, Colors::default());
        assert_eq!(
            dark.syntax.get("keyword"),
            Some(&SyntaxStyle::from(Color::rgb(0xcf, 0x8e, 0x6d)))
        );
        let color = Color::rgb(1, 2, 3);
        assert_eq!(
            SyntaxStyle::from(color),
            SyntaxStyle {
                color: Some(color),
                bold: false,
                italic: false,
            }
        );
        assert_eq!(
            dark.syntax.get("constant"),
            Some(&SyntaxStyle {
                color: Some(Color::rgb(0xc7, 0x7d, 0xbb)),
                bold: false,
                italic: true,
            })
        );
        assert_eq!(
            dark.syntax
                .get("comment.documentation")
                .map(|style| style.italic),
            Some(true)
        );
        assert_eq!(
            dark.syntax
                .get("constant.builtin")
                .map(|style| style.italic),
            Some(false)
        );
        assert_eq!(Theme::default(), dark.resolve());
        assert_eq!(ThemeFile::builtin("solarized"), None);
        assert_eq!(ThemeFile::builtin("catppuccin-mocha"), None);
        assert_eq!(ThemeFile::builtin_names().collect::<Vec<_>>(), ["dark"]);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn builtin_dark_sets_every_ui_key() {
        let source = BUILTIN[0].1;
        let Ok(dark) = parse(source) else {
            panic!("bad built-in theme");
        };
        let ui = dark.ui;
        assert!(
            [
                ui.background,
                ui.foreground,
                ui.current_line,
                ui.selection,
                ui.search_hit,
                ui.cursor,
                ui.secondary_cursor,
                ui.status_background,
                ui.status_foreground,
                ui.status_inactive_foreground,
                ui.separator,
                ui.border,
                ui.error,
                ui.warning,
                ui.info,
                ui.hint,
                ui.picker_background,
                ui.picker_group,
                ui.picker_match,
                ui.tree_guide,
                ui.gutter_background,
                ui.line_number,
                ui.line_number_current,
                ui.mark,
                ui.scrollbar,
                ui.scrollbar_focused,
                ui.scrollbar_hit,
                ui.popup_background,
                ui.markup_heading,
                ui.markup_code,
                ui.markup_link,
                ui.signature_active,
                ui.explorer_dir,
                ui.explorer_error,
                ui.panel_background,
                ui.git_lane_1,
                ui.git_lane_2,
                ui.git_lane_3,
                ui.git_lane_4,
                ui.git_lane_5,
                ui.git_lane_6,
                ui.git_lane_7,
                ui.git_lane_8,
                ui.git_head,
                ui.git_branch,
                ui.git_remote,
                ui.git_tag,
                ui.diff_added,
                ui.diff_changed,
                ui.diff_deleted,
                ui.diff_added_background,
                ui.diff_added_word,
                ui.diff_deleted_background,
                ui.diff_deleted_word,
                ui.conflict,
                ui.conflict_ours_background,
                ui.conflict_theirs_background,
                ui.conflict_base_background,
                ui.code_block_1,
                ui.code_block_2,
                ui.code_block_3,
                ui.code_block_4,
                ui.code_block_scope,
                ui.jump_label,
                ui.jump_label_background,
                ui.jump_label_preview,
                ui.jump_target,
                ui.snippet_tabstop,
                ui.inlay_foreground,
                ui.inlay_background,
                ui.file_icon,
                ui.file_icon_rust,
                ui.file_icon_config,
                ui.file_icon_json,
                ui.file_icon_markdown,
                ui.file_icon_shell,
                ui.file_icon_python,
                ui.file_icon_javascript,
                ui.file_icon_typescript,
                ui.file_icon_vue,
                ui.file_icon_html,
                ui.file_icon_css,
                ui.file_icon_c,
                ui.file_icon_go,
                ui.file_icon_lua,
                ui.file_icon_php,
                ui.file_icon_git,
                ui.file_icon_docker,
                ui.file_icon_make,
                ui.file_icon_image,
                ui.file_icon_archive,
                ui.file_icon_lock,
                ui.file_icon_license,
            ]
            .iter()
            .all(Option::is_some)
        );
    }

    #[test]
    fn missing_ui_keys_take_the_default() {
        let theme = parse(
            "[ui]\nbackground = \"#000000\"\n\n[syntax]\n\"function.method\" = \"#ff0000\"\n",
        );
        let Ok(theme) = theme else {
            panic!("{theme:?}");
        };
        let resolved = theme.resolve();
        assert_eq!(
            resolved.colors,
            Colors {
                background: Color::rgb(0, 0, 0),
                ..Colors::default()
            }
        );
        assert_eq!(
            resolved.syntax,
            BTreeMap::from([(
                "function.method".to_owned(),
                SyntaxStyle::from(Color::rgb(0xff, 0, 0))
            )])
        );
        assert_eq!(
            parse("").map(|theme| theme.resolve().colors),
            Ok(Colors::default())
        );
    }

    #[test]
    fn bad_colors_and_keys_have_line_and_key() {
        assert_eq!(
            parse("[syntax]\nkeyword = \"#12\"\n"),
            Err(format!(
                "{FILE}:2: syntax.keyword: \"#12\" is not a color, use #rrggbb or #rrggbbaa"
            ))
        );
        assert_eq!(
            parse("[ui]\ncaret = \"#123456\"\n").map(|_| ()),
            Err(format!(
                "{FILE}:2: ui: unknown field `caret`, expected one of `background`, `foreground`, `current-line`, `selection`, `search-hit`, `cursor`, `secondary-cursor`, `status-background`, `status-foreground`, `status-inactive-foreground`, `separator`, `border`, `error`, `warning`, `info`, `hint`, `picker-background`, `picker-group`, `picker-match`, `tree-guide`, `gutter-background`, `line-number`, `line-number-current`, `mark`, `scrollbar`, `scrollbar-focused`, `scrollbar-hit`, `popup-background`, `markup-heading`, `markup-code`, `markup-link`, `signature-active`, `explorer-dir`, `explorer-error`, `panel-background`, `git-lane-1`, `git-lane-2`, `git-lane-3`, `git-lane-4`, `git-lane-5`, `git-lane-6`, `git-lane-7`, `git-lane-8`, `git-head`, `git-branch`, `git-remote`, `git-tag`, `diff-added`, `diff-changed`, `diff-deleted`, `diff-added-background`, `diff-added-word`, `diff-deleted-background`, `diff-deleted-word`, `conflict`, `conflict-ours-background`, `conflict-theirs-background`, `conflict-base-background`, `code-block-1`, `code-block-2`, `code-block-3`, `code-block-4`, `code-block-scope`, `jump-label`, `jump-label-background`, `jump-label-preview`, `jump-target`, `snippet-tabstop`, `inlay-foreground`, `inlay-background`, `file-icon`, `file-icon-rust`, `file-icon-config`, `file-icon-json`, `file-icon-markdown`, `file-icon-shell`, `file-icon-python`, `file-icon-javascript`, `file-icon-typescript`, `file-icon-vue`, `file-icon-html`, `file-icon-css`, `file-icon-c`, `file-icon-go`, `file-icon-lua`, `file-icon-php`, `file-icon-git`, `file-icon-docker`, `file-icon-make`, `file-icon-image`, `file-icon-archive`, `file-icon-lock`, `file-icon-license`"
            ))
        );
        assert_eq!(
            parse("[styles]\n"),
            Err(format!(
                "{FILE}:1: unknown field `styles`, expected `ui` or `syntax`"
            ))
        );
        assert_eq!(
            parse("[syntax]\nfunction.method = \"#123456\"\n"),
            Err(format!(
                "{FILE}:2: syntax.function: unknown field `method`, expected one of `color`, `bold`, `italic`"
            ))
        );
    }

    #[test]
    fn syntax_values_are_colors_or_style_tables() {
        let theme = parse(concat!(
            "[syntax]\n",
            "comment = \"#7a7e85\"\n",
            "constant = { color = \"#c77dbb\", italic = true }\n",
            "\"markup.strong\" = { bold = true }\n",
            "\"markup.plain\" = {}\n",
        ));
        let Ok(theme) = theme else {
            panic!("{theme:?}");
        };
        assert_eq!(
            theme.syntax,
            BTreeMap::from([
                (
                    "comment".to_owned(),
                    SyntaxStyle::from(Color::rgb(0x7a, 0x7e, 0x85))
                ),
                (
                    "constant".to_owned(),
                    SyntaxStyle {
                        color: Some(Color::rgb(0xc7, 0x7d, 0xbb)),
                        bold: false,
                        italic: true,
                    }
                ),
                ("markup.plain".to_owned(), SyntaxStyle::default()),
                (
                    "markup.strong".to_owned(),
                    SyntaxStyle {
                        color: None,
                        bold: true,
                        italic: false,
                    }
                ),
            ])
        );
    }

    #[test]
    fn bad_style_tables_have_line_and_key() {
        assert_eq!(
            parse("[syntax]\n\nconstant = { color = \"#c77dbb\", underline = true }\n"),
            Err(format!(
                "{FILE}:3: syntax.constant: unknown field `underline`, expected one of `color`, `bold`, `italic`"
            ))
        );
        assert_eq!(
            parse("[syntax]\nconstant = { italic = \"yes\" }\n"),
            Err(format!(
                "{FILE}:2: syntax.constant.italic: invalid type: string \"yes\", expected a boolean"
            ))
        );
        assert_eq!(
            parse("[syntax]\nconstant = { color = \"#12\" }\n"),
            Err(format!(
                "{FILE}:2: syntax.constant.color: \"#12\" is not a color, use #rrggbb or #rrggbbaa"
            ))
        );
        assert_eq!(
            parse("[syntax]\nconstant = 3\n"),
            Err(format!(
                "{FILE}:2: syntax.constant: invalid type: integer `3`, expected a color or a table of color, bold and italic"
            ))
        );
    }
}

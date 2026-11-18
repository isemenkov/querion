use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::color::Color;
use crate::config::{Colors, UserColors, parse_toml};
use crate::error::ConfigError;

pub const DEFAULT_THEME: &str = "catppuccin-mocha";

const BUILTIN: [(&str, &str); 1] = [(
    DEFAULT_THEME,
    include_str!("../themes/catppuccin-mocha.toml"),
)];

/// A `themes/<name>.toml`: `[ui]` with the keys of `[colors]`, and
/// `[syntax]` from highlight names such as `function.method` to colors.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeFile {
    #[serde(default)]
    pub ui: UserColors,
    #[serde(default)]
    pub syntax: BTreeMap<String, Color>,
}

/// A theme's colors with the built-in defaults under its `[ui]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub colors: Colors,
    pub syntax: BTreeMap<String, Color>,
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

    /// A missing `[ui]` key takes the built-in Catppuccin Mocha color.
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

    const FILE: &str = "/c/glyph/themes/x.toml";

    fn parse(source: &str) -> Result<ThemeFile, String> {
        ThemeFile::parse(source, Path::new(FILE)).map_err(|e| e.to_string())
    }

    #[test]
    fn builtin_mocha_ui_is_the_default_colors() {
        for (name, source) in BUILTIN {
            assert!(ThemeFile::parse(source, Path::new(name)).is_ok(), "{name}");
        }
        let Some(mocha) = ThemeFile::builtin(DEFAULT_THEME) else {
            panic!("no built-in {DEFAULT_THEME}");
        };
        assert_eq!(mocha.resolve().colors, Colors::default());
        assert_eq!(
            mocha.syntax.get("keyword"),
            Some(&Color::rgb(0xcb, 0xa6, 0xf7))
        );
        assert_eq!(Theme::default(), mocha.resolve());
        assert_eq!(ThemeFile::builtin("solarized"), None);
        assert_eq!(
            ThemeFile::builtin_names().collect::<Vec<_>>(),
            [DEFAULT_THEME]
        );
    }

    #[test]
    fn builtin_mocha_sets_every_ui_key() {
        let source = BUILTIN[0].1;
        let Ok(mocha) = parse(source) else {
            panic!("bad built-in theme");
        };
        let ui = mocha.ui;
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
                ui.error,
                ui.warning,
                ui.info,
                ui.hint,
                ui.picker_background,
                ui.picker_match,
                ui.gutter_background,
                ui.line_number,
                ui.line_number_current,
                ui.mark,
                ui.scrollbar,
                ui.scrollbar_focused,
                ui.scrollbar_hit,
                ui.popup_background,
                ui.popup_border,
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
            BTreeMap::from([("function.method".to_owned(), Color::rgb(0xff, 0, 0))])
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
                "{FILE}:2: ui: unknown field `caret`, expected one of `background`, `foreground`, `current-line`, `selection`, `search-hit`, `cursor`, `secondary-cursor`, `status-background`, `status-foreground`, `status-inactive-foreground`, `separator`, `error`, `warning`, `info`, `hint`, `picker-background`, `picker-match`, `gutter-background`, `line-number`, `line-number-current`, `mark`, `scrollbar`, `scrollbar-focused`, `scrollbar-hit`, `popup-background`, `popup-border`, `markup-heading`, `markup-code`, `markup-link`, `signature-active`, `explorer-dir`, `explorer-error`, `panel-background`, `git-lane-1`, `git-lane-2`, `git-lane-3`, `git-lane-4`, `git-lane-5`, `git-lane-6`, `git-lane-7`, `git-lane-8`, `git-head`, `git-branch`, `git-remote`, `git-tag`, `diff-added`, `diff-changed`, `diff-deleted`, `diff-added-background`, `diff-added-word`, `diff-deleted-background`, `diff-deleted-word`, `conflict`, `conflict-ours-background`, `conflict-theirs-background`, `conflict-base-background`, `code-block-1`, `code-block-2`, `code-block-3`, `code-block-4`, `code-block-scope`, `jump-label`, `jump-label-background`, `jump-label-preview`, `jump-target`"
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
                "{FILE}:2: syntax.function: invalid type: map, expected a string"
            ))
        );
    }
}

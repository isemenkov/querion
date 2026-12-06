use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use toml::de::{DeTable, DeValue};

use crate::color::Color;
use crate::error::{ConfigError, Location, line_of};
use crate::experimental::{EXPERIMENTS, Experiment, Experiments, UserExperiments};
use crate::theme::DEFAULT_THEME;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum LogLevel {
    Off,
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

const LEVELS: [(&str, LogLevel); 6] = [
    ("off", LogLevel::Off),
    ("error", LogLevel::Error),
    ("warn", LogLevel::Warn),
    ("info", LogLevel::Info),
    ("debug", LogLevel::Debug),
    ("trace", LogLevel::Trace),
];

impl TryFrom<String> for LogLevel {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        LEVELS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, level)| *level)
            .ok_or_else(|| {
                format!("{text:?} is not a log level, use off, error, warn, info, debug or trace")
            })
    }
}

/// What the gutter numbers each line with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum LineNumbers {
    #[default]
    Absolute,
    /// The distance to the primary cursor's line, outside insert mode.
    Relative,
    Off,
}

const LINE_NUMBERS: [(&str, LineNumbers); 3] = [
    ("absolute", LineNumbers::Absolute),
    ("relative", LineNumbers::Relative),
    ("off", LineNumbers::Off),
];

impl TryFrom<String> for LineNumbers {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        LINE_NUMBERS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, value)| *value)
            .ok_or_else(|| {
                format!("{text:?} is not a line number style, use absolute, relative or off")
            })
    }
}

/// When the tab bar is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum TabBar {
    /// With two or more tabs.
    #[default]
    Multiple,
    Always,
    Never,
}

const TAB_BARS: [(&str, TabBar); 3] = [
    ("multiple", TabBar::Multiple),
    ("always", TabBar::Always),
    ("never", TabBar::Never),
];

impl TryFrom<String> for TabBar {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        TAB_BARS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, value)| *value)
            .ok_or_else(|| format!("{text:?} is not a tab bar mode, use multiple, always or never"))
    }
}

/// The dock a panel is placed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum PanelDock {
    Left,
    Right,
    Bottom,
}

const PANEL_DOCKS: [(&str, PanelDock); 3] = [
    ("left", PanelDock::Left),
    ("right", PanelDock::Right),
    ("bottom", PanelDock::Bottom),
];

impl TryFrom<String> for PanelDock {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        PANEL_DOCKS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, value)| *value)
            .ok_or_else(|| format!("{text:?} is not a dock, use left, right or bottom"))
    }
}

pub const SIDE_DOCK_MIN: u16 = 12;
pub const SIDE_DOCK_MAX: u16 = 200;
pub const BOTTOM_DOCK_MIN: u16 = 3;
pub const BOTTOM_DOCK_MAX: u16 = 100;

fn cells_within(value: i64, min: u16, max: u16) -> Result<u16, String> {
    u16::try_from(value)
        .ok()
        .filter(|cells| (min..=max).contains(cells))
        .ok_or_else(|| format!("must be between {min} and {max}, got {value}"))
}

/// A side dock's width in columns, within
/// `SIDE_DOCK_MIN..=SIDE_DOCK_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "i64")]
pub struct SideDockSize(u16);

impl SideDockSize {
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<i64> for SideDockSize {
    type Error = String;

    fn try_from(value: i64) -> Result<Self, String> {
        cells_within(value, SIDE_DOCK_MIN, SIDE_DOCK_MAX).map(Self)
    }
}

/// The bottom dock's height in rows, within
/// `BOTTOM_DOCK_MIN..=BOTTOM_DOCK_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "i64")]
pub struct BottomDockSize(u16);

impl BottomDockSize {
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<i64> for BottomDockSize {
    type Error = String;

    fn try_from(value: i64) -> Result<Self, String> {
        cells_within(value, BOTTOM_DOCK_MIN, BOTTOM_DOCK_MAX).map(Self)
    }
}

/// The `[panels]` settings in effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panels {
    /// Columns.
    pub left_size: u16,
    /// Columns.
    pub right_size: u16,
    /// Rows.
    pub bottom_size: u16,
    pub database: PanelDock,
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            left_size: 32,
            right_size: 40,
            bottom_size: 12,
            database: PanelDock::Left,
        }
    }
}

/// The `[panels]` table; unset keys keep the value below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct UserPanels {
    pub left_size: Option<SideDockSize>,
    pub right_size: Option<SideDockSize>,
    pub bottom_size: Option<BottomDockSize>,
    pub database: Option<PanelDock>,
}

impl UserPanels {
    #[must_use]
    pub fn apply(&self, below: &Panels) -> Panels {
        Panels {
            left_size: self.left_size.map_or(below.left_size, SideDockSize::get),
            right_size: self.right_size.map_or(below.right_size, SideDockSize::get),
            bottom_size: self
                .bottom_size
                .map_or(below.bottom_size, BottomDockSize::get),
            database: self.database.unwrap_or(below.database),
        }
    }
}

/// The lowest severity an inline diagnostics placement shows, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum Threshold {
    Error,
    Warning,
    Info,
    Hint,
    Off,
}

const THRESHOLDS: [(&str, Threshold); 5] = [
    ("error", Threshold::Error),
    ("warning", Threshold::Warning),
    ("info", Threshold::Info),
    ("hint", Threshold::Hint),
    ("off", Threshold::Off),
];

impl TryFrom<String> for Threshold {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        THRESHOLDS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, value)| *value)
            .ok_or_else(|| {
                format!("{text:?} is not a severity, use error, warning, info, hint or off")
            })
    }
}

/// The `[diagnostics]` settings in effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Diagnostics {
    /// Shown on rows under the primary cursor's line.
    pub cursor_line: Threshold,
    /// Shown on rows under every other line.
    pub other_lines: Threshold,
    /// Shown after a line's text.
    pub end_of_line: Threshold,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            cursor_line: Threshold::Warning,
            other_lines: Threshold::Off,
            end_of_line: Threshold::Warning,
        }
    }
}

/// The `[diagnostics]` table; unset keys keep the value below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct UserDiagnostics {
    pub cursor_line: Option<Threshold>,
    pub other_lines: Option<Threshold>,
    pub end_of_line: Option<Threshold>,
}

impl UserDiagnostics {
    #[must_use]
    pub fn apply(&self, below: &Diagnostics) -> Diagnostics {
        Diagnostics {
            cursor_line: self.cursor_line.unwrap_or(below.cursor_line),
            other_lines: self.other_lines.unwrap_or(below.other_lines),
            end_of_line: self.end_of_line.unwrap_or(below.end_of_line),
        }
    }
}

pub const FONT_SIZE_MIN: f32 = 6.0;
pub const FONT_SIZE_MAX: f32 = 72.0;

/// A font size in logical pixels, within `FONT_SIZE_MIN..=FONT_SIZE_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct FontSize(f32);

impl FontSize {
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f64> for FontSize {
    type Error = String;

    #[allow(clippy::cast_possible_truncation)]
    fn try_from(value: f64) -> Result<Self, String> {
        if (f64::from(FONT_SIZE_MIN)..=f64::from(FONT_SIZE_MAX)).contains(&value) {
            Ok(Self(value as f32))
        } else {
            Err(format!(
                "must be between {FONT_SIZE_MIN} and {FONT_SIZE_MAX}, got {value}"
            ))
        }
    }
}

pub const LINE_HEIGHT_MIN: f32 = 1.0;
pub const LINE_HEIGHT_MAX: f32 = 2.0;
pub const LINE_HEIGHT_DEFAULT: f32 = 1.2;

/// A line height as a factor of the font size, within
/// `LINE_HEIGHT_MIN..=LINE_HEIGHT_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct LineHeight(f32);

impl LineHeight {
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f64> for LineHeight {
    type Error = String;

    #[allow(clippy::cast_possible_truncation)]
    fn try_from(value: f64) -> Result<Self, String> {
        if (f64::from(LINE_HEIGHT_MIN)..=f64::from(LINE_HEIGHT_MAX)).contains(&value) {
            Ok(Self(value as f32))
        } else {
            Err(format!(
                "must be between {LINE_HEIGHT_MIN} and {LINE_HEIGHT_MAX}, got {value}"
            ))
        }
    }
}

pub const SCROLL_LINES_MIN: u8 = 1;
pub const SCROLL_LINES_MAX: u8 = 100;

/// Lines one wheel notch scrolls, within
/// `SCROLL_LINES_MIN..=SCROLL_LINES_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "i64")]
pub struct ScrollLines(u8);

impl ScrollLines {
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<i64> for ScrollLines {
    type Error = String;

    fn try_from(value: i64) -> Result<Self, String> {
        u8::try_from(value)
            .ok()
            .filter(|lines| (SCROLL_LINES_MIN..=SCROLL_LINES_MAX).contains(lines))
            .map(Self)
            .ok_or_else(|| {
                format!("must be between {SCROLL_LINES_MIN} and {SCROLL_LINES_MAX}, got {value}")
            })
    }
}

pub const TRIGGER_LEN_MIN: u8 = 1;
pub const TRIGGER_LEN_MAX: u8 = 10;

/// Word chars before the cursor that start completion, within
/// `TRIGGER_LEN_MIN..=TRIGGER_LEN_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "i64")]
pub struct TriggerLen(u8);

impl TriggerLen {
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<i64> for TriggerLen {
    type Error = String;

    fn try_from(value: i64) -> Result<Self, String> {
        u8::try_from(value)
            .ok()
            .filter(|len| (TRIGGER_LEN_MIN..=TRIGGER_LEN_MAX).contains(len))
            .map(Self)
            .ok_or_else(|| {
                format!("must be between {TRIGGER_LEN_MIN} and {TRIGGER_LEN_MAX}, got {value}")
            })
    }
}

pub const COMPLETION_DELAY_MAX: u16 = 2000;

/// Milliseconds without a key before completion asks, at most
/// `COMPLETION_DELAY_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "i64")]
pub struct CompletionDelay(u16);

impl CompletionDelay {
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<i64> for CompletionDelay {
    type Error = String;

    fn try_from(value: i64) -> Result<Self, String> {
        u16::try_from(value)
            .ok()
            .filter(|delay| *delay <= COMPLETION_DELAY_MAX)
            .map(Self)
            .ok_or_else(|| format!("must be between 0 and {COMPLETION_DELAY_MAX}, got {value}"))
    }
}

/// The colors the UI draws with; the defaults are the built-in Dark theme's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    pub background: Color,
    pub foreground: Color,
    pub current_line: Color,
    pub selection: Color,
    /// Drawn under the selections over every match of the last search.
    pub search_hit: Color,
    pub cursor: Color,
    pub secondary_cursor: Color,
    pub status_background: Color,
    pub status_foreground: Color,
    /// The status line text of a view without focus.
    pub status_inactive_foreground: Color,
    /// The line between side-by-side views.
    pub separator: Color,
    /// The 1 px line around every framed box: the picker, the docks
    /// and the popups.
    pub border: Color,
    /// Diagnostic underlines and gutter signs by severity.
    pub error: Color,
    pub warning: Color,
    pub info: Color,
    pub hint: Color,
    /// The picker's box.
    pub picker_background: Color,
    /// The chars of a picker row the query matched.
    pub picker_match: Color,
    /// Fills the gutter of every view.
    pub gutter_background: Color,
    pub line_number: Color,
    /// The primary cursor's line number in the focused view.
    pub line_number_current: Color,
    /// The scrollbar thumb of a view without focus.
    pub scrollbar: Color,
    pub scrollbar_focused: Color,
    /// Search hit ticks on the scrollbar.
    pub scrollbar_hit: Color,
    /// The box of a popup.
    pub popup_background: Color,
    /// The rows of a panel in a dock.
    pub panel_background: Color,
    /// File type icons in the file pickers: any other file, then
    /// config files such as TOML and SQL, then JSON.
    pub file_icon: Color,
    pub file_icon_config: Color,
    pub file_icon_json: Color,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            background: Color::rgb(0x1e, 0x1f, 0x22),
            foreground: Color::rgb(0xbc, 0xbe, 0xc4),
            current_line: Color::rgb(0x26, 0x28, 0x2e),
            selection: Color::rgb(0x21, 0x42, 0x83),
            search_hit: Color::rgb(0x11, 0x49, 0x57),
            cursor: Color::rgb(0x5a, 0x5d, 0x63),
            secondary_cursor: Color::rgb(0x43, 0x45, 0x4a),
            status_background: Color::rgb(0x2b, 0x2d, 0x30),
            status_foreground: Color::rgb(0x9d, 0xa0, 0xa8),
            status_inactive_foreground: Color::rgb(0x6f, 0x73, 0x7a),
            separator: Color::rgb(0x39, 0x3b, 0x40),
            border: Color::rgb(0x43, 0x45, 0x4a),
            error: Color::rgb(0xf7, 0x54, 0x64),
            warning: Color::rgb(0xf2, 0xc5, 0x5c),
            info: Color::rgb(0x56, 0xa8, 0xf5),
            hint: Color::rgb(0x86, 0x8a, 0x91),
            picker_background: Color::rgb(0x2b, 0x2d, 0x30),
            picker_match: Color::rgb(0x54, 0x8a, 0xf7),
            gutter_background: Color::rgb(0x1e, 0x1f, 0x22),
            line_number: Color::rgb(0x4b, 0x50, 0x59),
            line_number_current: Color::rgb(0xa1, 0xa3, 0xab),
            scrollbar: Color::rgba(0xff, 0xff, 0xff, 0x26),
            scrollbar_focused: Color::rgba(0xff, 0xff, 0xff, 0x4d),
            scrollbar_hit: Color::rgb(0x72, 0xd6, 0xd6),
            popup_background: Color::rgb(0x2b, 0x2d, 0x30),
            panel_background: Color::rgb(0x2b, 0x2d, 0x30),
            file_icon: Color::rgb(0x9d, 0xa0, 0xa8),
            file_icon_config: Color::rgb(0x8c, 0x9b, 0xb0),
            file_icon_json: Color::rgb(0xcb, 0xcb, 0x41),
        }
    }
}

/// Settings in effect: the built-in defaults with the user's values over
/// them.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Config {
    pub log_level: LogLevel,
    pub font_family: String,
    /// Logical pixels.
    pub font_size: f32,
    /// The height of a line as a factor of `font_size`.
    pub line_height: f32,
    pub ligatures: bool,
    /// Whether a selection made in Querion becomes the primary selection
    /// other apps paste with a middle click.
    pub primary_selection: bool,
    /// Whether typing an opening bracket or quote also types its closer.
    pub auto_pairs: bool,
    /// Whether lines wider than a view show on several rows instead of
    /// scrolling sideways.
    pub soft_wrap: bool,
    /// Whether pointer buttons and the wheel do anything.
    pub mouse: bool,
    /// Lines one wheel notch scrolls.
    pub scroll_lines: u8,
    /// Whether typing in insert mode asks for completions by itself.
    pub auto_completion: bool,
    /// Word chars before the cursor that start completion.
    pub completion_trigger_len: u8,
    /// Milliseconds without a key before completion asks.
    pub completion_delay: u16,
    /// Whether a start without a file brings back the project's last
    /// layout.
    pub restore_session: bool,
    /// Whether closing the last open document shows the dashboard
    /// instead of an empty scratch.
    pub dashboard_on_last_close: bool,
    /// Whether saving formats the document first; a language's own
    /// `auto-format` wins.
    pub auto_format: bool,
    pub line_numbers: LineNumbers,
    pub tab_bar: TabBar,
    /// Whether pickers show their keys in a row at the bottom.
    pub picker_hints: bool,
    /// Whether marks are Nerd Font icons rather than text.
    pub icons: bool,
    /// The theme file's name, without `.toml`.
    pub theme: String,
    pub colors: Colors,
    pub panels: Panels,
    pub diagnostics: Diagnostics,
    pub experimental: Experiments,
}

impl Config {
    #[must_use]
    pub fn defaults() -> Self {
        Self {
            log_level: LogLevel::Info,
            font_family: "JetBrains Mono".to_owned(),
            font_size: 11.5,
            line_height: LINE_HEIGHT_DEFAULT,
            ligatures: true,
            primary_selection: true,
            auto_pairs: true,
            soft_wrap: false,
            mouse: true,
            scroll_lines: 3,
            auto_completion: true,
            completion_trigger_len: 2,
            completion_delay: 250,
            restore_session: true,
            dashboard_on_last_close: true,
            auto_format: false,
            line_numbers: LineNumbers::Absolute,
            tab_bar: TabBar::Multiple,
            picker_hints: true,
            icons: true,
            theme: DEFAULT_THEME.to_owned(),
            colors: Colors::default(),
            panels: Panels::default(),
            diagnostics: Diagnostics::default(),
            experimental: Experiments::default(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::defaults()
    }
}

/// The values a `config.toml` sets; unset keys keep the value below.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct UserConfig {
    pub log_level: Option<LogLevel>,
    pub font_family: Option<String>,
    pub font_size: Option<FontSize>,
    pub line_height: Option<LineHeight>,
    pub ligatures: Option<bool>,
    pub primary_selection: Option<bool>,
    pub auto_pairs: Option<bool>,
    pub soft_wrap: Option<bool>,
    pub mouse: Option<bool>,
    pub scroll_lines: Option<ScrollLines>,
    pub auto_completion: Option<bool>,
    pub completion_trigger_len: Option<TriggerLen>,
    pub completion_delay: Option<CompletionDelay>,
    pub restore_session: Option<bool>,
    pub dashboard_on_last_close: Option<bool>,
    pub auto_format: Option<bool>,
    pub line_numbers: Option<LineNumbers>,
    pub tab_bar: Option<TabBar>,
    pub picker_hints: Option<bool>,
    pub icons: Option<bool>,
    pub theme: Option<String>,
    pub colors: Option<UserColors>,
    pub panels: Option<UserPanels>,
    pub diagnostics: Option<UserDiagnostics>,
    /// Unlike every other table, unknown names in it are warnings.
    pub experimental: Option<UserExperiments>,
}

/// The `[colors]` table; unset keys keep the color below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct UserColors {
    pub background: Option<Color>,
    pub foreground: Option<Color>,
    pub current_line: Option<Color>,
    pub selection: Option<Color>,
    pub search_hit: Option<Color>,
    pub cursor: Option<Color>,
    pub secondary_cursor: Option<Color>,
    pub status_background: Option<Color>,
    pub status_foreground: Option<Color>,
    pub status_inactive_foreground: Option<Color>,
    pub separator: Option<Color>,
    pub border: Option<Color>,
    pub error: Option<Color>,
    pub warning: Option<Color>,
    pub info: Option<Color>,
    pub hint: Option<Color>,
    pub picker_background: Option<Color>,
    pub picker_match: Option<Color>,
    pub gutter_background: Option<Color>,
    pub line_number: Option<Color>,
    pub line_number_current: Option<Color>,
    pub scrollbar: Option<Color>,
    pub scrollbar_focused: Option<Color>,
    pub scrollbar_hit: Option<Color>,
    pub popup_background: Option<Color>,
    pub panel_background: Option<Color>,
    pub file_icon: Option<Color>,
    pub file_icon_config: Option<Color>,
    pub file_icon_json: Option<Color>,
}

impl UserColors {
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn apply(&self, below: &Colors) -> Colors {
        Colors {
            background: self.background.unwrap_or(below.background),
            foreground: self.foreground.unwrap_or(below.foreground),
            current_line: self.current_line.unwrap_or(below.current_line),
            selection: self.selection.unwrap_or(below.selection),
            search_hit: self.search_hit.unwrap_or(below.search_hit),
            cursor: self.cursor.unwrap_or(below.cursor),
            secondary_cursor: self.secondary_cursor.unwrap_or(below.secondary_cursor),
            status_background: self.status_background.unwrap_or(below.status_background),
            status_foreground: self.status_foreground.unwrap_or(below.status_foreground),
            status_inactive_foreground: self
                .status_inactive_foreground
                .unwrap_or(below.status_inactive_foreground),
            separator: self.separator.unwrap_or(below.separator),
            border: self.border.unwrap_or(below.border),
            error: self.error.unwrap_or(below.error),
            warning: self.warning.unwrap_or(below.warning),
            info: self.info.unwrap_or(below.info),
            hint: self.hint.unwrap_or(below.hint),
            picker_background: self.picker_background.unwrap_or(below.picker_background),
            picker_match: self.picker_match.unwrap_or(below.picker_match),
            gutter_background: self.gutter_background.unwrap_or(below.gutter_background),
            line_number: self.line_number.unwrap_or(below.line_number),
            line_number_current: self
                .line_number_current
                .unwrap_or(below.line_number_current),
            scrollbar: self.scrollbar.unwrap_or(below.scrollbar),
            scrollbar_focused: self.scrollbar_focused.unwrap_or(below.scrollbar_focused),
            scrollbar_hit: self.scrollbar_hit.unwrap_or(below.scrollbar_hit),
            popup_background: self.popup_background.unwrap_or(below.popup_background),
            panel_background: self.panel_background.unwrap_or(below.panel_background),
            file_icon: self.file_icon.unwrap_or(below.file_icon),
            file_icon_config: self.file_icon_config.unwrap_or(below.file_icon_config),
            file_icon_json: self.file_icon_json.unwrap_or(below.file_icon_json),
        }
    }
}

impl UserConfig {
    /// The file's values with its warnings: every `[experimental]` name
    /// that is no experiment, with its line. `file` only labels them.
    ///
    /// # Errors
    ///
    /// The first syntax error, unknown key or bad value, with its line
    /// and key.
    pub fn parse(source: &str, file: &Path) -> Result<(Self, Vec<ConfigError>), ConfigError> {
        Self::parse_known(source, file, EXPERIMENTS)
    }

    pub(crate) fn parse_known(
        source: &str,
        file: &Path,
        known: &[Experiment],
    ) -> Result<(Self, Vec<ConfigError>), ConfigError> {
        let (user, mut warnings) = parse_retiring::<Self>(source, file, RETIRED)?;
        if let Some(table) = &user.experimental {
            warnings.extend(table.unknown(known, source, file));
        }
        Ok((user, warnings))
    }

    #[must_use]
    pub fn apply(&self, below: &Config) -> Config {
        Config {
            log_level: self.log_level.unwrap_or(below.log_level),
            font_family: self
                .font_family
                .clone()
                .unwrap_or_else(|| below.font_family.clone()),
            font_size: self.font_size.map_or(below.font_size, FontSize::get),
            line_height: self.line_height.map_or(below.line_height, LineHeight::get),
            ligatures: self.ligatures.unwrap_or(below.ligatures),
            primary_selection: self.primary_selection.unwrap_or(below.primary_selection),
            auto_pairs: self.auto_pairs.unwrap_or(below.auto_pairs),
            soft_wrap: self.soft_wrap.unwrap_or(below.soft_wrap),
            mouse: self.mouse.unwrap_or(below.mouse),
            scroll_lines: self
                .scroll_lines
                .map_or(below.scroll_lines, ScrollLines::get),
            auto_completion: self.auto_completion.unwrap_or(below.auto_completion),
            completion_trigger_len: self
                .completion_trigger_len
                .map_or(below.completion_trigger_len, TriggerLen::get),
            completion_delay: self
                .completion_delay
                .map_or(below.completion_delay, CompletionDelay::get),
            restore_session: self.restore_session.unwrap_or(below.restore_session),
            dashboard_on_last_close: self
                .dashboard_on_last_close
                .unwrap_or(below.dashboard_on_last_close),
            auto_format: self.auto_format.unwrap_or(below.auto_format),
            line_numbers: self.line_numbers.unwrap_or(below.line_numbers),
            tab_bar: self.tab_bar.unwrap_or(below.tab_bar),
            picker_hints: self.picker_hints.unwrap_or(below.picker_hints),
            icons: self.icons.unwrap_or(below.icons),
            theme: self.theme.clone().unwrap_or_else(|| below.theme.clone()),
            colors: self
                .colors
                .map_or(below.colors, |colors| colors.apply(&below.colors)),
            panels: self
                .panels
                .map_or(below.panels, |panels| panels.apply(&below.panels)),
            diagnostics: self.diagnostics.map_or(below.diagnostics, |diagnostics| {
                diagnostics.apply(&below.diagnostics)
            }),
            experimental: self.experimental.as_ref().map_or_else(
                || below.experimental.clone(),
                |table| table.apply(&below.experimental),
            ),
        }
    }
}

/// The colors keys that are no longer used: in `[colors]` of
/// `config.toml` and `[ui]` of a theme.
pub(crate) const RETIRED_COLORS: &[&str] = &[
    "mark",
    "tree-guide",
    "markup-heading",
    "markup-code",
    "markup-link",
    "explorer-dir",
    "explorer-error",
    "code-block-1",
    "code-block-2",
    "code-block-3",
    "code-block-4",
    "code-block-scope",
    "jump-label",
    "jump-label-background",
    "jump-label-preview",
    "jump-target",
    "inlay-foreground",
    "inlay-background",
    "file-icon-rust",
    "file-icon-markdown",
    "file-icon-shell",
    "file-icon-python",
    "file-icon-javascript",
    "file-icon-typescript",
    "file-icon-vue",
    "file-icon-html",
    "file-icon-css",
    "file-icon-c",
    "file-icon-go",
    "file-icon-lua",
    "file-icon-php",
    "file-icon-git",
    "file-icon-docker",
    "file-icon-make",
    "file-icon-image",
    "file-icon-archive",
    "file-icon-lock",
    "file-icon-license",
];

/// The `config.toml` keys that are no longer used, by the table they
/// are in (empty for the top level).
const RETIRED: &[(&str, &[&str])] = &[
    (
        "",
        &[
            "code-blocks",
            "color-preview",
            "jump-labels",
            "search-labels",
            "word-completion",
            "path-completion",
            "breadcrumbs",
            "picker-preview",
        ],
    ),
    (
        "panels",
        &["problems", "locations", "preview-panel-selection"],
    ),
    ("colors", RETIRED_COLORS),
];

/// `source` deserialized; an error names its line and the dotted key it
/// is under.
pub(crate) fn parse_toml<T: DeserializeOwned>(source: &str, file: &Path) -> Result<T, ConfigError> {
    parse_retiring(source, file, &[]).map(|(value, _)| value)
}

/// `source` deserialized without the keys of `retired`, by the table
/// they are in, with a warning for each such key it has, in file order.
pub(crate) fn parse_retiring<T: DeserializeOwned>(
    source: &str,
    file: &Path,
    retired: &[(&str, &[&str])],
) -> Result<(T, Vec<ConfigError>), ConfigError> {
    let file: Arc<Path> = Arc::from(file);
    let parsed = DeTable::parse(source).and_then(|mut root| {
        let mut found = Vec::new();
        for (table, keys) in retired {
            let inners: Vec<&mut DeTable<'_>> = if table.is_empty() {
                vec![root.get_mut()]
            } else {
                match root.get_mut().get_mut(*table).map(toml::Spanned::get_mut) {
                    Some(DeValue::Table(inner)) => vec![inner],
                    Some(DeValue::Array(items)) => items
                        .iter_mut()
                        .filter_map(|item| match item.get_mut() {
                            DeValue::Table(inner) => Some(inner),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            };
            for key in inners.into_iter().flat_map(|inner| {
                keys.iter()
                    .filter_map(|key| inner.remove_entry(*key).map(|(key, _)| key))
                    .collect::<Vec<_>>()
            }) {
                let name = key.get_ref();
                let dotted = if table.is_empty() {
                    name.to_string()
                } else {
                    format!("{table}.{name}")
                };
                found.push((line_of(source, key.span().start), dotted));
            }
        }
        found.sort();
        T::deserialize(toml::Deserializer::from(root)).map(|value| (value, found))
    });
    parsed
        .map(|(value, found)| {
            let warnings = found
                .into_iter()
                .map(|(line, key)| {
                    let at = Location {
                        file: Arc::clone(&file),
                        line,
                    };
                    ConfigError::at(&at, format!("{key} is no longer used, ignored"))
                })
                .collect();
            (value, warnings)
        })
        .map_err(|error| toml_error(&file, source, &error))
}

fn toml_error(file: &Arc<Path>, source: &str, error: &toml::de::Error) -> ConfigError {
    let mut config_error = ConfigError::from_toml(file, source, error);
    if let Some(mut path) = error.span().and_then(|span| key_at(source, span.start)) {
        let named = path
            .last()
            .is_some_and(|leaf| config_error.message.contains(&format!("`{leaf}`")));
        if named {
            path.pop();
        }
        if !path.is_empty() {
            config_error.message = format!("{}: {}", path.join("."), config_error.message);
        }
    }
    config_error
}

fn key_at(source: &str, offset: usize) -> Option<Vec<String>> {
    let root = DeTable::parse(source).ok()?;
    let mut path = Vec::new();
    find_key(root.get_ref(), offset, &mut path).then_some(path)
}

fn find_key(table: &DeTable<'_>, offset: usize, path: &mut Vec<String>) -> bool {
    for (key, value) in table {
        path.push(key.get_ref().to_string());
        // A `[table]` header's value span ends at the header, not its body,
        // so tables are searched by their keys before their span.
        if let DeValue::Table(inner) = value.get_ref()
            && find_key(inner, offset, path)
        {
            return true;
        }
        if let DeValue::Array(items) = value.get_ref()
            && items.iter().any(|item| {
                item.get_ref()
                    .as_table()
                    .is_some_and(|inner| find_key(inner, offset, path))
            })
        {
            return true;
        }
        let start = key.span().start;
        let end = key.span().end.max(value.span().end);
        if (start..end).contains(&offset) {
            return true;
        }
        path.pop();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "/c/querion/config.toml";
    const KEYS: &str = "`log-level`, `font-family`, `font-size`, `line-height`, `ligatures`, `primary-selection`, `auto-pairs`, `soft-wrap`, `mouse`, `scroll-lines`, `auto-completion`, `completion-trigger-len`, `completion-delay`, `restore-session`, `dashboard-on-last-close`, `auto-format`, `line-numbers`, `tab-bar`, `picker-hints`, `icons`, `theme`, `colors`, `panels`, `diagnostics`, `experimental`";
    const COLOR_KEYS: &str = "`background`, `foreground`, `current-line`, `selection`, `search-hit`, `cursor`, `secondary-cursor`, `status-background`, `status-foreground`, `status-inactive-foreground`, `separator`, `border`, `error`, `warning`, `info`, `hint`, `picker-background`, `picker-match`, `gutter-background`, `line-number`, `line-number-current`, `scrollbar`, `scrollbar-focused`, `scrollbar-hit`, `popup-background`, `panel-background`, `file-icon`, `file-icon-config`, `file-icon-json`";

    fn parse(source: &str) -> Result<UserConfig, String> {
        match UserConfig::parse(source, Path::new(FILE)) {
            Ok((user, warnings)) => {
                assert_eq!(warnings, [], "{source}");
                Ok(user)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    const KNOWN: &[Experiment] = &[
        Experiment {
            name: "a",
            about: "A.",
        },
        Experiment {
            name: "b",
            about: "B.",
        },
    ];

    fn parse_known(source: &str) -> Result<(Config, Vec<String>), String> {
        let below = Config {
            experimental: Experiments::none(KNOWN),
            ..Config::defaults()
        };
        UserConfig::parse_known(source, Path::new(FILE), KNOWN)
            .map(|(user, warnings)| {
                (
                    user.apply(&below),
                    warnings.iter().map(ToString::to_string).collect(),
                )
            })
            .map_err(|error| error.to_string())
    }

    fn experiments_on(names: &[&str]) -> Experiments {
        let mut experiments = Experiments::none(KNOWN);
        for name in names {
            experiments.set(name, true);
        }
        experiments
    }

    #[test]
    fn experiments_are_off_by_default() {
        assert_eq!(Config::defaults().experimental, Experiments::default());
        let (config, warnings) = parse_known("").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(config.experimental, Experiments::none(KNOWN));
        assert_eq!(warnings, Vec::<String>::new());
        let (config, warnings) = parse_known("[experimental]\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(config.experimental, Experiments::none(KNOWN));
        assert_eq!(warnings, Vec::<String>::new());
    }

    #[test]
    fn experimental_names_turn_experiments_on_and_off() {
        let (config, warnings) =
            parse_known("[experimental]\na = true\nb = false\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(config.experimental, experiments_on(&["a"]));
        assert!(config.experimental.is_on("a"));
        assert!(!config.experimental.is_on("b"));
        assert_eq!(warnings, Vec::<String>::new());
        let (config, _) = parse_known("experimental.b = true\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(config.experimental, experiments_on(&["b"]));
    }

    #[test]
    fn unknown_experiments_are_warnings_and_the_rest_applies() {
        let source = "font-size = 20\n\n[experimental]\nz = true\na = true\ny = false\n\n[colors]\ncursor = \"#ff0000\"\n";
        let (config, warnings) = parse_known(source).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            warnings,
            [
                format!("{FILE}:4: no experimental feature named z, ignored"),
                format!("{FILE}:6: no experimental feature named y, ignored"),
            ]
        );
        assert_eq!(
            config,
            Config {
                font_size: 20.0,
                colors: Colors {
                    cursor: Color::rgb(0xff, 0, 0),
                    ..Colors::default()
                },
                experimental: experiments_on(&["a"]),
                ..Config::defaults()
            }
        );
    }

    #[test]
    fn parse_checks_names_against_the_known_list() {
        let name = "no_such_experiment";
        assert!(EXPERIMENTS.iter().all(|e| e.name != name));
        let (user, warnings) =
            UserConfig::parse(&format!("[experimental]\n{name} = true\n"), Path::new(FILE))
                .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
            [format!(
                "{FILE}:2: no experimental feature named {name}, ignored"
            )]
        );
        assert_eq!(
            user.apply(&Config::defaults()).experimental,
            Experiments::default()
        );
    }

    #[test]
    fn promoted_features_are_no_experiments() {
        let names = [
            "explorer", "git", "git_diff", "git_log", "hex", "ssh", "symbols",
        ];
        assert!(EXPERIMENTS.iter().all(|e| !names.contains(&e.name)));
        let source = names
            .iter()
            .fold(String::from("[experimental]\n"), |mut source, name| {
                source.push_str(name);
                source.push_str(" = true\n");
                source
            });
        let (user, warnings) =
            UserConfig::parse(&source, Path::new(FILE)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
            names
                .iter()
                .zip(2..)
                .map(|(name, line)| format!(
                    "{FILE}:{line}: no experimental feature named {name}, ignored"
                ))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            user.apply(&Config::defaults()).experimental,
            Experiments::default()
        );
    }

    #[test]
    fn experiment_values_must_be_booleans() {
        assert_eq!(
            parse_known("log-level = \"warn\"\n[experimental]\na = 1\n"),
            Err(format!(
                "{FILE}:3: experimental.a: invalid type: integer `1`, expected a boolean"
            ))
        );
        assert_eq!(
            parse_known("[experimental]\nz = \"yes\"\n"),
            Err(format!(
                "{FILE}:2: experimental.z: invalid type: string \"yes\", expected a boolean"
            ))
        );
        assert_eq!(
            parse_known("experimental = 3\n"),
            Err(format!(
                "{FILE}:1: experimental: invalid type: integer `3`, expected a map"
            ))
        );
    }

    #[test]
    fn defaults() {
        let config = Config::defaults();
        assert_eq!(config.log_level, LogLevel::Info);
        assert_eq!(config.font_family, "JetBrains Mono");
        assert!((config.font_size - 11.5).abs() < f32::EPSILON);
        assert!(config.ligatures);
        assert!(config.primary_selection);
        assert!(config.auto_pairs);
        assert!(config.restore_session);
        assert!(config.dashboard_on_last_close);
        assert_eq!(config.line_numbers, LineNumbers::Absolute);
        assert_eq!(config.tab_bar, TabBar::Multiple);
        assert_eq!(config.theme, "dark");
        assert_eq!(Config::default(), config);
    }

    #[test]
    fn default_colors_are_dark() {
        let colors = Config::defaults().colors;
        let hex = [
            colors.background,
            colors.foreground,
            colors.current_line,
            colors.selection,
            colors.search_hit,
            colors.cursor,
            colors.secondary_cursor,
            colors.status_background,
            colors.status_foreground,
            colors.status_inactive_foreground,
            colors.separator,
            colors.border,
            colors.error,
            colors.warning,
            colors.info,
            colors.hint,
            colors.picker_background,
            colors.picker_match,
            colors.gutter_background,
            colors.line_number,
            colors.line_number_current,
            colors.scrollbar,
            colors.scrollbar_focused,
            colors.scrollbar_hit,
        ]
        .map(|color| color.to_string());
        assert_eq!(
            hex,
            [
                "#1e1f22ff",
                "#bcbec4ff",
                "#26282eff",
                "#214283ff",
                "#114957ff",
                "#5a5d63ff",
                "#43454aff",
                "#2b2d30ff",
                "#9da0a8ff",
                "#6f737aff",
                "#393b40ff",
                "#43454aff",
                "#f75464ff",
                "#f2c55cff",
                "#56a8f5ff",
                "#868a91ff",
                "#2b2d30ff",
                "#548af7ff",
                "#1e1f22ff",
                "#4b5059ff",
                "#a1a3abff",
                "#ffffff26",
                "#ffffff4d",
                "#72d6d6ff",
            ]
        );
    }

    #[test]
    fn partial_colors_table_overrides_only_its_keys() {
        let user = parse("[colors]\ncursor = \"#F5E0DC\"\nselection = \"#11223344\"\n");
        let config = user.map(|user| user.apply(&Config::defaults()));
        assert_eq!(
            config,
            Ok(Config {
                colors: Colors {
                    cursor: Color::rgb(0xf5, 0xe0, 0xdc),
                    selection: Color::rgba(0x11, 0x22, 0x33, 0x44),
                    ..Colors::default()
                },
                ..Config::defaults()
            })
        );
    }

    #[test]
    fn every_color_key_sets_its_color() {
        let keys = [
            "background",
            "foreground",
            "current-line",
            "selection",
            "search-hit",
            "cursor",
            "secondary-cursor",
            "status-background",
            "status-foreground",
            "status-inactive-foreground",
            "separator",
            "border",
            "error",
            "warning",
            "info",
            "hint",
            "picker-background",
            "picker-match",
            "gutter-background",
            "line-number",
            "line-number-current",
            "scrollbar",
            "scrollbar-focused",
            "scrollbar-hit",
        ];
        let red = Color::rgb(0xff, 0, 0);
        for key in keys {
            let user = parse(&format!("colors.{key} = \"#ff0000\"\n"));
            let colors = user.map(|user| user.apply(&Config::defaults()).colors);
            let Ok(colors) = colors else {
                panic!("{key}: {colors:?}");
            };
            let fields = [
                colors.background,
                colors.foreground,
                colors.current_line,
                colors.selection,
                colors.search_hit,
                colors.cursor,
                colors.secondary_cursor,
                colors.status_background,
                colors.status_foreground,
                colors.status_inactive_foreground,
                colors.separator,
                colors.border,
                colors.error,
                colors.warning,
                colors.info,
                colors.hint,
                colors.picker_background,
                colors.picker_match,
                colors.gutter_background,
                colors.line_number,
                colors.line_number_current,
                colors.scrollbar,
                colors.scrollbar_focused,
                colors.scrollbar_hit,
            ];
            let set: Vec<_> = keys
                .iter()
                .zip(fields)
                .filter(|(_, color)| *color == red)
                .map(|(name, _)| *name)
                .collect();
            assert_eq!(set, [key], "{key}");
        }
    }

    #[test]
    fn empty_colors_table_changes_nothing() {
        let user = parse("[colors]\n");
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults())),
            Ok(Config::defaults())
        );
    }

    #[test]
    fn bad_color_has_line_and_key() {
        assert_eq!(
            parse("log-level = \"warn\"\n\n[colors]\ncursor = \"#12345\"\n"),
            Err(format!(
                "{FILE}:4: colors.cursor: \"#12345\" is not a color, use #rrggbb or #rrggbbaa"
            ))
        );
        assert_eq!(
            parse("colors.background = 3\n"),
            Err(format!(
                "{FILE}:1: colors.background: invalid type: integer `3`, expected a string"
            ))
        );
        assert_eq!(
            parse("[colors]\nsearch-hit = true\n"),
            Err(format!(
                "{FILE}:2: colors.search-hit: invalid type: boolean `true`, expected a string"
            ))
        );
    }

    #[test]
    fn unknown_color_key_names_the_color_keys() {
        assert_eq!(
            parse("[colors]\ncursor = \"#123456\"\ncaret = \"#123456\"\n"),
            Err(format!(
                "{FILE}:3: colors: unknown field `caret`, expected one of {COLOR_KEYS}"
            ))
        );
    }

    #[test]
    fn the_old_border_keys_are_unknown() {
        for key in ["picker-border", "popup-border"] {
            assert_eq!(
                parse(&format!("[colors]\n{key} = \"#123456\"\n")),
                Err(format!(
                    "{FILE}:2: colors: unknown field `{key}`, expected one of {COLOR_KEYS}"
                ))
            );
        }
    }

    #[test]
    fn colors_of_the_wrong_type_have_line_and_key() {
        assert_eq!(
            parse("colors = 3\n"),
            Err(format!(
                "{FILE}:1: colors: invalid type: integer `3`, expected struct UserColors"
            ))
        );
    }

    #[test]
    fn font_keys_apply_over_the_defaults() {
        let user = parse("font-family = \"Iosevka\"\nfont-size = 13.5\nligatures = false\n");
        let config = user.map(|user| user.apply(&Config::defaults()));
        assert_eq!(
            config,
            Ok(Config {
                font_family: "Iosevka".to_owned(),
                font_size: 13.5,
                ligatures: false,
                ..Config::defaults()
            })
        );
    }

    #[test]
    fn integer_font_size_and_both_ends_are_accepted() {
        for (text, size) in [("16", 16.0), ("6", 6.0), ("72", 72.0), ("6.0", 6.0)] {
            let user = parse(&format!("font-size = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).font_size),
                Ok(size),
                "{text}"
            );
        }
    }

    #[test]
    fn font_size_out_of_range_has_line_and_key() {
        assert_eq!(
            parse("log-level = \"warn\"\n\nfont-size = 200\n"),
            Err(format!(
                "{FILE}:3: font-size: must be between 6 and 72, got 200"
            ))
        );
        assert_eq!(
            parse("font-size = 5.5\n"),
            Err(format!(
                "{FILE}:1: font-size: must be between 6 and 72, got 5.5"
            ))
        );
        assert_eq!(
            parse("font-size = 72.5\n"),
            Err(format!(
                "{FILE}:1: font-size: must be between 6 and 72, got 72.5"
            ))
        );
    }

    #[test]
    fn line_height_defaults_to_today_and_applies_over_it() {
        assert!((Config::defaults().line_height - 1.2).abs() < f32::EPSILON);
        for (text, factor) in [("1.5", 1.5), ("1", 1.0), ("2", 2.0), ("1.0", 1.0)] {
            let user = parse(&format!("line-height = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).line_height),
                Ok(factor),
                "{text}"
            );
        }
    }

    #[test]
    fn line_height_out_of_range_has_line_and_key() {
        assert_eq!(
            parse("font-size = 12\n\nline-height = 2.5\n"),
            Err(format!(
                "{FILE}:3: line-height: must be between 1 and 2, got 2.5"
            ))
        );
        assert_eq!(
            parse("line-height = 0.9\n"),
            Err(format!(
                "{FILE}:1: line-height: must be between 1 and 2, got 0.9"
            ))
        );
        assert_eq!(
            parse("line-height = \"tall\"\n"),
            Err(format!(
                "{FILE}:1: line-height: invalid type: string \"tall\", expected f64"
            ))
        );
    }

    #[test]
    fn font_keys_of_the_wrong_type_have_line_and_key() {
        assert_eq!(
            parse("font-family = 3\n"),
            Err(format!(
                "{FILE}:1: font-family: invalid type: integer `3`, expected a string"
            ))
        );
        assert_eq!(
            parse("font-size = \"big\"\n"),
            Err(format!(
                "{FILE}:1: font-size: invalid type: string \"big\", expected f64"
            ))
        );
        assert_eq!(
            parse("ligatures = \"no\"\n"),
            Err(format!(
                "{FILE}:1: ligatures: invalid type: string \"no\", expected a boolean"
            ))
        );
    }

    #[test]
    fn theme_names_a_theme_file() {
        let user = parse("theme = \"latte\"\n");
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).theme),
            Ok("latte".to_owned())
        );
        assert_eq!(
            parse("theme = 1\n"),
            Err(format!(
                "{FILE}:1: theme: invalid type: integer `1`, expected a string"
            ))
        );
    }

    #[test]
    fn primary_selection_can_be_turned_off() {
        let user = parse("primary-selection = false\n");
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).primary_selection),
            Ok(false)
        );
        assert_eq!(
            parse("\nprimary-selection = \"no\"\n"),
            Err(format!(
                "{FILE}:2: primary-selection: invalid type: string \"no\", expected a boolean"
            ))
        );
    }

    #[test]
    fn mouse_can_be_turned_off() {
        let user = parse("mouse = false\n");
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).mouse),
            Ok(false)
        );
        assert!(Config::defaults().mouse);
        assert_eq!(
            parse("mouse = 1\n"),
            Err(format!(
                "{FILE}:1: mouse: invalid type: integer `1`, expected a boolean"
            ))
        );
    }

    #[test]
    fn panels_keys_apply_over_the_defaults() {
        let panels = Config::defaults().panels;
        assert_eq!(
            (panels.left_size, panels.right_size, panels.bottom_size),
            (32, 40, 12)
        );
        assert_eq!(panels.database, PanelDock::Left);
        let user = parse(
            "[panels]\nleft-size = 12\nright-size = 200\nbottom-size = 3\ndatabase = \"bottom\"\n",
        );
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).panels),
            Ok(Panels {
                left_size: 12,
                right_size: 200,
                bottom_size: 3,
                database: PanelDock::Bottom,
            })
        );
        let user = parse("[panels]\ndatabase = \"right\"\n");
        let panels = user.map(|user| user.apply(&Config::defaults()).panels);
        assert_eq!(
            panels.map(|p| (p.database, p.bottom_size)),
            Ok((PanelDock::Right, 12))
        );
    }

    #[test]
    fn bad_panels_keys_have_line_and_key() {
        for (text, error) in [
            (
                "left-size = 11",
                "panels.left-size: must be between 12 and 200, got 11",
            ),
            (
                "right-size = 201",
                "panels.right-size: must be between 12 and 200, got 201",
            ),
            (
                "bottom-size = 2",
                "panels.bottom-size: must be between 3 and 100, got 2",
            ),
            (
                "bottom-size = 101",
                "panels.bottom-size: must be between 3 and 100, got 101",
            ),
            (
                "database = \"top\"",
                "panels.database: \"top\" is not a dock, use left, right or bottom",
            ),
        ] {
            assert_eq!(
                parse(&format!("[panels]\n{text}\n")),
                Err(format!("{FILE}:2: {error}")),
                "{text}"
            );
        }
        assert!(parse("[panels]\nsize = 3\n").is_err());
    }

    #[test]
    fn diagnostics_thresholds_default_and_apply() {
        assert_eq!(
            Config::defaults().diagnostics,
            Diagnostics {
                cursor_line: Threshold::Warning,
                other_lines: Threshold::Off,
                end_of_line: Threshold::Warning,
            }
        );
        for (word, threshold) in THRESHOLDS {
            let user = parse(&format!(
                "[diagnostics]\ncursor-line = \"{word}\"\nother-lines = \"{word}\"\nend-of-line = \"{word}\"\n"
            ));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).diagnostics),
                Ok(Diagnostics {
                    cursor_line: threshold,
                    other_lines: threshold,
                    end_of_line: threshold,
                }),
                "{word}"
            );
        }
        let user = parse("[diagnostics]\nother-lines = \"hint\"\n");
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).diagnostics),
            Ok(Diagnostics {
                other_lines: Threshold::Hint,
                ..Diagnostics::default()
            })
        );
    }

    #[test]
    fn bad_diagnostics_keys_name_the_severities() {
        assert_eq!(
            parse("[diagnostics]\ncursor-line = \"warn\"\n"),
            Err(format!(
                "{FILE}:2: diagnostics.cursor-line: \"warn\" is not a severity, use error, warning, info, hint or off"
            ))
        );
        assert!(parse("[diagnostics]\nvirtual-lines = \"error\"\n").is_err());
    }

    #[test]
    fn file_icon_colors_take_colors_overrides() {
        let user = parse("[colors]\nfile-icon-json = \"#102030\"\n");
        let colors = user.map(|user| user.apply(&Config::defaults()).colors);
        assert_eq!(
            colors,
            Ok(Colors {
                file_icon_json: Color::rgb(0x10, 0x20, 0x30),
                ..Colors::default()
            })
        );
    }

    #[test]
    fn scroll_lines_takes_one_to_a_hundred() {
        assert_eq!(Config::defaults().scroll_lines, 3);
        for lines in [1, 7, 100] {
            let user = parse(&format!("scroll-lines = {lines}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).scroll_lines),
                Ok(lines)
            );
        }
        for (text, got) in [("0", "0"), ("101", "101"), ("-1", "-1"), ("300", "300")] {
            assert_eq!(
                parse(&format!("\nscroll-lines = {text}\n")),
                Err(format!(
                    "{FILE}:2: scroll-lines: must be between 1 and 100, got {got}"
                ))
            );
        }
        assert_eq!(
            parse("scroll-lines = 2.5\n"),
            Err(format!(
                "{FILE}:1: scroll-lines: invalid type: floating point `2.5`, expected i64"
            ))
        );
    }

    #[test]
    fn completion_keys_have_their_ranges() {
        let defaults = Config::defaults();
        assert!(defaults.auto_completion);
        assert_eq!(
            (defaults.completion_trigger_len, defaults.completion_delay),
            (2, 250)
        );
        let user =
            parse("auto-completion = false\ncompletion-trigger-len = 10\ncompletion-delay = 0\n");
        assert_eq!(
            user.map(|user| {
                let config = user.apply(&defaults);
                (
                    config.auto_completion,
                    config.completion_trigger_len,
                    config.completion_delay,
                )
            }),
            Ok((false, 10, 0))
        );
        assert_eq!(
            parse("completion-delay = 2000\n").map(|user| user.apply(&defaults).completion_delay),
            Ok(2000)
        );
        for (source, error) in [
            (
                "completion-trigger-len = 0",
                "completion-trigger-len: must be between 1 and 10, got 0",
            ),
            (
                "completion-trigger-len = 11",
                "completion-trigger-len: must be between 1 and 10, got 11",
            ),
            (
                "completion-delay = 2001",
                "completion-delay: must be between 0 and 2000, got 2001",
            ),
            (
                "completion-delay = -1",
                "completion-delay: must be between 0 and 2000, got -1",
            ),
        ] {
            assert_eq!(
                parse(&format!("{source}\n")),
                Err(format!("{FILE}:1: {error}"))
            );
        }
    }

    #[test]
    fn picker_hints_can_be_turned_off() {
        let defaults = Config::defaults();
        assert!(defaults.picker_hints);
        let user = parse("picker-hints = false\n");
        assert_eq!(
            user.map(|user| user.apply(&defaults).picker_hints),
            Ok(false)
        );
        assert_eq!(
            parse("picker-hints = \"no\"\n"),
            Err(format!(
                "{FILE}:1: picker-hints: invalid type: string \"no\", expected a boolean"
            ))
        );
    }

    #[test]
    fn icons_can_be_turned_off() {
        assert!(Config::defaults().icons);
        assert_eq!(
            parse("").map(|user| user.apply(&Config::defaults()).icons),
            Ok(true)
        );
        let off = parse("icons = false\n").map(|user| user.apply(&Config::defaults()));
        assert_eq!(off.as_ref().map(|config| config.icons), Ok(false));
        let on = parse("icons = true\n").map(|user| user.apply(&Config::defaults()).icons);
        assert_eq!(on, Ok(true));
        assert_eq!(
            parse("icons = 1\n"),
            Err(format!(
                "{FILE}:1: icons: invalid type: integer `1`, expected a boolean"
            ))
        );
    }

    #[test]
    fn dashboard_on_last_close_can_be_turned_off() {
        for (text, on) in [("false", false), ("true", true)] {
            let user = parse(&format!("dashboard-on-last-close = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).dashboard_on_last_close),
                Ok(on)
            );
        }
        assert_eq!(
            parse("dashboard-on-last-close = \"no\"\n"),
            Err(format!(
                "{FILE}:1: dashboard-on-last-close: invalid type: string \"no\", expected a boolean"
            ))
        );
    }

    #[test]
    fn restore_session_can_be_turned_off() {
        let user = parse("restore-session = false\n");
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).restore_session),
            Ok(false)
        );
        assert_eq!(
            parse("\n\nrestore-session = 1\n"),
            Err(format!(
                "{FILE}:3: restore-session: invalid type: integer `1`, expected a boolean"
            ))
        );
    }

    #[test]
    fn every_line_numbers_value() {
        for (text, value) in LINE_NUMBERS {
            let user = parse(&format!("line-numbers = \"{text}\"\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).line_numbers),
                Ok(value)
            );
        }
        assert_eq!(
            parse("\nline-numbers = \"hybrid\"\n"),
            Err(format!(
                "{FILE}:2: line-numbers: \"hybrid\" is not a line number style, use absolute, relative or off"
            ))
        );
        assert_eq!(
            parse("line-numbers = false\n"),
            Err(format!(
                "{FILE}:1: line-numbers: invalid type: boolean `false`, expected a string"
            ))
        );
    }

    #[test]
    fn every_tab_bar_value() {
        for (text, value) in TAB_BARS {
            let user = parse(&format!("tab-bar = \"{text}\"\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).tab_bar),
                Ok(value)
            );
        }
        assert_eq!(
            parse("log-level = \"warn\"\ntab-bar = \"Always\"\n"),
            Err(format!(
                "{FILE}:2: tab-bar: \"Always\" is not a tab bar mode, use multiple, always or never"
            ))
        );
    }

    #[test]
    fn auto_format_is_off_until_turned_on() {
        assert!(!Config::defaults().auto_format);
        let user = parse("auto-format = true\n");
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).auto_format),
            Ok(true)
        );
        assert_eq!(
            parse("auto-format = 1\n"),
            Err(format!(
                "{FILE}:1: auto-format: invalid type: integer `1`, expected a boolean"
            ))
        );
    }

    #[test]
    fn soft_wrap_is_off_until_turned_on() {
        assert!(!Config::defaults().soft_wrap);
        for (text, on) in [("false", false), ("true", true)] {
            let user = parse(&format!("soft-wrap = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).soft_wrap),
                Ok(on)
            );
        }
        assert_eq!(
            parse("soft-wrap = 1\n"),
            Err(format!(
                "{FILE}:1: soft-wrap: invalid type: integer `1`, expected a boolean"
            ))
        );
    }

    #[test]
    fn retired_keys_warn_and_the_rest_applies() {
        use std::fmt::Write as _;

        let mut source = String::from("font-size = 14\n");
        for key in RETIRED[0].1 {
            let _ = writeln!(source, "{key} = true");
        }
        source.push_str("[panels]\nproblems = \"left\"\nlocations = 3\npreview-panel-selection = false\ndatabase = \"right\"\n");
        source.push_str("[colors]\ncursor = \"#102030\"\n");
        for key in RETIRED_COLORS {
            let _ = writeln!(source, "{key} = \"#ffffff\"");
        }
        let (user, warnings) =
            UserConfig::parse(&source, Path::new(FILE)).unwrap_or_else(|e| panic!("{e}"));
        let config = user.apply(&Config::defaults());
        assert!((config.font_size - 14.0).abs() < f32::EPSILON);
        assert_eq!(config.panels.database, PanelDock::Right);
        assert_eq!(config.colors.cursor, Color::rgb(0x10, 0x20, 0x30));
        let mut expected = Vec::new();
        let mut line = 2;
        for key in RETIRED[0].1 {
            expected.push(format!("{FILE}:{line}: {key} is no longer used, ignored"));
            line += 1;
        }
        line += 1;
        for key in ["problems", "locations", "preview-panel-selection"] {
            expected.push(format!(
                "{FILE}:{line}: panels.{key} is no longer used, ignored"
            ));
            line += 1;
        }
        line += 3;
        for key in RETIRED_COLORS {
            expected.push(format!(
                "{FILE}:{line}: colors.{key} is no longer used, ignored"
            ));
            line += 1;
        }
        assert_eq!(
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            UserConfig::parse("colors.mark = \"#ffffff\"\n", Path::new(FILE))
                .map(|(_, warnings)| warnings.iter().map(ToString::to_string).collect::<Vec<_>>()),
            Ok(vec![format!(
                "{FILE}:1: colors.mark is no longer used, ignored"
            )])
        );
        assert_eq!(
            parse("breadcrumbs = 1\nfont-size = 1\n").map(|_| ()),
            Err(format!(
                "{FILE}:2: font-size: must be between 6 and 72, got 1"
            ))
        );
    }

    #[test]
    fn auto_pairs_can_be_turned_off() {
        for (text, on) in [("false", false), ("true", true)] {
            let user = parse(&format!("auto-pairs = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).auto_pairs),
                Ok(on)
            );
        }
        assert_eq!(
            parse("auto-pairs = \"no\"\n"),
            Err(format!(
                "{FILE}:1: auto-pairs: invalid type: string \"no\", expected a boolean"
            ))
        );
    }

    #[test]
    fn empty_file_changes_nothing() {
        assert_eq!(parse(""), Ok(UserConfig::default()));
        assert_eq!(parse("# nothing\n\n"), Ok(UserConfig::default()));
        assert_eq!(
            UserConfig::default().apply(&Config::defaults()),
            Config::defaults()
        );
    }

    #[test]
    fn every_log_level() {
        for (text, level) in LEVELS {
            let user = parse(&format!("log-level = \"{text}\"\n"));
            assert_eq!(
                user,
                Ok(UserConfig {
                    log_level: Some(level),
                    ..UserConfig::default()
                })
            );
            let applied = user.map(|u| u.apply(&Config::defaults()).log_level);
            assert_eq!(applied, Ok(level));
        }
    }

    #[test]
    fn unknown_key_has_line_and_key() {
        assert_eq!(
            parse("log-level = \"warn\"\n\ncolour = \"red\"\n"),
            Err(format!(
                "{FILE}:3: unknown field `colour`, expected one of {KEYS}"
            ))
        );
    }

    #[test]
    fn wrong_type_has_line_and_key() {
        assert_eq!(
            parse("\nlog-level = 3\n"),
            Err(format!(
                "{FILE}:2: log-level: invalid type: integer `3`, expected a string"
            ))
        );
    }

    #[test]
    fn bad_level_has_line_and_key() {
        assert_eq!(
            parse("log-level = \"loud\"\n"),
            Err(format!(
                "{FILE}:1: log-level: \"loud\" is not a log level, use off, error, warn, info, debug or trace"
            ))
        );
    }

    #[test]
    fn level_is_lower_case() {
        assert_eq!(
            parse("log-level = \"Info\"\n"),
            Err(format!(
                "{FILE}:1: log-level: \"Info\" is not a log level, use off, error, warn, info, debug or trace"
            ))
        );
    }

    #[test]
    fn unknown_table_is_an_unknown_key() {
        let error = parse("[ui]\nfont = \"x\"\n");
        assert_eq!(
            error,
            Err(format!(
                "{FILE}:1: unknown field `ui`, expected one of {KEYS}"
            ))
        );
    }

    #[test]
    fn syntax_error_has_line() {
        assert_eq!(
            parse("log-level = \"warn\"\nlog-level =\n"),
            Err(format!(
                "{FILE}:2: string values must be quoted, expected literal string"
            ))
        );
    }
}

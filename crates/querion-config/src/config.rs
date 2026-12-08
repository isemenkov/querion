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

    #[allow(
        clippy::cast_possible_truncation,
        reason = "the range checked first holds only values an f32 holds"
    )]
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

    #[allow(
        clippy::cast_possible_truncation,
        reason = "the range checked first holds only values an f32 holds"
    )]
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
    /// Under the changed cells, the added rows and the deleted rows of a
    /// result grid, until they are submitted.
    pub grid_changed: Color,
    pub grid_added: Color,
    pub grid_deleted: Color,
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
            grid_changed: Color::rgba(0x37, 0x5f, 0xad, 0x4d),
            grid_added: Color::rgba(0x54, 0x91, 0x59, 0x2e),
            grid_deleted: Color::rgba(0xf7, 0x54, 0x64, 0x1f),
        }
    }
}

/// Settings in effect: the built-in defaults with the user's values over
/// them.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub log_level: LogLevel,
    pub font: Font,
    /// Whether a selection made in Querion becomes the primary selection
    /// other apps paste with a middle click.
    pub primary_selection: bool,
    pub editing: Editing,
    pub mouse: Mouse,
    pub completion: Completion,
    /// Whether a start without a file brings back the project's last
    /// layout.
    pub restore_session: bool,
    /// Whether closing the last open document shows the dashboard
    /// instead of an empty scratch.
    pub dashboard_on_last_close: bool,
    pub ui: Ui,
    /// The theme file's name, without `.toml`.
    pub theme: String,
    pub colors: Colors,
    pub panels: Panels,
    pub diagnostics: Diagnostics,
    pub experimental: Experiments,
}

/// The font text is drawn in.
#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    pub family: String,
    /// Logical pixels.
    pub size: f32,
    /// The height of a line as a factor of `size`.
    pub line_height: f32,
    pub ligatures: bool,
}

/// What typing and saving do to the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Editing {
    /// Whether typing an opening bracket or quote also types its closer.
    pub auto_pairs: bool,
    /// Whether lines wider than a view show on several rows instead of
    /// scrolling sideways.
    pub soft_wrap: bool,
    /// Whether saving formats the document first; a language's own
    /// `auto-format` wins.
    pub auto_format: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mouse {
    /// Whether pointer buttons and the wheel do anything.
    pub enabled: bool,
    /// Lines one wheel notch scrolls.
    pub scroll_lines: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completion {
    /// Whether typing in insert mode asks for completions by itself.
    pub auto: bool,
    /// Word chars before the cursor that start completion.
    pub trigger_len: u8,
    /// Milliseconds without a key before completion asks.
    pub delay: u16,
}

/// What the views, tab bar and pickers show around the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ui {
    pub line_numbers: LineNumbers,
    pub tab_bar: TabBar,
    /// Whether pickers show their keys in a row at the bottom.
    pub picker_hints: bool,
    /// Whether marks are Nerd Font icons rather than text.
    pub icons: bool,
}

impl Config {
    #[must_use]
    pub fn defaults() -> Self {
        Self {
            log_level: LogLevel::Info,
            font: Font {
                family: "JetBrains Mono".to_owned(),
                size: 11.5,
                line_height: LINE_HEIGHT_DEFAULT,
                ligatures: true,
            },
            primary_selection: true,
            editing: Editing {
                auto_pairs: true,
                soft_wrap: false,
                auto_format: false,
            },
            mouse: Mouse {
                enabled: true,
                scroll_lines: 3,
            },
            completion: Completion {
                auto: true,
                trigger_len: 2,
                delay: 250,
            },
            restore_session: true,
            dashboard_on_last_close: true,
            ui: Ui {
                line_numbers: LineNumbers::Absolute,
                tab_bar: TabBar::Multiple,
                picker_hints: true,
                icons: true,
            },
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
    pub grid_changed: Option<Color>,
    pub grid_added: Option<Color>,
    pub grid_deleted: Option<Color>,
}

impl UserColors {
    #[must_use]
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
            grid_changed: self.grid_changed.unwrap_or(below.grid_changed),
            grid_added: self.grid_added.unwrap_or(below.grid_added),
            grid_deleted: self.grid_deleted.unwrap_or(below.grid_deleted),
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
            font: self.font(&below.font),
            primary_selection: self.primary_selection.unwrap_or(below.primary_selection),
            editing: Editing {
                auto_pairs: self.auto_pairs.unwrap_or(below.editing.auto_pairs),
                soft_wrap: self.soft_wrap.unwrap_or(below.editing.soft_wrap),
                auto_format: self.auto_format.unwrap_or(below.editing.auto_format),
            },
            mouse: Mouse {
                enabled: self.mouse.unwrap_or(below.mouse.enabled),
                scroll_lines: self
                    .scroll_lines
                    .map_or(below.mouse.scroll_lines, ScrollLines::get),
            },
            completion: self.completion(below.completion),
            restore_session: self.restore_session.unwrap_or(below.restore_session),
            dashboard_on_last_close: self
                .dashboard_on_last_close
                .unwrap_or(below.dashboard_on_last_close),
            ui: Ui {
                line_numbers: self.line_numbers.unwrap_or(below.ui.line_numbers),
                tab_bar: self.tab_bar.unwrap_or(below.ui.tab_bar),
                picker_hints: self.picker_hints.unwrap_or(below.ui.picker_hints),
                icons: self.icons.unwrap_or(below.ui.icons),
            },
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

    fn font(&self, below: &Font) -> Font {
        Font {
            family: self
                .font_family
                .clone()
                .unwrap_or_else(|| below.family.clone()),
            size: self.font_size.map_or(below.size, FontSize::get),
            line_height: self.line_height.map_or(below.line_height, LineHeight::get),
            ligatures: self.ligatures.unwrap_or(below.ligatures),
        }
    }

    fn completion(&self, below: Completion) -> Completion {
        Completion {
            auto: self.auto_completion.unwrap_or(below.auto),
            trigger_len: self
                .completion_trigger_len
                .map_or(below.trigger_len, TriggerLen::get),
            delay: self
                .completion_delay
                .map_or(below.delay, CompletionDelay::get),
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
mod tests;

use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use toml::de::{DeTable, DeValue};
use unicode_segmentation::UnicodeSegmentation;

use crate::color::Color;
use crate::error::ConfigError;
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

/// What the header row over each pane's text shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum Breadcrumbs {
    /// The directories, the file and the symbols around the cursor.
    #[default]
    Full,
    /// The file and the symbols.
    File,
    /// The symbols alone.
    Symbols,
    /// No header row.
    Off,
}

const BREADCRUMBS: [(&str, Breadcrumbs); 4] = [
    ("full", Breadcrumbs::Full),
    ("file", Breadcrumbs::File),
    ("symbols", Breadcrumbs::Symbols),
    ("off", Breadcrumbs::Off),
];

impl TryFrom<String> for Breadcrumbs {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        BREADCRUMBS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, value)| *value)
            .ok_or_else(|| {
                format!("{text:?} is not a breadcrumbs mode, use full, file, symbols or off")
            })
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
    pub problems: PanelDock,
    pub locations: PanelDock,
    pub database: PanelDock,
    /// Whether moving the selection in a panel shows its place.
    pub preview_panel_selection: bool,
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            left_size: 32,
            right_size: 40,
            bottom_size: 12,
            problems: PanelDock::Bottom,
            locations: PanelDock::Bottom,
            database: PanelDock::Left,
            preview_panel_selection: true,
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
    pub problems: Option<PanelDock>,
    pub locations: Option<PanelDock>,
    pub database: Option<PanelDock>,
    pub preview_panel_selection: Option<bool>,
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
            problems: self.problems.unwrap_or(below.problems),
            locations: self.locations.unwrap_or(below.locations),
            database: self.database.unwrap_or(below.database),
            preview_panel_selection: self
                .preview_panel_selection
                .unwrap_or(below.preview_panel_selection),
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

/// The characters label jumps use by default, in order of preference.
pub const JUMP_LABELS_DEFAULT: &str = "sfnjklhodweimbuyvrgtaqpcxz";

/// The characters label jumps use, in order of preference: at least two,
/// each printable, a grapheme on its own and listed once.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct JumpLabels(Vec<char>);

impl JumpLabels {
    #[must_use]
    pub fn get(&self) -> &[char] {
        &self.0
    }
}

impl TryFrom<String> for JumpLabels {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        let mut labels: Vec<char> = Vec::new();
        for c in value.chars() {
            let shown = c.escape_debug();
            if c.is_control() || c.is_whitespace() {
                return Err(format!("`{shown}` is not a printable character"));
            }
            if format!("a{c}").graphemes(true).count() != 2 {
                return Err(format!("`{shown}` is not a character on its own"));
            }
            if labels.contains(&c) {
                return Err(format!("`{shown}` is listed twice"));
            }
            labels.push(c);
        }
        if labels.len() < 2 {
            return Err(format!(
                "needs at least two characters, got {}",
                labels.len()
            ));
        }
        Ok(Self(labels))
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
    /// A group header row of the git status picker.
    pub picker_group: Color,
    /// The chars of a picker row the query matched.
    pub picker_match: Color,
    /// The lines of a picker's tree rows.
    pub tree_guide: Color,
    /// Fills the gutter of every view.
    pub gutter_background: Color,
    pub line_number: Color,
    /// The primary cursor's line number in the focused view.
    pub line_number_current: Color,
    /// Mark letters in the gutter.
    pub mark: Color,
    /// The scrollbar thumb of a view without focus.
    pub scrollbar: Color,
    pub scrollbar_focused: Color,
    /// Search hit ticks on the scrollbar.
    pub scrollbar_hit: Color,
    /// The box of a popup.
    pub popup_background: Color,
    /// Headings in hover text and documentation.
    pub markup_heading: Color,
    /// Code in hover text and documentation.
    pub markup_code: Color,
    /// Links in hover text and documentation.
    pub markup_link: Color,
    /// The active parameter of a signature.
    pub signature_active: Color,
    /// Directory names in the file explorer.
    pub explorer_dir: Color,
    /// A file explorer row whose typed name cannot be used.
    pub explorer_error: Color,
    /// The rows of a panel in a dock.
    pub panel_background: Color,
    /// The git log graph's branch colors, by color index.
    pub git_lane_1: Color,
    pub git_lane_2: Color,
    pub git_lane_3: Color,
    pub git_lane_4: Color,
    pub git_lane_5: Color,
    pub git_lane_6: Color,
    pub git_lane_7: Color,
    pub git_lane_8: Color,
    /// The fills of ref badges in the git log, by kind.
    pub git_head: Color,
    pub git_branch: Color,
    pub git_remote: Color,
    pub git_tag: Color,
    /// Diff signs in the gutter and on the scrollbar, by kind.
    pub diff_added: Color,
    pub diff_changed: Color,
    pub diff_deleted: Color,
    /// The inline changes: lines and changed words, old and new.
    pub diff_added_background: Color,
    pub diff_added_word: Color,
    pub diff_deleted_background: Color,
    pub diff_deleted_word: Color,
    /// Merge conflicts: their marks, then the backgrounds of their
    /// sides.
    pub conflict: Color,
    pub conflict_ours_background: Color,
    pub conflict_theirs_background: Color,
    pub conflict_base_background: Color,
    /// The tints of code blocks by depth, going back and forth past the
    /// fourth (1 2 3 4 3 2 1 …), and the rule beside the cursor's block.
    pub code_block_1: Color,
    pub code_block_2: Color,
    pub code_block_3: Color,
    pub code_block_4: Color,
    pub code_block_scope: Color,
    /// A label jump's label text, the cell under it, a label shown before
    /// the second character, and the pairs it marks.
    pub jump_label: Color,
    pub jump_label_background: Color,
    pub jump_label_preview: Color,
    pub jump_target: Color,
    /// Under the tabstops of the snippet being filled in.
    pub snippet_tabstop: Color,
    /// Text shown inside lines that is not part of the file, and the box
    /// under it.
    pub inlay_foreground: Color,
    pub inlay_background: Color,
    /// File type icons in the explorer and the file pickers: any other
    /// file, then one color per group of file types.
    pub file_icon: Color,
    pub file_icon_rust: Color,
    pub file_icon_config: Color,
    pub file_icon_json: Color,
    pub file_icon_markdown: Color,
    pub file_icon_shell: Color,
    pub file_icon_python: Color,
    pub file_icon_javascript: Color,
    pub file_icon_typescript: Color,
    pub file_icon_vue: Color,
    pub file_icon_html: Color,
    pub file_icon_css: Color,
    pub file_icon_c: Color,
    pub file_icon_go: Color,
    pub file_icon_lua: Color,
    pub file_icon_php: Color,
    pub file_icon_git: Color,
    pub file_icon_docker: Color,
    pub file_icon_make: Color,
    pub file_icon_image: Color,
    pub file_icon_archive: Color,
    pub file_icon_lock: Color,
    pub file_icon_license: Color,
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
            picker_group: Color::rgb(0x33, 0x35, 0x3a),
            picker_match: Color::rgb(0x54, 0x8a, 0xf7),
            tree_guide: Color::rgb(0x6f, 0x73, 0x7a),
            gutter_background: Color::rgb(0x1e, 0x1f, 0x22),
            line_number: Color::rgb(0x4b, 0x50, 0x59),
            line_number_current: Color::rgb(0xa1, 0xa3, 0xab),
            mark: Color::rgb(0xb1, 0x89, 0xf5),
            scrollbar: Color::rgba(0xff, 0xff, 0xff, 0x26),
            scrollbar_focused: Color::rgba(0xff, 0xff, 0xff, 0x4d),
            scrollbar_hit: Color::rgb(0x72, 0xd6, 0xd6),
            popup_background: Color::rgb(0x2b, 0x2d, 0x30),
            markup_heading: Color::rgb(0xcf, 0x8e, 0x6d),
            markup_code: Color::rgb(0xd5, 0xb7, 0x78),
            markup_link: Color::rgb(0x54, 0x8a, 0xf7),
            signature_active: Color::rgb(0x83, 0xac, 0xfc),
            explorer_dir: Color::rgb(0xdf, 0xe1, 0xe5),
            explorer_error: Color::rgb(0xf7, 0x54, 0x64),
            panel_background: Color::rgb(0x2b, 0x2d, 0x30),
            git_lane_1: Color::rgb(0x54, 0x8a, 0xf7),
            git_lane_2: Color::rgb(0xcf, 0x8e, 0x6d),
            git_lane_3: Color::rgb(0x73, 0xbd, 0x79),
            git_lane_4: Color::rgb(0xc7, 0x7d, 0xbb),
            git_lane_5: Color::rgb(0xf2, 0xc5, 0x5c),
            git_lane_6: Color::rgb(0x2a, 0xac, 0xb8),
            git_lane_7: Color::rgb(0xf7, 0x54, 0x64),
            git_lane_8: Color::rgb(0xfa, 0x7d, 0xb1),
            git_head: Color::rgb(0x73, 0xbd, 0x79),
            git_branch: Color::rgb(0x54, 0x8a, 0xf7),
            git_remote: Color::rgb(0xc7, 0x7d, 0xbb),
            git_tag: Color::rgb(0xf2, 0xc5, 0x5c),
            diff_added: Color::rgb(0x54, 0x91, 0x59),
            diff_changed: Color::rgb(0x37, 0x5f, 0xad),
            diff_deleted: Color::rgb(0xf7, 0x54, 0x64),
            diff_added_background: Color::rgba(0x54, 0x91, 0x59, 0x2e),
            diff_added_word: Color::rgba(0x54, 0x91, 0x59, 0x66),
            diff_deleted_background: Color::rgba(0xf7, 0x54, 0x64, 0x1f),
            diff_deleted_word: Color::rgba(0xf7, 0x54, 0x64, 0x4d),
            conflict: Color::rgb(0xde, 0x6a, 0x66),
            conflict_ours_background: Color::rgba(0x54, 0x8a, 0xf7, 0x1f),
            conflict_theirs_background: Color::rgba(0xc7, 0x7d, 0xbb, 0x1f),
            conflict_base_background: Color::rgba(0x86, 0x8a, 0x91, 0x1a),
            code_block_1: Color::rgba(0xa8, 0xad, 0xb8, 0x0a),
            code_block_2: Color::rgba(0xa8, 0xad, 0xb8, 0x17),
            code_block_3: Color::rgba(0xa8, 0xad, 0xb8, 0x26),
            code_block_4: Color::rgba(0xa8, 0xad, 0xb8, 0x38),
            code_block_scope: Color::rgb(0x86, 0x8a, 0x91),
            jump_label: Color::rgb(0x1e, 0x1f, 0x22),
            jump_label_background: Color::rgb(0xcf, 0x8e, 0x6d),
            jump_label_preview: Color::rgb(0x86, 0x8a, 0x91),
            jump_target: Color::rgba(0xcf, 0x8e, 0x6d, 0x33),
            snippet_tabstop: Color::rgb(0x56, 0xa8, 0xf5),
            inlay_foreground: Color::rgb(0x7a, 0x7e, 0x85),
            inlay_background: Color::rgba(0x21, 0x42, 0x83, 0x4d),
            file_icon: Color::rgb(0x9d, 0xa0, 0xa8),
            file_icon_rust: Color::rgb(0xde, 0xa5, 0x84),
            file_icon_config: Color::rgb(0x8c, 0x9b, 0xb0),
            file_icon_json: Color::rgb(0xcb, 0xcb, 0x41),
            file_icon_markdown: Color::rgb(0x51, 0x9a, 0xba),
            file_icon_shell: Color::rgb(0x89, 0xe0, 0x51),
            file_icon_python: Color::rgb(0xff, 0xbc, 0x03),
            file_icon_javascript: Color::rgb(0xcb, 0xcb, 0x41),
            file_icon_typescript: Color::rgb(0x51, 0x9a, 0xba),
            file_icon_vue: Color::rgb(0x8d, 0xc1, 0x49),
            file_icon_html: Color::rgb(0xe4, 0x4d, 0x26),
            file_icon_css: Color::rgb(0x42, 0xa5, 0xf5),
            file_icon_c: Color::rgb(0x59, 0x9e, 0xff),
            file_icon_go: Color::rgb(0x00, 0xad, 0xd8),
            file_icon_lua: Color::rgb(0x51, 0xa0, 0xcf),
            file_icon_php: Color::rgb(0xa0, 0x74, 0xc4),
            file_icon_git: Color::rgb(0xf1, 0x4c, 0x28),
            file_icon_docker: Color::rgb(0x45, 0x8e, 0xe6),
            file_icon_make: Color::rgb(0x6d, 0x80, 0x86),
            file_icon_image: Color::rgb(0xa0, 0x74, 0xc4),
            file_icon_archive: Color::rgb(0xec, 0xa5, 0x17),
            file_icon_lock: Color::rgb(0xbb, 0xbb, 0xbb),
            file_icon_license: Color::rgb(0xd0, 0xbf, 0x41),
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
    /// Whether document views tint each multi-line block by its depth.
    pub code_blocks: bool,
    /// Whether colors written in a file show a swatch before them.
    pub color_preview: bool,
    /// Whether pointer buttons and the wheel do anything.
    pub mouse: bool,
    /// Lines one wheel notch scrolls.
    pub scroll_lines: u8,
    /// The characters label jumps use, in order of preference.
    pub jump_labels: Vec<char>,
    /// Whether `/` and `?` label the visible matches while typed.
    pub search_labels: bool,
    /// Whether typing in insert mode asks the language server for
    /// completions by itself.
    pub auto_completion: bool,
    /// Word chars before the cursor that start completion.
    pub completion_trigger_len: u8,
    /// Milliseconds without a key before completion asks.
    pub completion_delay: u16,
    /// Whether the completion menu also offers words from the open
    /// documents.
    pub word_completion: bool,
    /// Whether the completion menu offers a directory's entries after a
    /// path such as `./`.
    pub path_completion: bool,
    /// Whether completion menu rows show items as code colored by the
    /// grammar, or labels colored by their kind.
    pub syntax_completion: bool,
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
    pub breadcrumbs: Breadcrumbs,
    /// Whether pickers show the selected row's preview beside the list.
    pub picker_preview: bool,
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
            code_blocks: true,
            color_preview: true,
            mouse: true,
            scroll_lines: 3,
            jump_labels: JUMP_LABELS_DEFAULT.chars().collect(),
            search_labels: false,
            auto_completion: true,
            completion_trigger_len: 2,
            completion_delay: 250,
            word_completion: true,
            path_completion: true,
            syntax_completion: true,
            restore_session: true,
            dashboard_on_last_close: true,
            auto_format: false,
            line_numbers: LineNumbers::Absolute,
            tab_bar: TabBar::Multiple,
            breadcrumbs: Breadcrumbs::Full,
            picker_preview: true,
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
    pub code_blocks: Option<bool>,
    pub color_preview: Option<bool>,
    pub mouse: Option<bool>,
    pub scroll_lines: Option<ScrollLines>,
    pub jump_labels: Option<JumpLabels>,
    pub search_labels: Option<bool>,
    pub auto_completion: Option<bool>,
    pub completion_trigger_len: Option<TriggerLen>,
    pub completion_delay: Option<CompletionDelay>,
    pub word_completion: Option<bool>,
    pub path_completion: Option<bool>,
    pub syntax_completion: Option<bool>,
    pub restore_session: Option<bool>,
    pub dashboard_on_last_close: Option<bool>,
    pub auto_format: Option<bool>,
    pub line_numbers: Option<LineNumbers>,
    pub tab_bar: Option<TabBar>,
    pub breadcrumbs: Option<Breadcrumbs>,
    pub picker_preview: Option<bool>,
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
    pub picker_group: Option<Color>,
    pub picker_match: Option<Color>,
    pub tree_guide: Option<Color>,
    pub gutter_background: Option<Color>,
    pub line_number: Option<Color>,
    pub line_number_current: Option<Color>,
    pub mark: Option<Color>,
    pub scrollbar: Option<Color>,
    pub scrollbar_focused: Option<Color>,
    pub scrollbar_hit: Option<Color>,
    pub popup_background: Option<Color>,
    pub markup_heading: Option<Color>,
    pub markup_code: Option<Color>,
    pub markup_link: Option<Color>,
    pub signature_active: Option<Color>,
    pub explorer_dir: Option<Color>,
    pub explorer_error: Option<Color>,
    pub panel_background: Option<Color>,
    pub git_lane_1: Option<Color>,
    pub git_lane_2: Option<Color>,
    pub git_lane_3: Option<Color>,
    pub git_lane_4: Option<Color>,
    pub git_lane_5: Option<Color>,
    pub git_lane_6: Option<Color>,
    pub git_lane_7: Option<Color>,
    pub git_lane_8: Option<Color>,
    pub git_head: Option<Color>,
    pub git_branch: Option<Color>,
    pub git_remote: Option<Color>,
    pub git_tag: Option<Color>,
    pub diff_added: Option<Color>,
    pub diff_changed: Option<Color>,
    pub diff_deleted: Option<Color>,
    pub diff_added_background: Option<Color>,
    pub diff_added_word: Option<Color>,
    pub diff_deleted_background: Option<Color>,
    pub diff_deleted_word: Option<Color>,
    pub conflict: Option<Color>,
    pub conflict_ours_background: Option<Color>,
    pub conflict_theirs_background: Option<Color>,
    pub conflict_base_background: Option<Color>,
    pub code_block_1: Option<Color>,
    pub code_block_2: Option<Color>,
    pub code_block_3: Option<Color>,
    pub code_block_4: Option<Color>,
    pub code_block_scope: Option<Color>,
    pub jump_label: Option<Color>,
    pub jump_label_background: Option<Color>,
    pub jump_label_preview: Option<Color>,
    pub jump_target: Option<Color>,
    pub snippet_tabstop: Option<Color>,
    pub inlay_foreground: Option<Color>,
    pub inlay_background: Option<Color>,
    pub file_icon: Option<Color>,
    pub file_icon_rust: Option<Color>,
    pub file_icon_config: Option<Color>,
    pub file_icon_json: Option<Color>,
    pub file_icon_markdown: Option<Color>,
    pub file_icon_shell: Option<Color>,
    pub file_icon_python: Option<Color>,
    pub file_icon_javascript: Option<Color>,
    pub file_icon_typescript: Option<Color>,
    pub file_icon_vue: Option<Color>,
    pub file_icon_html: Option<Color>,
    pub file_icon_css: Option<Color>,
    pub file_icon_c: Option<Color>,
    pub file_icon_go: Option<Color>,
    pub file_icon_lua: Option<Color>,
    pub file_icon_php: Option<Color>,
    pub file_icon_git: Option<Color>,
    pub file_icon_docker: Option<Color>,
    pub file_icon_make: Option<Color>,
    pub file_icon_image: Option<Color>,
    pub file_icon_archive: Option<Color>,
    pub file_icon_lock: Option<Color>,
    pub file_icon_license: Option<Color>,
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
            picker_group: self.picker_group.unwrap_or(below.picker_group),
            picker_match: self.picker_match.unwrap_or(below.picker_match),
            tree_guide: self.tree_guide.unwrap_or(below.tree_guide),
            gutter_background: self.gutter_background.unwrap_or(below.gutter_background),
            line_number: self.line_number.unwrap_or(below.line_number),
            line_number_current: self
                .line_number_current
                .unwrap_or(below.line_number_current),
            mark: self.mark.unwrap_or(below.mark),
            scrollbar: self.scrollbar.unwrap_or(below.scrollbar),
            scrollbar_focused: self.scrollbar_focused.unwrap_or(below.scrollbar_focused),
            scrollbar_hit: self.scrollbar_hit.unwrap_or(below.scrollbar_hit),
            popup_background: self.popup_background.unwrap_or(below.popup_background),
            markup_heading: self.markup_heading.unwrap_or(below.markup_heading),
            markup_code: self.markup_code.unwrap_or(below.markup_code),
            markup_link: self.markup_link.unwrap_or(below.markup_link),
            signature_active: self.signature_active.unwrap_or(below.signature_active),
            explorer_dir: self.explorer_dir.unwrap_or(below.explorer_dir),
            explorer_error: self.explorer_error.unwrap_or(below.explorer_error),
            panel_background: self.panel_background.unwrap_or(below.panel_background),
            git_lane_1: self.git_lane_1.unwrap_or(below.git_lane_1),
            git_lane_2: self.git_lane_2.unwrap_or(below.git_lane_2),
            git_lane_3: self.git_lane_3.unwrap_or(below.git_lane_3),
            git_lane_4: self.git_lane_4.unwrap_or(below.git_lane_4),
            git_lane_5: self.git_lane_5.unwrap_or(below.git_lane_5),
            git_lane_6: self.git_lane_6.unwrap_or(below.git_lane_6),
            git_lane_7: self.git_lane_7.unwrap_or(below.git_lane_7),
            git_lane_8: self.git_lane_8.unwrap_or(below.git_lane_8),
            git_head: self.git_head.unwrap_or(below.git_head),
            git_branch: self.git_branch.unwrap_or(below.git_branch),
            git_remote: self.git_remote.unwrap_or(below.git_remote),
            git_tag: self.git_tag.unwrap_or(below.git_tag),
            diff_added: self.diff_added.unwrap_or(below.diff_added),
            diff_changed: self.diff_changed.unwrap_or(below.diff_changed),
            diff_deleted: self.diff_deleted.unwrap_or(below.diff_deleted),
            diff_added_background: self
                .diff_added_background
                .unwrap_or(below.diff_added_background),
            diff_added_word: self.diff_added_word.unwrap_or(below.diff_added_word),
            diff_deleted_background: self
                .diff_deleted_background
                .unwrap_or(below.diff_deleted_background),
            diff_deleted_word: self.diff_deleted_word.unwrap_or(below.diff_deleted_word),
            conflict: self.conflict.unwrap_or(below.conflict),
            conflict_ours_background: self
                .conflict_ours_background
                .unwrap_or(below.conflict_ours_background),
            conflict_theirs_background: self
                .conflict_theirs_background
                .unwrap_or(below.conflict_theirs_background),
            conflict_base_background: self
                .conflict_base_background
                .unwrap_or(below.conflict_base_background),
            code_block_1: self.code_block_1.unwrap_or(below.code_block_1),
            code_block_2: self.code_block_2.unwrap_or(below.code_block_2),
            code_block_3: self.code_block_3.unwrap_or(below.code_block_3),
            code_block_4: self.code_block_4.unwrap_or(below.code_block_4),
            code_block_scope: self.code_block_scope.unwrap_or(below.code_block_scope),
            jump_label: self.jump_label.unwrap_or(below.jump_label),
            jump_label_background: self
                .jump_label_background
                .unwrap_or(below.jump_label_background),
            jump_label_preview: self.jump_label_preview.unwrap_or(below.jump_label_preview),
            jump_target: self.jump_target.unwrap_or(below.jump_target),
            snippet_tabstop: self.snippet_tabstop.unwrap_or(below.snippet_tabstop),
            inlay_foreground: self.inlay_foreground.unwrap_or(below.inlay_foreground),
            inlay_background: self.inlay_background.unwrap_or(below.inlay_background),
            file_icon: self.file_icon.unwrap_or(below.file_icon),
            file_icon_rust: self.file_icon_rust.unwrap_or(below.file_icon_rust),
            file_icon_config: self.file_icon_config.unwrap_or(below.file_icon_config),
            file_icon_json: self.file_icon_json.unwrap_or(below.file_icon_json),
            file_icon_markdown: self.file_icon_markdown.unwrap_or(below.file_icon_markdown),
            file_icon_shell: self.file_icon_shell.unwrap_or(below.file_icon_shell),
            file_icon_python: self.file_icon_python.unwrap_or(below.file_icon_python),
            file_icon_javascript: self
                .file_icon_javascript
                .unwrap_or(below.file_icon_javascript),
            file_icon_typescript: self
                .file_icon_typescript
                .unwrap_or(below.file_icon_typescript),
            file_icon_vue: self.file_icon_vue.unwrap_or(below.file_icon_vue),
            file_icon_html: self.file_icon_html.unwrap_or(below.file_icon_html),
            file_icon_css: self.file_icon_css.unwrap_or(below.file_icon_css),
            file_icon_c: self.file_icon_c.unwrap_or(below.file_icon_c),
            file_icon_go: self.file_icon_go.unwrap_or(below.file_icon_go),
            file_icon_lua: self.file_icon_lua.unwrap_or(below.file_icon_lua),
            file_icon_php: self.file_icon_php.unwrap_or(below.file_icon_php),
            file_icon_git: self.file_icon_git.unwrap_or(below.file_icon_git),
            file_icon_docker: self.file_icon_docker.unwrap_or(below.file_icon_docker),
            file_icon_make: self.file_icon_make.unwrap_or(below.file_icon_make),
            file_icon_image: self.file_icon_image.unwrap_or(below.file_icon_image),
            file_icon_archive: self.file_icon_archive.unwrap_or(below.file_icon_archive),
            file_icon_lock: self.file_icon_lock.unwrap_or(below.file_icon_lock),
            file_icon_license: self.file_icon_license.unwrap_or(below.file_icon_license),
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
        let user: Self = parse_toml(source, file)?;
        let warnings = user
            .experimental
            .as_ref()
            .map_or_default(|table| table.unknown(known, source, file));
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
            code_blocks: self.code_blocks.unwrap_or(below.code_blocks),
            color_preview: self.color_preview.unwrap_or(below.color_preview),
            mouse: self.mouse.unwrap_or(below.mouse),
            scroll_lines: self
                .scroll_lines
                .map_or(below.scroll_lines, ScrollLines::get),
            jump_labels: self
                .jump_labels
                .as_ref()
                .map_or_else(|| below.jump_labels.clone(), |labels| labels.get().to_vec()),
            search_labels: self.search_labels.unwrap_or(below.search_labels),
            auto_completion: self.auto_completion.unwrap_or(below.auto_completion),
            completion_trigger_len: self
                .completion_trigger_len
                .map_or(below.completion_trigger_len, TriggerLen::get),
            completion_delay: self
                .completion_delay
                .map_or(below.completion_delay, CompletionDelay::get),
            word_completion: self.word_completion.unwrap_or(below.word_completion),
            path_completion: self.path_completion.unwrap_or(below.path_completion),
            syntax_completion: self.syntax_completion.unwrap_or(below.syntax_completion),
            restore_session: self.restore_session.unwrap_or(below.restore_session),
            dashboard_on_last_close: self
                .dashboard_on_last_close
                .unwrap_or(below.dashboard_on_last_close),
            auto_format: self.auto_format.unwrap_or(below.auto_format),
            line_numbers: self.line_numbers.unwrap_or(below.line_numbers),
            tab_bar: self.tab_bar.unwrap_or(below.tab_bar),
            breadcrumbs: self.breadcrumbs.unwrap_or(below.breadcrumbs),
            picker_preview: self.picker_preview.unwrap_or(below.picker_preview),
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

/// `source` deserialized; an error names its line and the dotted key it
/// is under.
pub(crate) fn parse_toml<T: DeserializeOwned>(source: &str, file: &Path) -> Result<T, ConfigError> {
    let file: Arc<Path> = Arc::from(file);
    toml::from_str(source).map_err(|error| {
        let mut config_error = ConfigError::from_toml(&file, source, &error);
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
    })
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
    const KEYS: &str = "`log-level`, `font-family`, `font-size`, `line-height`, `ligatures`, `primary-selection`, `auto-pairs`, `soft-wrap`, `code-blocks`, `color-preview`, `mouse`, `scroll-lines`, `jump-labels`, `search-labels`, `auto-completion`, `completion-trigger-len`, `completion-delay`, `word-completion`, `path-completion`, `syntax-completion`, `restore-session`, `dashboard-on-last-close`, `auto-format`, `line-numbers`, `tab-bar`, `breadcrumbs`, `picker-preview`, `picker-hints`, `icons`, `theme`, `colors`, `panels`, `diagnostics`, `experimental`";
    const COLOR_KEYS: &str = "`background`, `foreground`, `current-line`, `selection`, `search-hit`, `cursor`, `secondary-cursor`, `status-background`, `status-foreground`, `status-inactive-foreground`, `separator`, `border`, `error`, `warning`, `info`, `hint`, `picker-background`, `picker-group`, `picker-match`, `tree-guide`, `gutter-background`, `line-number`, `line-number-current`, `mark`, `scrollbar`, `scrollbar-focused`, `scrollbar-hit`, `popup-background`, `markup-heading`, `markup-code`, `markup-link`, `signature-active`, `explorer-dir`, `explorer-error`, `panel-background`, `git-lane-1`, `git-lane-2`, `git-lane-3`, `git-lane-4`, `git-lane-5`, `git-lane-6`, `git-lane-7`, `git-lane-8`, `git-head`, `git-branch`, `git-remote`, `git-tag`, `diff-added`, `diff-changed`, `diff-deleted`, `diff-added-background`, `diff-added-word`, `diff-deleted-background`, `diff-deleted-word`, `conflict`, `conflict-ours-background`, `conflict-theirs-background`, `conflict-base-background`, `code-block-1`, `code-block-2`, `code-block-3`, `code-block-4`, `code-block-scope`, `jump-label`, `jump-label-background`, `jump-label-preview`, `jump-target`, `snippet-tabstop`, `inlay-foreground`, `inlay-background`, `file-icon`, `file-icon-rust`, `file-icon-config`, `file-icon-json`, `file-icon-markdown`, `file-icon-shell`, `file-icon-python`, `file-icon-javascript`, `file-icon-typescript`, `file-icon-vue`, `file-icon-html`, `file-icon-css`, `file-icon-c`, `file-icon-go`, `file-icon-lua`, `file-icon-php`, `file-icon-git`, `file-icon-docker`, `file-icon-make`, `file-icon-image`, `file-icon-archive`, `file-icon-lock`, `file-icon-license`";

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
            colors.picker_group,
            colors.picker_match,
            colors.tree_guide,
            colors.gutter_background,
            colors.line_number,
            colors.line_number_current,
            colors.mark,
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
                "#33353aff",
                "#548af7ff",
                "#6f737aff",
                "#1e1f22ff",
                "#4b5059ff",
                "#a1a3abff",
                "#b189f5ff",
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
            "picker-group",
            "picker-match",
            "tree-guide",
            "gutter-background",
            "line-number",
            "line-number-current",
            "mark",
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
                colors.picker_group,
                colors.picker_match,
                colors.tree_guide,
                colors.gutter_background,
                colors.line_number,
                colors.line_number_current,
                colors.mark,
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
        assert_eq!(
            (panels.problems, panels.locations, panels.database),
            (PanelDock::Bottom, PanelDock::Bottom, PanelDock::Left)
        );
        assert!(panels.preview_panel_selection);
        let user = parse(
            "[panels]\nleft-size = 12\nright-size = 200\nbottom-size = 3\nproblems = \"left\"\nlocations = \"right\"\ndatabase = \"bottom\"\npreview-panel-selection = false\n",
        );
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).panels),
            Ok(Panels {
                left_size: 12,
                right_size: 200,
                bottom_size: 3,
                problems: PanelDock::Left,
                locations: PanelDock::Right,
                database: PanelDock::Bottom,
                preview_panel_selection: false,
            })
        );
        let user = parse("[panels]\nproblems = \"right\"\n");
        let panels = user.map(|user| user.apply(&Config::defaults()).panels);
        assert_eq!(
            panels.map(|p| (p.problems, p.bottom_size)),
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
                "problems = \"top\"",
                "panels.problems: \"top\" is not a dock, use left, right or bottom",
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
    fn jump_labels_take_unique_printable_characters() {
        assert_eq!(
            Config::defaults().jump_labels,
            "sfnjklhodweimbuyvrgtaqpcxz".chars().collect::<Vec<_>>()
        );
        let labels = parse("jump-labels = \"aoeuidhtns\"\n")
            .map(|user| user.apply(&Config::defaults()).jump_labels);
        assert_eq!(labels, Ok("aoeuidhtns".chars().collect()));
        let labels = parse("jump-labels = \"\u{436}\u{4e2d}\"\n")
            .map(|user| user.apply(&Config::defaults()).jump_labels);
        assert_eq!(labels, Ok(vec!['\u{436}', '\u{4e2d}']));
        for (value, error) in [
            ("asdfa", "`a` is listed twice"),
            ("", "needs at least two characters, got 0"),
            ("a", "needs at least two characters, got 1"),
            ("a b", "` ` is not a printable character"),
            ("a\\tb", "`\\t` is not a printable character"),
            ("ae\\u0301", "`\\u{301}` is not a character on its own"),
        ] {
            assert_eq!(
                parse(&format!("jump-labels = \"{value}\"\n")),
                Err(format!("{FILE}:1: jump-labels: {error}")),
                "{value}"
            );
        }
        assert_eq!(
            parse("jump-labels = 3\n"),
            Err(format!(
                "{FILE}:1: jump-labels: invalid type: integer `3`, expected a string"
            ))
        );
    }

    #[test]
    fn jump_colors_take_colors_overrides() {
        let user = parse("[colors]\njump-label = \"#ffffff\"\njump-target = \"#10203040\"\n");
        let colors = user.map(|user| user.apply(&Config::defaults()).colors);
        assert_eq!(
            colors,
            Ok(Colors {
                jump_label: Color::rgb(0xff, 0xff, 0xff),
                jump_target: Color::rgba(0x10, 0x20, 0x30, 0x40),
                ..Colors::default()
            })
        );
    }

    #[test]
    fn file_icon_colors_take_colors_overrides() {
        let user = parse("[colors]\nfile-icon-rust = \"#102030\"\n");
        let colors = user.map(|user| user.apply(&Config::defaults()).colors);
        assert_eq!(
            colors,
            Ok(Colors {
                file_icon_rust: Color::rgb(0x10, 0x20, 0x30),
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
        assert!(defaults.word_completion);
        assert_eq!(
            parse("word-completion = false\n").map(|user| user.apply(&defaults).word_completion),
            Ok(false)
        );
        assert!(defaults.path_completion);
        assert_eq!(
            parse("path-completion = false\n").map(|user| user.apply(&defaults).path_completion),
            Ok(false)
        );
        assert!(defaults.syntax_completion);
        assert_eq!(
            parse("syntax-completion = false\n")
                .map(|user| user.apply(&defaults).syntax_completion),
            Ok(false)
        );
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
    fn picker_preview_and_hints_can_be_turned_off() {
        let defaults = Config::defaults();
        assert!(defaults.picker_preview && defaults.picker_hints);
        let user = parse("picker-preview = false\npicker-hints = false\n");
        assert_eq!(
            user.map(|user| {
                let config = user.apply(&defaults);
                (config.picker_preview, config.picker_hints)
            }),
            Ok((false, false))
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
    fn every_breadcrumbs_value() {
        assert_eq!(Config::defaults().breadcrumbs, Breadcrumbs::Full);
        for (text, value) in BREADCRUMBS {
            let user = parse(&format!("breadcrumbs = \"{text}\"\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).breadcrumbs),
                Ok(value)
            );
        }
        assert_eq!(
            parse("breadcrumbs = \"on\"\n"),
            Err(format!(
                "{FILE}:1: breadcrumbs: \"on\" is not a breadcrumbs mode, use full, file, symbols or off"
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
    fn code_blocks_are_on_until_turned_off() {
        assert!(Config::defaults().code_blocks);
        for (text, on) in [("false", false), ("true", true)] {
            let user = parse(&format!("code-blocks = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).code_blocks),
                Ok(on)
            );
        }
        assert_eq!(
            parse("code-blocks = \"yes\"\n"),
            Err(format!(
                "{FILE}:1: code-blocks: invalid type: string \"yes\", expected a boolean"
            ))
        );
    }

    #[test]
    fn search_labels_are_off_until_turned_on() {
        assert!(!Config::defaults().search_labels);
        for (text, on) in [("false", false), ("true", true)] {
            let user = parse(&format!("search-labels = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).search_labels),
                Ok(on)
            );
        }
        assert_eq!(
            parse("search-labels = \"yes\"\n"),
            Err(format!(
                "{FILE}:1: search-labels: invalid type: string \"yes\", expected a boolean"
            ))
        );
    }

    #[test]
    fn color_preview_is_on_until_turned_off() {
        assert!(Config::defaults().color_preview);
        for (text, on) in [("false", false), ("true", true)] {
            let user = parse(&format!("color-preview = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).color_preview),
                Ok(on)
            );
        }
        assert_eq!(
            parse("color-preview = 1\n"),
            Err(format!(
                "{FILE}:1: color-preview: invalid type: integer `1`, expected a boolean"
            ))
        );
    }

    #[test]
    fn code_block_colors_take_colors_overrides() {
        let user =
            parse("[colors]\ncode-block-2 = \"#10203040\"\ncode-block-scope = \"#ffffff\"\n");
        let colors = user.map(|user| user.apply(&Config::defaults()).colors);
        assert_eq!(
            colors,
            Ok(Colors {
                code_block_2: Color::rgba(0x10, 0x20, 0x30, 0x40),
                code_block_scope: Color::rgb(0xff, 0xff, 0xff),
                ..Colors::default()
            })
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

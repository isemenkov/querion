mod color;
mod config;
mod error;
mod experimental;
pub mod key;
pub mod keymap;
mod languages;
mod theme;

pub use color::Color;
pub use config::{
    COMPLETION_DELAY_MAX, Colors, CompletionDelay, Config, FONT_SIZE_MAX, FONT_SIZE_MIN, FontSize,
    LineNumbers, LogLevel, SCROLL_LINES_MAX, SCROLL_LINES_MIN, ScrollLines, TRIGGER_LEN_MAX,
    TRIGGER_LEN_MIN, TabBar, TriggerLen, UserColors, UserConfig,
};
pub use error::{ConfigError, Location};
pub use experimental::{
    EXPERIMENTAL_PREFIX, EXPERIMENTS, Experiment, Experiments, Synced, UserExperiments, sync,
};
pub use key::{Key, KeyCode, KeyError, KeySequence, Modifiers};
pub use keymap::{Binding, KeymapFile, ModeBindings};
pub use languages::{
    DEFAULT_PAIRS, Formatter, Language, LanguageServer, Languages, PATH_PLACEHOLDER, Pairs,
};
pub use theme::{DEFAULT_THEME, Theme, ThemeFile};

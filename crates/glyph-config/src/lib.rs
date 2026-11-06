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
    Colors, Config, FONT_SIZE_MAX, FONT_SIZE_MIN, FontSize, LineNumbers, LogLevel,
    SCROLL_LINES_MAX, SCROLL_LINES_MIN, ScrollLines, TabBar, UserColors, UserConfig,
};
pub use error::{ConfigError, Location};
pub use experimental::{EXPERIMENTAL_PREFIX, EXPERIMENTS, Experiments, UserExperiments};
pub use key::{Key, KeyCode, KeyError, KeySequence, Modifiers};
pub use keymap::{Binding, KeymapFile, ModeBindings};
pub use languages::{DEFAULT_PAIRS, Language, LanguageServer, Languages, Pairs};
pub use theme::{DEFAULT_THEME, Theme, ThemeFile};

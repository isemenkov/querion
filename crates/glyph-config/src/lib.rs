mod color;
mod config;
mod error;
pub mod key;
pub mod keymap;

pub use color::Color;
pub use config::{
    Colors, Config, FONT_SIZE_MAX, FONT_SIZE_MIN, FontSize, LogLevel, UserColors, UserConfig,
};
pub use error::{ConfigError, Location};
pub use key::{Key, KeyCode, KeyError, KeySequence, Modifiers};
pub use keymap::{Binding, KeymapFile, ModeBindings};

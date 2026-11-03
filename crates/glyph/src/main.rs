mod app;
mod blink;
mod config_files;
mod keys;
mod log_file;
mod paths;
mod sample;
#[cfg(test)]
mod test_dir;
mod workers;

use std::env;
use std::path::PathBuf;
use std::process;
use std::time::Instant;

use glyph_editor::Editor;
use log::{LevelFilter, Log, debug, error, info, warn};

use crate::log_file::{FileLogger, StderrLogger};
use crate::paths::{Paths, PathsError};

fn main() {
    let started = Instant::now();
    let paths = Paths::resolve(|name| env::var_os(name));
    let env_level = init_logging(&paths);
    let editor = Editor::with_builtin_commands();
    let loaded = config_files::load(
        paths.as_ref().ok().map(|paths| paths.config.as_path()),
        editor.registry(),
    );
    for problem in &loaded.problems {
        warn!("{problem}");
    }
    log::set_max_level(log_file::effective_level(
        env_level,
        loaded.config.log_level,
    ));
    if let Ok(paths) = &paths {
        debug!(
            "config dir {}, state dir {}, cache dir {}",
            paths.config.display(),
            paths.state.display(),
            paths.cache.display()
        );
    }
    debug!("keymap has {} bindings", loaded.keymap.len());
    let forced = match app::parse_present_mode(env::var_os("GLYPH_PRESENT_MODE").as_deref()) {
        Ok(mode) => mode,
        Err(value) => {
            warn!("GLYPH_PRESENT_MODE value {value:?} is not mailbox or fifo, ignoring it");
            None
        }
    };
    if let Err(message) = app::run(started, forced, &loaded.config, editor, loaded.keymap) {
        error!("{message}");
        eprintln!("glyph: {message}");
        log::logger().flush();
        process::exit(1);
    }
}

/// Starts logging at the `GLYPH_LOG` level or `info`; returns the
/// `GLYPH_LOG` level if it names one.
fn init_logging(paths: &Result<Paths, PathsError>) -> Option<LevelFilter> {
    let (env_level, bad_level) = match log_file::parse_level(env::var_os("GLYPH_LOG").as_deref()) {
        Ok(level) => (level, None),
        Err(value) => (None, Some(value)),
    };
    let opened = match paths {
        Ok(paths) => open_log_file(paths),
        Err(error) => Err(error.to_string()),
    };
    let (logger, log_path): (Box<dyn Log>, Result<PathBuf, String>) = match opened {
        Ok((logger, path)) => (Box::new(logger), Ok(path)),
        Err(reason) => (Box::new(StderrLogger), Err(reason)),
    };
    if log::set_boxed_logger(logger).is_ok() {
        log::set_max_level(env_level.unwrap_or(LevelFilter::Info));
    }

    if let Some(value) = bad_level {
        warn!("GLYPH_LOG value {value:?} is not a log level, ignoring it");
    }
    match &log_path {
        Ok(path) => info!(
            "glyph {} started, logging to {}",
            env!("CARGO_PKG_VERSION"),
            path.display()
        ),
        Err(reason) => {
            warn!("{reason}, logging to stderr");
            info!("glyph {} started", env!("CARGO_PKG_VERSION"));
        }
    }
    env_level
}

fn open_log_file(paths: &Paths) -> Result<(FileLogger, PathBuf), String> {
    paths
        .ensure_state_dir()
        .map_err(|e| format!("cannot create {}: {e}", paths.state.display()))?;
    let path = paths.log_file();
    FileLogger::open(path.clone(), log_file::MAX_BYTES)
        .map(|logger| (logger, path.clone()))
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

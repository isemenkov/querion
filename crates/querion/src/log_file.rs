use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::time::{SystemTime, UNIX_EPOCH};

use log::{Level, LevelFilter, Log, Metadata, Record};
use querion_config::LogLevel;

pub(crate) const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug)]
pub(crate) struct FileLogger {
    path: PathBuf,
    max_bytes: u64,
    state: Arc<Mutex<State>>,
}

#[derive(Debug)]
struct State {
    file: File,
    size: u64,
}

impl FileLogger {
    pub(crate) fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        let mut state = open_append(&path)?;
        if state.size >= max_bytes {
            state = rotate(&path)?;
        }
        Ok(Self {
            path,
            max_bytes,
            state: Arc::new(Mutex::new(state)),
        })
    }

    /// A writer to the same file for the panic hook.
    pub(crate) fn panic_log(&self) -> PanicLog {
        PanicLog {
            state: Arc::clone(&self.state),
        }
    }

    fn write_line(&self, line: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.file.write_all(line.as_bytes()).is_ok() {
            state.size = state
                .size
                .saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX));
        }
        if state.size >= self.max_bytes
            && let Ok(fresh) = rotate(&self.path)
        {
            *state = fresh;
        }
    }
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        admits(metadata, log::max_level())
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            self.write_line(&format_record(record));
        }
    }

    fn flush(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = state.file.flush();
    }
}

/// Writes `error` lines to the logger's file without waiting: a panic
/// inside `FileLogger::log` holds its lock, and waiting would hang. A line
/// is skipped while the lock is held or poisoned. No rotation.
#[derive(Debug, Clone)]
pub(crate) struct PanicLog {
    state: Arc<Mutex<State>>,
}

impl PanicLog {
    /// False when the line was skipped.
    pub(crate) fn error(&self, target: &str, message: &str) -> bool {
        let mut state = match self.state.try_lock() {
            Ok(state) => state,
            Err(TryLockError::Poisoned(_) | TryLockError::WouldBlock) => return false,
        };
        let line = format_line(
            SystemTime::now(),
            Level::Error,
            process::id(),
            target,
            &format_args!("{message}"),
        );
        let written = state.file.write_all(line.as_bytes()).is_ok();
        if written {
            state.size = state
                .size
                .saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX));
        }
        let _ = state.file.flush();
        written
    }

    #[cfg(test)]
    pub(crate) fn hold<R>(&self, f: impl FnOnce() -> R) -> R {
        let _held = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        f()
    }
}

#[derive(Debug)]
pub(crate) struct StderrLogger;

impl Log for StderrLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        admits(metadata, log::max_level())
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            let _ = io::stderr()
                .lock()
                .write_all(format_record(record).as_bytes());
        }
    }

    fn flush(&self) {
        let _ = io::stderr().flush();
    }
}

/// Records from other crates pass only at `warn` or worse, unless
/// `max` is `trace`.
fn admits(metadata: &Metadata<'_>, max: LevelFilter) -> bool {
    let target = metadata.target();
    let ours =
        target == "querion" || target.starts_with("querion::") || target.starts_with("querion_");
    metadata.level() <= max
        && (ours || metadata.level() <= Level::Warn || max == LevelFilter::Trace)
}

fn open_append(path: &Path) -> io::Result<State> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let size = file.metadata()?.len();
    Ok(State { file, size })
}

fn rotate(path: &Path) -> io::Result<State> {
    let mut previous = path.as_os_str().to_owned();
    previous.push(".1");
    fs::rename(path, previous)?;
    open_append(path)
}

/// `None` when unset or empty.
pub(crate) fn parse_level(value: Option<&OsStr>) -> Result<Option<LevelFilter>, String> {
    match value {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(value) => value
            .to_str()
            .and_then(|text| text.parse().ok())
            .map(Some)
            .ok_or_else(|| value.to_string_lossy().into_owned()),
    }
}

pub(crate) const fn level_filter(level: LogLevel) -> LevelFilter {
    match level {
        LogLevel::Off => LevelFilter::Off,
        LogLevel::Error => LevelFilter::Error,
        LogLevel::Warn => LevelFilter::Warn,
        LogLevel::Info => LevelFilter::Info,
        LogLevel::Debug => LevelFilter::Debug,
        LogLevel::Trace => LevelFilter::Trace,
    }
}

/// `QUERION_LOG` when it names a level, else `log-level`.
pub(crate) const fn effective_level(env: Option<LevelFilter>, config: LogLevel) -> LevelFilter {
    match env {
        Some(level) => level,
        None => level_filter(config),
    }
}

fn format_record(record: &Record<'_>) -> String {
    format_line(
        SystemTime::now(),
        record.level(),
        process::id(),
        record.target(),
        record.args(),
    )
}

fn format_line(
    time: SystemTime,
    level: Level,
    pid: u32,
    target: &str,
    message: &fmt::Arguments<'_>,
) -> String {
    let message = message.to_string();
    let message = message.trim_end_matches(['\n', '\r']);
    format!("{} {level} {pid} {target}: {message}\n", timestamp(time))
}

fn timestamp(time: SystemTime) -> String {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since_epoch.as_secs();
    let (year, month, day) = civil_from_days(secs / 86_400);
    let of_day = secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        of_day / 3600,
        of_day / 60 % 60,
        of_day % 60,
        since_epoch.subsec_millis()
    )
}

// Howard Hinnant's civil_from_days, restricted to days on or after 1970-01-01
// so that all arithmetic stays unsigned.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::time::Duration;

    struct TempDir(TestDir);

    impl TempDir {
        fn new() -> Self {
            Self(TestDir::new("log"))
        }

        fn log(&self) -> PathBuf {
            self.0.path().join("querion.log")
        }

        fn previous(&self) -> PathBuf {
            self.0.path().join("querion.log.1")
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_else(|e| format!("<{e}>"))
    }

    fn at(secs: u64, nanos: u32) -> SystemTime {
        UNIX_EPOCH + Duration::new(secs, nanos)
    }

    fn admitted(target: &str, level: Level, max: LevelFilter) -> bool {
        admits(
            &Metadata::builder().target(target).level(level).build(),
            max,
        )
    }

    #[test]
    fn own_records_follow_the_level() {
        assert!(admitted("querion::app", Level::Debug, LevelFilter::Debug));
        assert!(admitted("querion", Level::Info, LevelFilter::Info));
        assert!(admitted(
            "querion_render::surface",
            Level::Debug,
            LevelFilter::Debug
        ));
        assert!(!admitted("querion::app", Level::Debug, LevelFilter::Info));
        assert!(!admitted("querion::app", Level::Error, LevelFilter::Off));
    }

    #[test]
    fn other_crates_capped_at_warn_below_trace() {
        assert!(!admitted(
            "wgpu_core::device",
            Level::Info,
            LevelFilter::Debug
        ));
        assert!(!admitted("glyphon", Level::Info, LevelFilter::Debug));
        assert!(admitted("naga", Level::Warn, LevelFilter::Info));
        assert!(admitted("winit", Level::Error, LevelFilter::Error));
        assert!(!admitted("naga", Level::Warn, LevelFilter::Error));
    }

    #[test]
    fn other_crates_pass_at_trace() {
        assert!(admitted(
            "wgpu_core::device",
            Level::Info,
            LevelFilter::Trace
        ));
        assert!(admitted("calloop", Level::Trace, LevelFilter::Trace));
    }

    #[test]
    fn timestamp_at_epoch() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn timestamp_on_leap_day() {
        assert_eq!(
            timestamp(at(1_709_164_800 + 13 * 3600 + 5 * 60 + 9, 0)),
            "2024-02-29T13:05:09.000Z"
        );
    }

    #[test]
    fn timestamp_after_century_leap_day() {
        assert_eq!(timestamp(at(951_868_800, 0)), "2000-03-01T00:00:00.000Z");
        assert_eq!(
            timestamp(at(951_868_800 - 86_400, 0)),
            "2000-02-29T00:00:00.000Z"
        );
    }

    #[test]
    fn timestamp_at_end_of_year() {
        assert_eq!(timestamp(at(1_704_067_199, 0)), "2023-12-31T23:59:59.000Z");
        assert_eq!(timestamp(at(1_704_067_200, 0)), "2024-01-01T00:00:00.000Z");
    }

    #[test]
    fn timestamp_truncates_milliseconds() {
        assert_eq!(timestamp(at(1, 999_999_999)), "1970-01-01T00:00:01.999Z");
        assert_eq!(timestamp(at(0, 1_500_000)), "1970-01-01T00:00:00.001Z");
    }

    #[test]
    fn timestamp_before_epoch_is_clamped() {
        assert_eq!(
            timestamp(UNIX_EPOCH - Duration::from_secs(5)),
            "1970-01-01T00:00:00.000Z"
        );
    }

    #[test]
    fn line_has_level_pid_target_and_message() {
        assert_eq!(
            format_line(
                at(0, 0),
                Level::Warn,
                42,
                "querion::x",
                &format_args!("a {}", 1)
            ),
            "1970-01-01T00:00:00.000Z WARN 42 querion::x: a 1\n"
        );
    }

    #[test]
    fn line_ends_with_one_newline() {
        let line = format_line(at(0, 0), Level::Info, 1, "t", &format_args!("m\n\n"));
        assert_eq!(line, "1970-01-01T00:00:00.000Z INFO 1 t: m\n");
    }

    #[test]
    fn parse_every_level() {
        for (text, level) in [
            ("error", LevelFilter::Error),
            ("warn", LevelFilter::Warn),
            ("info", LevelFilter::Info),
            ("debug", LevelFilter::Debug),
            ("trace", LevelFilter::Trace),
            ("off", LevelFilter::Off),
            ("DEBUG", LevelFilter::Debug),
            ("Warn", LevelFilter::Warn),
        ] {
            assert_eq!(
                parse_level(Some(OsStr::new(text))),
                Ok(Some(level)),
                "{text}"
            );
        }
    }

    #[test]
    fn parse_unset_or_empty_is_none() {
        assert_eq!(parse_level(None), Ok(None));
        assert_eq!(parse_level(Some(OsStr::new(""))), Ok(None));
    }

    #[test]
    fn env_level_beats_config_level() {
        assert_eq!(
            effective_level(Some(LevelFilter::Trace), LogLevel::Error),
            LevelFilter::Trace
        );
        assert_eq!(
            effective_level(Some(LevelFilter::Off), LogLevel::Debug),
            LevelFilter::Off
        );
        for (level, filter) in [
            (LogLevel::Off, LevelFilter::Off),
            (LogLevel::Error, LevelFilter::Error),
            (LogLevel::Warn, LevelFilter::Warn),
            (LogLevel::Info, LevelFilter::Info),
            (LogLevel::Debug, LevelFilter::Debug),
            (LogLevel::Trace, LevelFilter::Trace),
        ] {
            assert_eq!(effective_level(None, level), filter);
        }
    }

    #[test]
    fn parse_garbage_returns_the_value() {
        assert_eq!(
            parse_level(Some(OsStr::new("loud"))),
            Err("loud".to_owned())
        );
        assert_eq!(
            parse_level(Some(OsStr::new(" info"))),
            Err(" info".to_owned())
        );
    }

    #[test]
    fn line_is_appended() {
        let dir = TempDir::new();
        let logger = FileLogger::open(dir.log(), MAX_BYTES);
        assert!(logger.is_ok());
        if let Ok(logger) = logger {
            logger.write_line("a\n");
            logger.write_line("b\n");
        }
        assert_eq!(read(&dir.log()), "a\nb\n");
    }

    #[test]
    fn open_keeps_old_content() {
        let dir = TempDir::new();
        assert!(fs::write(dir.log(), "old\n").is_ok());
        if let Ok(logger) = FileLogger::open(dir.log(), MAX_BYTES) {
            logger.write_line("new\n");
        }
        assert_eq!(read(&dir.log()), "old\nnew\n");
        assert!(!dir.previous().exists());
    }

    #[test]
    fn crossing_the_limit_rotates_and_keeps_writing() {
        let dir = TempDir::new();
        if let Ok(logger) = FileLogger::open(dir.log(), 10) {
            logger.write_line("12345678\n");
            assert!(!dir.previous().exists());
            logger.write_line("abc\n");
            assert_eq!(read(&dir.previous()), "12345678\nabc\n");
            assert_eq!(read(&dir.log()), "");
            logger.write_line("x\n");
        }
        assert_eq!(read(&dir.log()), "x\n");
    }

    #[test]
    fn second_rotation_replaces_previous_file() {
        let dir = TempDir::new();
        if let Ok(logger) = FileLogger::open(dir.log(), 4) {
            logger.write_line("one\n");
            logger.write_line("two\n");
            logger.write_line("3\n");
        }
        assert_eq!(read(&dir.previous()), "two\n");
        assert_eq!(read(&dir.log()), "3\n");
    }

    #[test]
    fn open_rotates_a_full_file() {
        let dir = TempDir::new();
        assert!(fs::write(dir.log(), "0123456789").is_ok());
        if let Ok(logger) = FileLogger::open(dir.log(), 10) {
            logger.write_line("new\n");
        }
        assert_eq!(read(&dir.previous()), "0123456789");
        assert_eq!(read(&dir.log()), "new\n");
    }

    #[test]
    fn the_panic_log_writes_to_the_same_file() {
        let dir = TempDir::new();
        let logger = FileLogger::open(dir.log(), MAX_BYTES).unwrap_or_else(|e| panic!("{e}"));
        logger.write_line("a\n");
        let panic_log = logger.panic_log();
        assert!(panic_log.error("querion::panic", "boom\nat x"));
        logger.write_line("b\n");
        let text = read(&dir.log());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.first(), Some(&"a"));
        assert!(lines[1].ends_with(&format!(" ERROR {} querion::panic: boom", process::id())));
        assert_eq!(lines[2..], ["at x", "b"]);
    }

    #[test]
    fn the_panic_log_skips_a_held_or_poisoned_lock() {
        let dir = TempDir::new();
        let logger = FileLogger::open(dir.log(), MAX_BYTES).unwrap_or_else(|e| panic!("{e}"));
        let panic_log = logger.panic_log();
        assert!(!panic_log.hold(|| panic_log.error("t", "held")));
        let other = logger.panic_log();
        let joined = std::thread::spawn(move || {
            other.hold(|| panic!("poison"));
        })
        .join();
        assert!(joined.is_err());
        assert!(!panic_log.error("t", "poisoned"));
        assert_eq!(read(&dir.log()), "");
    }

    #[test]
    fn open_fails_when_the_dir_is_missing() {
        let dir = TempDir::new();
        assert!(
            FileLogger::open(dir.0.path().join("missing").join("querion.log"), MAX_BYTES).is_err()
        );
    }
}

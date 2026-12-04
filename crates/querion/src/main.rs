mod activity;
mod app;
mod askpass;
mod blink;
mod clipboard;
mod config_files;
mod config_watch;
mod database;
mod disk;
mod file;
mod file_op;
mod find;
mod format;
mod git;
mod git_branch;
mod git_commit;
mod git_commit_files;
mod git_conflict;
mod git_diff;
mod git_log;
mod git_reword;
mod git_status;
mod git_sync;
mod grep;
mod instance;
mod keys;
mod laravel;
mod link;
mod list_dir;
mod log_file;
mod logo;
mod lsp;
mod module_path;
mod mouse;
mod package;
mod parse;
mod paths;
mod preview;
mod profile;
mod project;
mod recovery;
mod remote;
mod session;
mod switch;
#[cfg(test)]
mod test_dir;
mod trash;
mod walk;
mod watch;
mod words;
mod workers;

use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::path::{self, Path, PathBuf};
use std::process;
use std::thread;
use std::time::Instant;

use log::{LevelFilter, Log, debug, error, info, warn};
use querion_config::EXPERIMENTS;
use querion_editor::{Editor, ProjectAt, RecentProjects};

use crate::log_file::{FileLogger, PanicLog, StderrLogger};
use crate::paths::{Paths, PathsError};
use crate::recovery::Shared;
use winit::window::ActivationToken;

const USAGE: &str = "usage: querion [--] [FILE | ssh://[USER@]HOST[:PORT][/PATH]]";

fn main() {
    if let Some(socket) = env::var_os(askpass::SOCKET_ENV) {
        process::exit(askpass::helper(&socket, env::args_os().skip(1)));
    }
    let started = Instant::now();
    let activation = project::take_activation_token();
    let (file, target) = match parse_args(env::args_os().skip(1)) {
        Ok(Some(Arg::File(file))) => (Some(file), None),
        Ok(Some(Arg::Target(target))) => (None, Some(target)),
        Ok(None) => (None, None),
        Err(message) => {
            eprintln!("querion: {message}\n{USAGE}");
            process::exit(2);
        }
    };
    let file = match file.map(path::absolute).transpose() {
        Ok(file) => file,
        Err(err) => {
            eprintln!("querion: cannot resolve the file path: {err}");
            process::exit(2);
        }
    };
    let paths = Paths::resolve(|name| env::var_os(name));
    let (env_level, log_path, panic_log) = init_logging(&paths);
    let dir = env::current_dir();
    let authority = target.as_ref().map(remote::authority);
    let instance = dir
        .as_ref()
        .ok()
        .filter(|_| target.is_none())
        .and_then(|dir| join_or_own(dir, file.as_deref(), activation.as_ref()));
    let shared = paths
        .as_ref()
        .ok()
        .map(|paths| Shared::on(paths.recovery_dir(), authority.clone()));
    let groups = lsp::Groups::default();
    recovery::install_hook(
        shared.clone(),
        panic_log,
        thread::current().id(),
        groups.clone(),
    );
    let mut editor = Editor::with_builtin_commands();
    if let Err(err) = laravel::register(&mut editor) {
        warn!("{err}");
    }
    let loaded = load_config(&paths, &mut editor, env_level);
    debug!("keymap has {} bindings", loaded.keymap.len());
    editor.set_languages(laravel::languages(
        &loaded.languages,
        &loaded.settings.config.experimental,
    ));
    editor.set_databases(loaded.databases);
    editor.set_theme_names(loaded.theme_names);
    editor.set_theme_name(loaded.settings.config.theme.clone());
    editor.set_home(env::var_os("HOME").map(PathBuf::from));
    if let Ok(paths) = &paths {
        editor.set_consoles_dir(paths.consoles_dir());
    }
    let root = if target.is_some() {
        None
    } else {
        set_directories(&mut editor, dir)
    };
    let restore = loaded.settings.config.restore_session;
    let session_files = paths.as_ref().ok().map(|paths| {
        let files = session::Files::new(paths, root.as_deref(), restore, file.is_some());
        files.on_target(authority)
    });
    let workspace = load_session(session_files.as_ref(), &mut editor);
    let config = app::ConfigFiles {
        dir: paths.as_ref().ok().map(|paths| paths.config.clone()),
        env_level,
        settings: loaded.settings,
        languages: loaded.languages,
    };
    let run = app::run(
        started,
        forced_present_mode(),
        config,
        editor,
        loaded.keymap,
        file,
        app::StateFiles {
            log: log_path,
            recovery: shared.clone(),
            groups,
            session: session_files,
            workspace,
            activation,
            instance,
            remote: target,
        },
    );
    if let Err(message) = run {
        error!("{message}");
        eprintln!("querion: {message}");
        keep_for_recovery(shared.as_deref());
        log::logger().flush();
        process::exit(1);
    }
}

/// The config files over the defaults, their problems logged and the
/// first one shown, the log level they set, and the experiments list
/// written into `config.toml`.
fn load_config(
    paths: &Result<Paths, PathsError>,
    editor: &mut Editor,
    env_level: Option<LevelFilter>,
) -> config_files::Loaded {
    let loaded = config_files::load(
        paths.as_ref().ok().map(|paths| paths.config.as_path()),
        editor.registry(),
    );
    for problem in &loaded.problems {
        warn!("{problem}");
    }
    if let Some(message) = config_files::startup_message(&loaded.problems) {
        editor.set_message(message);
    }
    log::set_max_level(log_file::effective_level(
        env_level,
        loaded.settings.config.log_level,
    ));
    if let Ok(paths) = paths {
        debug!(
            "config dir {}, state dir {}, cache dir {}",
            paths.config.display(),
            paths.state.display(),
            paths.cache.display()
        );
        match config_files::sync_experiments(&paths.config, &loaded.config_text, EXPERIMENTS) {
            Ok(Some(line)) => info!("{line}"),
            Ok(None) => {}
            Err(problem) => warn!("{problem}"),
        }
    }
    loaded
}

fn forced_present_mode() -> Option<wgpu::PresentMode> {
    app::parse_present_mode(env::var_os("QUERION_PRESENT_MODE").as_deref()).unwrap_or_else(
        |value| {
            warn!("QUERION_PRESENT_MODE value {value:?} is not mailbox or fifo, ignoring it");
            None
        },
    )
}

/// Hands the start to the Querion that owns the project and exits, or
/// owns the project when none does.
fn join_or_own(
    dir: &Path,
    file: Option<&Path>,
    activation: Option<&ActivationToken>,
) -> Option<instance::Listening> {
    let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let files: Vec<PathBuf> = file.map(Path::to_path_buf).into_iter().collect();
    let token = activation.cloned().map(ActivationToken::into_raw);
    let root = walk::project_root(dir);
    match instance::claim(runtime.as_deref(), &root, &files, token.as_deref()) {
        instance::Claim::Joined => {
            log::logger().flush();
            process::exit(0);
        }
        instance::Claim::Own(listening) => Some(listening),
        instance::Claim::Alone => None,
    }
}

/// The working directory and its project root given to the editor; the
/// root, unless the working directory cannot be read.
fn set_directories(editor: &mut Editor, dir: std::io::Result<PathBuf>) -> Option<PathBuf> {
    match dir {
        Ok(dir) => {
            let root = walk::project_root(&dir);
            debug!("project root {}", root.display());
            editor.set_directories(dir, root.clone());
            Some(root)
        }
        Err(err) => {
            warn!("cannot read the working directory: {err}");
            None
        }
    }
}

/// Seeds the editor with the saved history and recent projects, local
/// ones whose directory is gone hidden, and returns the workspace to restore;
/// what could not be read joins the start-up message.
fn load_session(
    files: Option<&session::Files>,
    editor: &mut Editor,
) -> Option<querion_editor::Workspace> {
    let loaded = session::load(files?);
    if let Some(history) = loaded.history {
        editor.seed_history(history);
    }
    if let Some(projects) = loaded.projects {
        let hidden = gone_projects(&projects);
        editor.seed_projects(&projects, hidden);
    }
    if !loaded.problems.is_empty() {
        let problems = loaded.problems.join("; ");
        let message = match editor.message() {
            Some(before) => format!("{before}; {problems}"),
            None => problems,
        };
        editor.set_message(message);
    }
    loaded.workspace
}

/// The local projects whose root is no directory; remote ones are never
/// looked up, a host being down meaning no gone project.
fn gone_projects(projects: &RecentProjects) -> BTreeSet<ProjectAt> {
    projects
        .projects
        .iter()
        .filter(|project| !project.at.is_remote() && !project.at.root.is_dir())
        .map(|project| project.at.clone())
        .collect()
}

/// After a fatal error: writes what the snapshot has not written yet and
/// keeps the session's files for the next start.
fn keep_for_recovery(recovery: Option<&Shared>) {
    let Some(shared) = recovery else {
        return;
    };
    match shared.keep() {
        Ok(0) => {}
        Ok(kept) => {
            info!("{kept} unsaved documents kept for recovery");
            eprintln!("querion: unsaved changes kept for recovery");
        }
        Err(err) => {
            error!("cannot write recovery files: {err}");
            eprintln!("querion: cannot write recovery files: {err}");
        }
    }
}

/// What the command line names.
#[derive(Debug, PartialEq, Eq)]
enum Arg {
    File(PathBuf),
    Target(querion_remote::Target),
}

/// The one optional file path or `ssh://` target; `--` ends options, so
/// a file may start with `-`.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Option<Arg>, String> {
    let mut found = None;
    let mut options = true;
    for arg in args {
        if options && arg == "--" {
            options = false;
            continue;
        }
        if options && arg.as_encoded_bytes().starts_with(b"-") {
            return Err(format!("unknown option {}", arg.to_string_lossy()));
        }
        if found.is_some() {
            return Err("only one file can be opened".to_owned());
        }
        let bytes = arg.as_encoded_bytes();
        found = Some(if querion_remote::is_target(bytes) {
            let target = querion_remote::Target::parse(bytes)
                .map_err(|err| format!("{}: {err}", arg.to_string_lossy()))?;
            Arg::Target(target)
        } else {
            Arg::File(PathBuf::from(arg))
        });
    }
    Ok(found)
}

/// Starts logging at the `QUERION_LOG` level or `info`; returns the
/// `QUERION_LOG` level if it names one, and the log file and its panic
/// writer unless logging went to stderr.
fn init_logging(
    paths: &Result<Paths, PathsError>,
) -> (Option<LevelFilter>, Option<PathBuf>, Option<PanicLog>) {
    let (env_level, bad_level) = match log_file::parse_level(env::var_os("QUERION_LOG").as_deref())
    {
        Ok(level) => (level, None),
        Err(value) => (None, Some(value)),
    };
    let opened = match paths {
        Ok(paths) => open_log_file(paths),
        Err(error) => Err(error.to_string()),
    };
    let (logger, log_path, panic_log): (Box<dyn Log>, Result<PathBuf, String>, _) = match opened {
        Ok((logger, path)) => {
            let panic_log = logger.panic_log();
            (Box::new(logger), Ok(path), Some(panic_log))
        }
        Err(reason) => (Box::new(StderrLogger), Err(reason), None),
    };
    if log::set_boxed_logger(logger).is_ok() {
        log::set_max_level(env_level.unwrap_or(LevelFilter::Info));
    }

    if let Some(value) = bad_level {
        warn!("QUERION_LOG value {value:?} is not a log level, ignoring it");
    }
    match &log_path {
        Ok(path) => info!(
            "querion {} started, logging to {}",
            env!("CARGO_PKG_VERSION"),
            path.display()
        ),
        Err(reason) => {
            warn!("{reason}, logging to stderr");
            info!("querion {} started", env!("CARGO_PKG_VERSION"));
        }
    }
    (env_level, log_path.ok(), panic_log)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<PathBuf>, String> {
        parse_args(args.iter().map(OsString::from)).map(|arg| {
            arg.map(|arg| match arg {
                Arg::File(file) => file,
                Arg::Target(target) => panic!("{target} is not a file"),
            })
        })
    }

    #[test]
    fn no_arguments_open_no_file() {
        assert_eq!(parse(&[]), Ok(None));
        assert_eq!(parse(&["--"]), Ok(None));
    }

    #[test]
    fn one_path_is_the_file() {
        assert_eq!(parse(&["a.txt"]), Ok(Some(PathBuf::from("a.txt"))));
        assert_eq!(parse(&["--", "-x"]), Ok(Some(PathBuf::from("-x"))));
        assert_eq!(parse(&["--", "--"]), Ok(Some(PathBuf::from("--"))));
        assert_eq!(parse(&["a", "--"]), Ok(Some(PathBuf::from("a"))));
    }

    #[test]
    fn ssh_urls_are_targets_and_other_paths_files() {
        let parsed = parse_args(["ssh://me@box:2222/srv"].map(OsString::from));
        let Ok(Some(Arg::Target(target))) = parsed else {
            panic!("{parsed:?}");
        };
        assert_eq!(target.authority(), "ssh://me@box:2222");
        assert_eq!(parse(&["./ssh://x"]), Ok(Some(PathBuf::from("./ssh://x"))));
        assert_eq!(
            parse_args(["ssh://"].map(OsString::from)),
            Err("ssh://: the target names no host".to_owned())
        );
    }

    #[test]
    fn options_and_extra_paths_are_errors() {
        assert_eq!(parse(&["-x"]), Err("unknown option -x".to_owned()));
        assert_eq!(parse(&["--help"]), Err("unknown option --help".to_owned()));
        assert_eq!(
            parse(&["a", "b"]),
            Err("only one file can be opened".to_owned())
        );
        assert_eq!(
            parse(&["--", "a", "b"]),
            Err("only one file can be opened".to_owned())
        );
    }

    #[test]
    fn only_local_projects_whose_root_is_gone_are_hidden() {
        let dir = crate::test_dir::TestDir::new("gone-projects");
        let mut projects = RecentProjects::default();
        let here = ProjectAt::local(dir.path().to_path_buf());
        let gone = ProjectAt::local(dir.path().join("gone"));
        let remote = ProjectAt::remote("ssh://box".to_owned(), dir.path().join("gone"));
        for (n, at) in [&here, &gone, &remote].into_iter().enumerate() {
            projects.touch(at.clone(), n as u64);
        }
        assert_eq!(gone_projects(&projects), BTreeSet::from([gone]));
    }
}

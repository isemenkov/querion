//! Recent projects on the binary's side: which project an opened file
//! belongs to, and starting a Glyph in another one.

use std::env;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime};

use glyph_editor::Editor;
use log::warn;
use winit::platform::startup_notify;
use winit::window::ActivationToken;

/// How long a start waits for the compositor's activation token before
/// it goes without one.
pub(crate) const TOKEN_WAIT: Duration = Duration::from_millis(500);
const TOKEN_VAR: &str = "XDG_ACTIVATION_TOKEN";

/// The token a launcher or a parent Glyph left for this window, taken out
/// of the environment so no child inherits it.
///
/// Changes the environment: call it before any other thread starts.
pub(crate) fn take_activation_token() -> Option<ActivationToken> {
    let token = env::var(TOKEN_VAR).ok().filter(|token| !token.is_empty());
    startup_notify::reset_activation_token_env();
    token.map(ActivationToken::from_raw)
}

/// The project a document opened at `file` records: the nearest ancestor
/// holding `.git`; else the session's root when the file lies under it
/// and it is neither empty, `/` nor `home`.
pub(crate) fn recorded_root(
    file: &Path,
    session_root: &Path,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(repo) = repository_of(file) {
        return Some(repo.to_path_buf());
    }
    let usable = !session_root.as_os_str().is_empty()
        && session_root != Path::new("/")
        && home.is_none_or(|home| session_root != home);
    (usable && file.starts_with(session_root)).then(|| session_root.to_path_buf())
}

/// The nearest ancestor of `file`'s directory holding `.git`.
fn repository_of(file: &Path) -> Option<&Path> {
    file.parent()?
        .ancestors()
        .find(|dir| dir.join(".git").exists())
}

/// `file` as a location reference shows it: relative to its repository's
/// root, else to `working` when under it, else whole; not UTF-8 lossy,
/// as the text goes to other programs.
pub(crate) fn location_path(file: &Path, working: &Path) -> String {
    let shown = repository_of(file)
        .or_else(|| (!working.as_os_str().is_empty()).then_some(working))
        .and_then(|root| file.strip_prefix(root).ok())
        .unwrap_or(file);
    shown.to_string_lossy().into_owned()
}

/// Now in Unix seconds; 0 before the epoch.
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether a Glyph started in `root` would be this one, the owner of
/// `own`: its project root is the same.
pub(crate) fn is_own(root: &Path, own: &Path) -> bool {
    crate::walk::project_root(root) == own
}

/// Whether this Glyph quits once another one started: nothing with a
/// path open and nothing modified.
pub(crate) fn replaced(editor: &Editor) -> bool {
    editor
        .documents()
        .all(|(_, doc)| doc.path().is_none() && !doc.is_modified())
}

/// `program` with no arguments in `root`, without input or output, in a
/// process group of its own so a signal to this one's group spares it,
/// given `token` to take the focus with.
pub(crate) fn command(program: &Path, root: &Path, token: Option<&str>) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    if let Some(token) = token {
        command.env(TOKEN_VAR, token);
    }
    command
}

/// Starts the command; a thread of its own waits for it so it never
/// stays a zombie.
///
/// # Errors
///
/// The spawn's.
pub(crate) fn start(mut command: Command) -> io::Result<()> {
    let mut child = command.spawn()?;
    let waiter = thread::Builder::new()
        .name("glyph-child".to_owned())
        .spawn(move || {
            if let Err(err) = child.wait() {
                warn!("cannot wait for the started Glyph: {err}");
            }
        });
    if let Err(err) = waiter {
        warn!("cannot wait for the started Glyph: {err}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::ffi::OsStrExt as _;
    use std::time::Instant;

    use glyph_core::Rope;
    use glyph_editor::{FileText, Mode, Place};

    use super::*;
    use crate::test_dir::TestDir;

    fn make(path: &Path) {
        fs::create_dir_all(path).unwrap_or_else(|err| panic!("{err}"));
    }

    #[test]
    fn a_root_inside_this_glyph_s_project_is_its_own() {
        let dir = TestDir::new("project");
        let repo = dir.path().join("repo");
        make(&repo.join(".git"));
        make(&repo.join("src"));
        make(&dir.path().join("other"));
        assert!(is_own(&repo, &repo));
        assert!(is_own(&repo.join("src"), &repo));
        assert!(!is_own(&dir.path().join("other"), &repo));
    }

    #[test]
    fn a_file_in_a_repository_records_the_repository() {
        let dir = TestDir::new("project");
        let repo = dir.path().join("repo");
        make(&repo.join(".git"));
        make(&repo.join("src"));
        let file = repo.join("src/main.rs");
        assert_eq!(recorded_root(&file, dir.path(), None), Some(repo.clone()));
        assert_eq!(
            recorded_root(&file, Path::new("/elsewhere"), None),
            Some(repo)
        );
        let worktree = dir.path().join("worktree");
        make(&worktree);
        fs::write(worktree.join(".git"), "gitdir: /x\n").unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            recorded_root(&worktree.join("a"), Path::new("/elsewhere"), None),
            Some(worktree)
        );
    }

    #[test]
    fn a_file_under_a_plain_root_records_the_root() {
        let dir = TestDir::new("project");
        let root = dir.path().join("plain");
        make(&root.join("sub"));
        assert_eq!(
            recorded_root(&root.join("sub/a.txt"), &root, None),
            Some(root.clone())
        );
        assert_eq!(
            recorded_root(&root.join("a.txt"), &root, Some(dir.path())),
            Some(root)
        );
    }

    #[test]
    fn a_location_is_relative_to_the_repository_then_the_working_directory() {
        let dir = TestDir::new("project");
        let repo = dir.path().join("repo");
        make(&repo.join(".git"));
        make(&repo.join("src"));
        let plain = dir.path().join("plain");
        make(&plain.join("sub"));
        assert_eq!(
            location_path(&repo.join("src/main.rs"), &plain),
            "src/main.rs"
        );
        assert_eq!(
            location_path(&repo.join("src/main.rs"), &repo.join("src")),
            "src/main.rs"
        );
        assert_eq!(location_path(&plain.join("sub/a.txt"), &plain), "sub/a.txt");
        let outside = dir.path().join("other/b.txt");
        assert_eq!(location_path(&outside, &plain), outside.to_string_lossy());
        assert_eq!(
            location_path(&plain.join("a.txt"), Path::new("")),
            plain.join("a.txt").to_string_lossy()
        );
        let odd = plain.join(OsStr::from_bytes(b"x\xffy.txt"));
        assert_eq!(location_path(&odd, &plain), "x\u{fffd}y.txt");
    }

    #[test]
    fn home_slash_and_outside_record_nothing() {
        let dir = TestDir::new("project");
        let home = dir.path().join("home");
        make(&home);
        assert_eq!(
            recorded_root(&home.join("notes.txt"), &home, Some(&home)),
            None
        );
        assert_eq!(
            recorded_root(Path::new("/etc/hosts"), Path::new("/"), None),
            None
        );
        assert_eq!(
            recorded_root(Path::new("/etc/hosts"), &home, Some(&home)),
            None
        );
        assert_eq!(recorded_root(&dir.path().join("a.txt"), &home, None), None);
        assert_eq!(recorded_root(&home.join("a"), Path::new(""), None), None);
    }

    #[test]
    fn only_an_untouched_scratch_or_sample_is_replaced() {
        let mut editor = Editor::with_builtin_commands();
        assert!(replaced(&editor));
        editor.open_document(Rope::from_str("sample\n"), None);
        assert!(replaced(&editor));
        editor.set_mode(Mode::Insert);
        assert_eq!(editor.insert_text("x", Instant::now()), Ok(true));
        assert!(!replaced(&editor));
        let mut editor = Editor::with_builtin_commands();
        editor.open_file(
            PathBuf::from("/p/a.txt"),
            FileText::new(Rope::from_str("a\n")),
            Place::Focused,
        );
        assert!(!replaced(&editor));
    }

    #[test]
    fn the_command_runs_in_the_root_with_the_token_and_no_arguments() {
        let root = Path::new("/r");
        let with = command(Path::new("/bin/glyph"), root, Some("tok"));
        assert_eq!(with.get_program(), "/bin/glyph");
        assert_eq!(with.get_args().count(), 0);
        assert_eq!(with.get_current_dir(), Some(root));
        let envs: Vec<_> = with.get_envs().collect();
        assert_eq!(
            envs,
            [(
                std::ffi::OsStr::new(TOKEN_VAR),
                Some(std::ffi::OsStr::new("tok"))
            )]
        );
        assert_eq!(
            command(Path::new("/bin/glyph"), root, None)
                .get_envs()
                .count(),
            0
        );
    }

    #[test]
    fn a_started_child_sees_its_root_and_token() {
        let dir = TestDir::new("project");
        let mut child = command(Path::new("/bin/sh"), dir.path(), Some("tok-1"));
        child.args([
            "-c",
            "printf '%s %s' \"$(pwd)\" \"$XDG_ACTIVATION_TOKEN\" > out.tmp && mv out.tmp out",
        ]);
        start(child).unwrap_or_else(|err| panic!("{err}"));
        let out = dir.path().join("out");
        let until = Instant::now() + Duration::from_secs(10);
        while !out.exists() {
            assert!(Instant::now() < until, "the child wrote nothing");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            fs::read_to_string(&out).ok(),
            Some(format!("{} tok-1", dir.path().display()))
        );
    }

    #[test]
    fn a_missing_program_fails_to_start() {
        let dir = TestDir::new("project");
        let missing = dir.path().join("gone");
        assert!(start(command(&missing, dir.path(), None)).is_err());
    }
}

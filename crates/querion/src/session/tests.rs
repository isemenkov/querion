use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use querion_core::Rope;
use querion_editor::{FileText, Place, SESSION_VERSION, SavedLayout};

use super::*;
use crate::recovery::{CAP, PAUSE};
use crate::test_dir::TestDir;

fn paths(dir: &TestDir) -> Paths {
    Paths {
        config: dir.path().join("config"),
        state: dir.path().join("state"),
        cache: dir.path().join("cache"),
    }
}

fn files(dir: &TestDir) -> Files {
    Files::new(&paths(dir), Some(Path::new("/p")), true, false)
}

fn workspace_file(files: &Files) -> PathBuf {
    files
        .workspace
        .as_ref()
        .map_or_else(|| panic!("no workspace file"), |(file, _)| file.clone())
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).map_or_else(
        |err| panic!("{}: {err}", path.display()),
        |meta| meta.permissions().mode() & 0o777,
    )
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("{err}"))
        .map(|entry| {
            entry
                .unwrap_or_else(|err| panic!("{err}"))
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))
        .unwrap_or_else(|err| panic!("{err}"));
    fs::write(path, text).unwrap_or_else(|err| panic!("{err}"));
}

fn editor_on(path: &str) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from("/p"), PathBuf::from("/p"));
    editor.open_file(
        PathBuf::from(path),
        FileText::new(Rope::from_str("text\n")),
        Place::Focused,
    );
    editor
}

fn history(commands: &[&str]) -> History {
    History {
        version: SESSION_VERSION,
        commands: commands.iter().map(|&c| c.to_owned()).collect(),
        ..History::default()
    }
}

fn run_history(commands: &[&str]) -> RunHistory {
    RunHistory {
        history: history(commands),
        set_registers: BTreeSet::new(),
    }
}

fn written<T: DeserializeOwned>(path: &Path) -> T {
    read::<T>(path)
        .unwrap_or_else(|err| panic!("{err}"))
        .unwrap_or_else(|| panic!("no {}", path.display()))
}

fn job(dir: &TestDir, seq: u64, commands: &[&str], workspace: Plan) -> SessionWrite {
    let files = files(dir);
    SessionWrite {
        written: Arc::default(),
        seq,
        history_file: files.history.clone(),
        history: run_history(commands),
        projects_file: files.projects.clone(),
        projects: RunProjects::default(),
        workspace: Some((workspace_file(&files), workspace)),
    }
}

#[test]
fn the_key_is_fnv_1a_64() {
    assert_eq!(key(Path::new("")), "cbf29ce484222325");
    assert_eq!(key(Path::new("a")), "af63dc4c8601ec8c");
    assert_eq!(key(Path::new("foobar")), "85944171f73967e8");
}

#[test]
fn a_remote_root_keys_apart_from_the_same_local_path() {
    let root = Path::new("/srv/app");
    assert_eq!(key_in(None, root), key(root));
    assert_ne!(key_in(Some("ssh://box"), root), key(root));
    assert_ne!(
        key_in(Some("ssh://box"), root),
        key_in(Some("ssh://other"), root)
    );
}

#[test]
fn the_workspace_is_kept_only_when_restoring_without_a_file() {
    let dir = TestDir::new("session");
    let paths = paths(&dir);
    let root = Path::new("/p");
    let kept = Files::new(&paths, Some(root), true, false);
    assert_eq!(kept.history, paths.state.join("history.json"));
    assert_eq!(
        kept.workspace,
        Some((
            paths
                .state
                .join("sessions")
                .join(format!("{}.json", key(root))),
            root.to_path_buf()
        ))
    );
    assert_eq!(Files::new(&paths, Some(root), false, false).workspace, None);
    assert_eq!(Files::new(&paths, Some(root), true, true).workspace, None);
    assert_eq!(Files::new(&paths, None, true, false).workspace, None);
}

#[test]
fn restore_session_set_later_decides_whether_the_workspace_is_kept() {
    let dir = TestDir::new("session");
    let paths = paths(&dir);
    let root = Path::new("/p");
    let kept = Files::new(&paths, Some(root), true, false).workspace;
    let mut files = Files::new(&paths, Some(root), false, false);
    files.set_restore(true);
    assert_eq!(files.workspace, kept);
    files.set_restore(false);
    assert_eq!(files.workspace, None);
    let mut given = Files::new(&paths, Some(root), true, true);
    given.set_restore(true);
    assert_eq!(given.workspace, None);
}

#[test]
fn load_without_files_is_empty() {
    let dir = TestDir::new("session");
    let loaded = load(&files(&dir));
    assert_eq!(loaded.history, None);
    assert_eq!(loaded.workspace, None);
    assert_eq!(loaded.problems, Vec::<String>::new());
}

#[test]
fn load_reads_what_a_quit_wrote() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let editor = editor_on("/p/a.txt");
    let mut saver = Saver::new(Some(files.clone()));
    let job = saver.quit(&editor).unwrap_or_else(|| panic!("no job"));
    job.run().unwrap_or_else(|err| panic!("{err}"));
    let loaded = load(&files);
    assert_eq!(loaded.problems, Vec::<String>::new());
    assert_eq!(loaded.workspace, editor.session());
    assert!(matches!(
        loaded.workspace.map(|ws| ws.windows[0].layout.clone()),
        Some(SavedLayout::View(_))
    ));
    assert_eq!(loaded.history, Some(editor.history_state().merge(None)));
}

#[test]
fn a_workspace_of_another_root_is_none() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let mut editor = editor_on("/q/a.txt");
    editor.set_directories(PathBuf::from("/q"), PathBuf::from("/q"));
    let bytes = serde_json::to_vec(&editor.session()).unwrap_or_else(|err| panic!("{err}"));
    let file = workspace_file(&files);
    write(&file, &String::from_utf8_lossy(&bytes));
    let loaded = load(&files);
    assert_eq!(loaded.workspace, None);
    assert_eq!(loaded.problems, Vec::<String>::new());
}

#[test]
fn bad_files_are_told_and_left() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let file = workspace_file(&files);
    write(&files.history, "{not json");
    write(&file, r#"{"version":2,"layout":[]}"#);
    let loaded = load(&files);
    assert_eq!(loaded.history, None);
    assert_eq!(loaded.workspace, None);
    assert_eq!(loaded.problems.len(), 2);
    assert!(
        loaded.problems[0].starts_with("cannot read the saved history: "),
        "{:?}",
        loaded.problems
    );
    assert_eq!(
        loaded.problems[1],
        "cannot read the saved session: version 2 is not 1"
    );
    assert!(files.history.exists() && file.exists());
    write(&file, r#"{"version":1,"root":"/p"}"#);
    let loaded = load(&files);
    assert!(loaded.problems[1].starts_with("cannot read the saved session: missing field"));
}

#[test]
fn a_write_makes_private_dirs_and_files_and_leaves_no_temp() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let file = workspace_file(&files);
    job(&dir, 1, &["w"], Plan::Write(b"{}".to_vec()))
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    let state = paths(&dir).state;
    assert_eq!(mode(&state), 0o700);
    assert_eq!(mode(&state.join("sessions")), 0o700);
    assert_eq!(mode(&files.history), 0o600);
    assert_eq!(mode(&file), 0o600);
    assert_eq!(names(&state), ["history.json", "sessions"]);
    assert_eq!(
        names(&state.join("sessions")),
        [format!("{}.json", key(Path::new("/p")))]
    );
    job(&dir, 1, &["q"], Plan::Write(b"{\"x\":1}".to_vec()))
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(fs::read_to_string(&file).ok().as_deref(), Some("{\"x\":1}"));
    assert_eq!(names(&state), ["history.json", "sessions"]);
    let merged: History = written(&files.history);
    assert_eq!(merged.commands, ["w", "q"]);
}

#[test]
fn a_failed_write_leaves_no_temp() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let file = workspace_file(&files);
    fs::create_dir_all(file.join("in-the-way")).unwrap_or_else(|err| panic!("{err}"));
    let result = job(&dir, 1, &["w"], Plan::Write(b"{}".to_vec())).run();
    assert!(result.is_err());
    assert_eq!(
        names(&paths(&dir).state.join("sessions")),
        [format!("{}.json", key(Path::new("/p")))]
    );
    assert!(!files.history.exists());
}

#[test]
fn no_workspace_removes_the_file_and_leave_keeps_it() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let file = workspace_file(&files);
    write(&file, "{}");
    job(&dir, 1, &[], Plan::Leave)
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(file.exists());
    job(&dir, 1, &[], Plan::Remove)
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(!file.exists());
    job(&dir, 1, &[], Plan::Remove)
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from("/p"), PathBuf::from("/p"));
    write(&file, "{}");
    let mut saver = Saver::new(Some(files));
    saver
        .quit(&editor)
        .unwrap_or_else(|| panic!("no job"))
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(!file.exists());
}

#[test]
fn the_history_merges_with_what_another_querion_wrote() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let other = RunHistory {
        history: History {
            registers: BTreeMap::from([('a', vec!["theirs".to_owned()])]),
            ..history(&["x", "y"])
        },
        set_registers: BTreeSet::from(['a']),
    };
    let bytes = serde_json::to_vec(&other.merge(None)).unwrap_or_else(|err| panic!("{err}"));
    write(&files.history, &String::from_utf8_lossy(&bytes));
    job(&dir, 1, &["y", "z"], Plan::Leave)
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    let merged: History = written(&files.history);
    assert_eq!(merged.commands, ["x", "y", "z"]);
    assert_eq!(
        merged.registers,
        BTreeMap::from([('a', vec!["theirs".to_owned()])])
    );
}

#[test]
fn visits_are_added_to_the_file_once_however_often_it_is_written() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let visit = |count: f64, last: u64| Visit {
        path: PathBuf::from("/p/a.rs"),
        count,
        last,
    };
    let other = RunHistory {
        history: History {
            frecency: vec![visit(4.0, 10)],
            ..history(&[])
        },
        set_registers: BTreeSet::new(),
    };
    let bytes = serde_json::to_vec(&other.merge(None)).unwrap_or_else(|err| panic!("{err}"));
    write(&files.history, &String::from_utf8_lossy(&bytes));
    let first = SessionWrite {
        history: RunHistory {
            history: History {
                frecency: vec![visit(1.0, 20)],
                ..history(&[])
            },
            set_registers: BTreeSet::new(),
        },
        ..job(&dir, 1, &[], Plan::Leave)
    };
    first.run().unwrap_or_else(|err| panic!("{err}"));
    let second = SessionWrite {
        seq: 2,
        history: RunHistory {
            history: History {
                frecency: vec![visit(3.0, 30)],
                ..history(&[])
            },
            set_registers: BTreeSet::new(),
        },
        ..first.clone()
    };
    second.run().unwrap_or_else(|err| panic!("{err}"));
    second.run().unwrap_or_else(|err| panic!("{err}"));
    let merged: History = written(&files.history);
    assert_eq!(merged.frecency, [visit(7.0, 30)]);
}

#[test]
fn an_older_job_running_late_writes_nothing() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let newer = job(&dir, 2, &["new"], Plan::Write(b"\"new\"".to_vec()));
    let older = SessionWrite {
        seq: 1,
        history: run_history(&["old"]),
        workspace: Some((workspace_file(&files), Plan::Write(b"\"old\"".to_vec()))),
        ..newer.clone()
    };
    newer.run().unwrap_or_else(|err| panic!("{err}"));
    older.run().unwrap_or_else(|err| panic!("{err}"));
    let merged: History = written(&files.history);
    assert_eq!(merged.commands, ["new"]);
    assert_eq!(
        fs::read_to_string(workspace_file(&files)).ok().as_deref(),
        Some("\"new\"")
    );
}

#[test]
fn the_saver_waits_for_input_and_a_pause() {
    let dir = TestDir::new("session");
    let editor = editor_on("/p/a.txt");
    let mut saver = Saver::new(Some(files(&dir)));
    let t0 = Instant::now();
    assert_eq!(saver.deadline(), None);
    assert!(saver.start(&editor, t0 + CAP * 2).is_none());
    saver.input(t0);
    saver.input(t0 + Duration::from_secs(1));
    assert_eq!(saver.deadline(), Some(t0 + Duration::from_secs(1) + PAUSE));
    assert!(saver.start(&editor, t0 + PAUSE).is_none());
    let job = saver.start(&editor, t0 + Duration::from_secs(1) + PAUSE);
    assert!(job.is_some());
    assert_eq!(saver.deadline(), None);
    saver.input(t0 + Duration::from_secs(6));
    assert_eq!(saver.deadline(), None);
    assert!(saver.start(&editor, t0 + CAP).is_none());
    assert_eq!(saver.finish(Ok(())), None);
    assert_eq!(saver.deadline(), Some(t0 + Duration::from_secs(6) + PAUSE));
    assert!(saver.start(&editor, t0 + CAP).is_none());
    assert_eq!(saver.deadline(), None);
}

#[test]
fn steady_input_writes_at_the_cap() {
    let dir = TestDir::new("session");
    let mut saver = Saver::new(Some(files(&dir)));
    let t0 = Instant::now();
    for n in 0..100 {
        saver.input(t0 + Duration::from_secs(n));
    }
    assert_eq!(saver.deadline(), Some(t0 + CAP));
}

#[test]
fn a_change_after_a_write_is_written_again() {
    let dir = TestDir::new("session");
    let mut editor = editor_on("/p/a.txt");
    let mut saver = Saver::new(Some(files(&dir)));
    let t0 = Instant::now();
    saver.input(t0);
    assert!(saver.start(&editor, t0 + PAUSE).is_some());
    saver.finish(Ok(()));
    editor.open_file(
        PathBuf::from("/p/b.txt"),
        FileText::new(Rope::from_str("b\n")),
        Place::Focused,
    );
    saver.input(t0 + CAP);
    assert!(saver.start(&editor, t0 + CAP + PAUSE).is_some());
}

#[test]
fn a_failure_is_told_once_and_retried_after_input() {
    let dir = TestDir::new("session");
    let editor = editor_on("/p/a.txt");
    let mut saver = Saver::new(Some(files(&dir)));
    let t0 = Instant::now();
    saver.input(t0);
    assert!(saver.start(&editor, t0 + PAUSE).is_some());
    assert_eq!(
        saver.finish(Err("disk full".to_owned())),
        Some("cannot save the session: disk full".to_owned())
    );
    assert_eq!(saver.deadline(), None);
    saver.input(t0 + CAP);
    assert!(saver.start(&editor, t0 + CAP + PAUSE).is_some());
    assert_eq!(saver.finish(Err("disk full".to_owned())), None);
}

#[test]
fn without_files_nothing_is_written() {
    let editor = editor_on("/p/a.txt");
    let mut saver = Saver::new(None);
    let t0 = Instant::now();
    saver.input(t0);
    assert_eq!(saver.deadline(), None);
    assert!(saver.start(&editor, t0 + CAP).is_none());
    assert!(saver.quit(&editor).is_none());
}

#[test]
fn a_file_argument_writes_the_history_only() {
    let dir = TestDir::new("session");
    let paths = paths(&dir);
    let files = Files::new(&paths, Some(Path::new("/p")), true, true);
    let editor = editor_on("/p/a.txt");
    Saver::new(Some(files))
        .quit(&editor)
        .unwrap_or_else(|| panic!("no job"))
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(paths.history_file().exists());
    assert!(!paths.sessions_dir().exists());
}

fn recent(entries: &[(&str, u64)]) -> RecentProjects {
    let mut projects = RecentProjects::default();
    for &(root, time) in entries.iter().rev() {
        projects.touch(querion_editor::ProjectAt::local(PathBuf::from(root)), time);
    }
    projects
}

fn projects_job(dir: &TestDir, run: &RunProjects) -> SessionWrite {
    SessionWrite {
        projects: run.clone(),
        ..job(dir, 1, &[], Plan::Leave)
    }
}

#[test]
fn the_projects_are_written_private_even_with_a_file_argument() {
    let dir = TestDir::new("session");
    let paths = paths(&dir);
    let files = Files::new(&paths, Some(Path::new("/p")), true, true);
    assert_eq!(files.projects, paths.state.join("projects.json"));
    let mut editor = editor_on("/p/a.txt");
    editor.touch_project(querion_editor::ProjectAt::local(PathBuf::from("/p")), 7);
    Saver::new(Some(files.clone()))
        .quit(&editor)
        .unwrap_or_else(|| panic!("no job"))
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(mode(&paths.state), 0o700);
    assert_eq!(mode(&files.projects), 0o600);
    assert_eq!(names(&paths.state), ["history.json", "projects.json"]);
    let loaded = load(&files);
    assert_eq!(loaded.projects, Some(recent(&[("/p", 7)])));
}

#[test]
fn no_projects_write_no_file() {
    let dir = TestDir::new("session");
    projects_job(&dir, &RunProjects::default())
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(!files(&dir).projects.exists());
}

#[test]
fn the_projects_merge_with_what_another_querion_wrote() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let theirs = recent(&[("/b", 30), ("/a", 5)]);
    let bytes = serde_json::to_vec(&theirs).unwrap_or_else(|err| panic!("{err}"));
    write(&files.projects, &String::from_utf8_lossy(&bytes));
    let ours = RunProjects {
        projects: recent(&[("/a", 20), ("/c", 10)]),
        ..RunProjects::default()
    };
    projects_job(&dir, &ours)
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    let merged: RecentProjects = written(&files.projects);
    assert_eq!(merged, recent(&[("/b", 30), ("/a", 20), ("/c", 10)]));
    projects_job(&dir, &ours)
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(written::<RecentProjects>(&files.projects), merged);
}

#[test]
fn a_bad_projects_file_is_told_left_and_replaced() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    write(&files.projects, r#"{"version":2,"projects":[]}"#);
    let loaded = load(&files);
    assert_eq!(loaded.projects, None);
    assert_eq!(
        loaded.problems,
        ["cannot read the recent projects: version 2 is not 1"]
    );
    write(
        &files.projects,
        r#"{"version":1,"projects":[{"root":"/a"}]}"#,
    );
    let loaded = load(&files);
    assert!(
        loaded.problems[0].starts_with("cannot read the recent projects: missing field"),
        "{:?}",
        loaded.problems
    );
    assert!(files.projects.exists());
    projects_job(&dir, &RunProjects::default())
        .run()
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        written::<RecentProjects>(&files.projects),
        RecentProjects::default()
    );
}

#[test]
fn an_old_shape_workspace_is_told_left_and_replaced_by_the_next_write() {
    let dir = TestDir::new("session");
    let files = files(&dir);
    let file = workspace_file(&files);
    let old = r#"{"version":1,"root":"/p","layout":{"view":{"path":"/p/a.txt","selection":{"ranges":[[0,0]],"primary":0},"top":0,"jumps":[],"jump-position":0}},"focused":0,"marks":{}}"#;
    write(&file, old);
    let loaded = load(&files);
    assert_eq!(loaded.workspace, None);
    assert_eq!(loaded.problems.len(), 1);
    assert!(
        loaded.problems[0].starts_with("cannot read the saved session: "),
        "{:?}",
        loaded.problems
    );
    assert!(file.exists());
    let editor = editor_on("/p/a.txt");
    let mut saver = Saver::new(Some(files.clone()));
    let job = saver.quit(&editor).unwrap_or_else(|| panic!("no job"));
    job.run().unwrap_or_else(|err| panic!("{err}"));
    let loaded = load(&files);
    assert_eq!(loaded.problems, Vec::<String>::new());
    assert_eq!(loaded.workspace, editor.session());
}

#[test]
fn a_switch_writes_the_left_workspace_and_then_the_new_one() {
    let dir = TestDir::new("session");
    let left = files(&dir);
    let mut editor = editor_on("/p/a.txt");
    let mut saver = Saver::new(Some(left.clone()));
    let new = saver
        .files_for(Path::new("/q"), true)
        .unwrap_or_else(|| panic!("no files"));
    assert_eq!(new.history, left.history);
    assert_eq!(new.projects, left.projects);
    assert_ne!(workspace_file(&new), workspace_file(&left));
    let job = saver
        .switch(&editor, Some(new.clone()))
        .unwrap_or_else(|| panic!("no job"));
    job.run().unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(load_workspace(&left), Ok(editor.session()));
    assert_eq!(load_workspace(&new), Ok(None));
    editor.leave_project();
    editor.set_directories(PathBuf::from("/q"), PathBuf::from("/q"));
    editor.open_file(
        PathBuf::from("/q/b.txt"),
        FileText::new(Rope::from_str("b\n")),
        Place::Focused,
    );
    let job = saver.quit(&editor).unwrap_or_else(|| panic!("no job"));
    job.run().unwrap_or_else(|err| panic!("{err}"));
    let back = load_workspace(&new)
        .unwrap_or_else(|err| panic!("{err}"))
        .unwrap_or_else(|| panic!("no workspace"));
    assert_eq!(back.root, PathBuf::from("/q"));
    assert!(
        load_workspace(&left).is_ok_and(|kept| kept.is_some_and(|ws| ws.root == Path::new("/p")))
    );
}

#[test]
fn a_switch_without_restore_keeps_no_workspace() {
    let dir = TestDir::new("session");
    let saver = Saver::new(Some(files(&dir)));
    let new = saver
        .files_for(Path::new("/q"), false)
        .unwrap_or_else(|| panic!("no files"));
    assert_eq!(new.workspace, None);
    assert_eq!(Saver::new(None).files_for(Path::new("/q"), true), None);
}

#[test]
fn a_switch_job_outranks_a_running_idle_one() {
    let dir = TestDir::new("session");
    let left = files(&dir);
    let editor = editor_on("/p/a.txt");
    let mut saver = Saver::new(Some(left.clone()));
    let start = Instant::now();
    saver.input(start);
    let idle = saver
        .start(&editor, start + Duration::from_secs(60))
        .unwrap_or_else(|| panic!("no idle job"));
    let new = saver.files_for(Path::new("/q"), true);
    let switch = saver
        .switch(&editor, new)
        .unwrap_or_else(|| panic!("no job"));
    switch.run().unwrap_or_else(|err| panic!("{err}"));
    fs::remove_file(workspace_file(&left)).unwrap_or_else(|err| panic!("{err}"));
    idle.run().unwrap_or_else(|err| panic!("{err}"));
    assert!(!workspace_file(&left).exists());
}

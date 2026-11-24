use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Instant;

use glyph_config::{Experiments, Key, KeyCode, Modifiers};
use glyph_editor::remote::{EXPERIMENT, RemoteStatus};
use glyph_editor::{
    Answer, DashboardAction, Editor, EditorError, Invocation, KeyPress, ProjectAt, ProjectOpen,
    PromptKind, RecentProjects, Request,
};
use glyph_remote::Target;

fn editor(on: bool) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let mut experiments = Experiments::default();
    assert!(experiments.set(EXPERIMENT, on));
    editor.set_experiments(experiments);
    editor.take_requests();
    editor
}

fn box_target() -> Target {
    Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"))
}

fn run(editor: &mut Editor, name: &str) -> Result<(), EditorError> {
    editor.run(name, Invocation::new(Instant::now()))
}

fn key(editor: &mut Editor, text: &str) {
    let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
    editor
        .key(&KeyPress::new(key), Instant::now())
        .unwrap_or_else(|err| panic!("{text}: {err}"));
}

fn type_text(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let press = KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        };
        editor
            .key(&press, Instant::now())
            .unwrap_or_else(|err| panic!("{c}: {err}"));
    }
}

#[test]
fn the_commands_need_the_experiment() {
    let mut editor = editor(false);
    for name in ["exp_ssh_connect", "exp_ssh_reconnect"] {
        assert_eq!(
            run(&mut editor, name),
            Err(EditorError::ExperimentOff("ssh".to_owned()))
        );
    }
}

#[test]
fn connect_asks_for_a_target_and_keeps_it_in_its_history() {
    let mut editor = editor(true);
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::SshTarget)
    );
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::input),
        Some("ssh://")
    );
    type_text(&mut editor, "me@box/srv");
    key(&mut editor, "ret");
    assert_eq!(
        editor.take_requests(),
        [
            Request::SshHosts { seq: 1 },
            Request::SshConnect {
                target: "ssh://me@box/srv".to_owned()
            }
        ]
    );
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    key(&mut editor, "up");
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::input),
        Some("ssh://me@box/srv")
    );
    assert_eq!(editor.history().count(), 0);
}

#[test]
fn reconnect_is_for_a_remote_glyph_that_is_down() {
    let mut editor = editor(true);
    assert_eq!(run(&mut editor, "exp_ssh_reconnect"), Ok(()));
    assert_eq!(editor.message(), Some("not connected over ssh"));
    editor.set_remote(Some(&box_target()));
    editor.set_remote_status(RemoteStatus::Connected);
    assert_eq!(run(&mut editor, "exp_ssh_reconnect"), Ok(()));
    assert_eq!(editor.message(), Some("connected to box"));
    assert_eq!(editor.take_requests(), Vec::<Request>::new());
    editor.set_remote_status(RemoteStatus::Down);
    assert_eq!(run(&mut editor, "exp_ssh_reconnect"), Ok(()));
    assert_eq!(editor.take_requests(), [Request::SshReconnect]);
}

#[test]
fn ssh_questions_are_answered_as_remote_answers_and_end_with_the_attempt() {
    let mut editor = editor(true);
    editor.ssh_ask(
        3,
        "Enter passphrase for key '/home/me/.ssh/id': ".to_owned(),
    );
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::Secret)
    );
    type_text(&mut editor, "pw");
    key(&mut editor, "ret");
    assert_eq!(
        editor.take_requests(),
        [Request::RemoteAnswer {
            ask: 3,
            answer: Some(Answer::new("pw".to_owned())),
        }]
    );
    editor.ssh_ask(
        4,
        "Are you sure you want to continue connecting (yes/no/[fingerprint])? ".to_owned(),
    );
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::Answer)
    );
    editor.ssh_questions_end();
    assert_eq!(editor.prompt(), None);
}

fn remote(target: &str, root: &str) -> ProjectAt {
    ProjectAt::remote(target.to_owned(), PathBuf::from(root))
}

fn local(root: &str) -> ProjectAt {
    ProjectAt::local(PathBuf::from(root))
}

/// An editor in `/srv/app` that worked in `/srv/app` on `box` and
/// `me@db:2222`, and here, newest last.
fn seeded(on: bool) -> Editor {
    let mut editor = editor(on);
    editor.set_directories(PathBuf::from("/srv/app"), PathBuf::from("/srv/app"));
    let mut projects = RecentProjects::default();
    projects.touch(local("/srv/app"), 1);
    projects.touch(local("/old"), 2);
    projects.touch(remote("ssh://box", "/srv/app"), 3);
    projects.touch(remote("ssh://me@db:2222", "/a b"), 4);
    editor.seed_projects(&projects, BTreeSet::new());
    editor
}

fn rows(editor: &Editor) -> Vec<String> {
    let Some(picker) = editor.picker() else {
        return Vec::new();
    };
    (0..picker.len())
        .filter_map(|n| picker.row(n))
        .map(|(item, _)| item.label())
        .collect()
}

fn dashboard_rows(editor: &Editor) -> Vec<(String, DashboardAction)> {
    editor.dashboard().map_or_default(|dashboard| {
        dashboard
            .projects()
            .iter()
            .map(|row| (row.label.clone(), row.action.clone()))
            .collect()
    })
}

#[test]
fn remote_projects_show_with_their_target_while_the_experiment_is_on() {
    let mut editor = seeded(true);
    assert_eq!(run(&mut editor, "project_picker"), Ok(()));
    assert_eq!(
        rows(&editor),
        ["ssh://me@db:2222/a%20b", "ssh://box/srv/app", "/old"]
    );
    editor.show_dashboard();
    assert_eq!(
        dashboard_rows(&editor),
        [
            (
                "ssh://me@db:2222/a%20b".to_owned(),
                DashboardAction::Project(remote("ssh://me@db:2222", "/a b"))
            ),
            (
                "ssh://box/srv/app".to_owned(),
                DashboardAction::Project(remote("ssh://box", "/srv/app"))
            ),
            ("/old".to_owned(), DashboardAction::Project(local("/old"))),
        ]
    );
}

#[test]
fn with_the_experiment_off_remote_projects_are_hidden_kept_and_not_recorded() {
    let mut editor = seeded(false);
    assert_eq!(run(&mut editor, "project_picker"), Ok(()));
    assert_eq!(rows(&editor), ["/old"]);
    editor.show_dashboard();
    assert_eq!(
        dashboard_rows(&editor),
        [("/old".to_owned(), DashboardAction::Project(local("/old")))]
    );
    editor.touch_project(remote("ssh://new", "/x"), 10);
    let saved: Vec<ProjectAt> = editor
        .projects_state()
        .merge(None)
        .projects
        .into_iter()
        .map(|project| project.at)
        .collect();
    assert_eq!(
        saved,
        [
            remote("ssh://me@db:2222", "/a b"),
            remote("ssh://box", "/srv/app"),
            local("/old"),
            local("/srv/app"),
        ]
    );
}

#[test]
fn a_remote_glyph_lists_the_local_project_of_its_own_path() {
    let mut editor = seeded(true);
    editor.set_remote(Some(&box_target()));
    assert_eq!(run(&mut editor, "project_picker"), Ok(()));
    assert_eq!(
        rows(&editor),
        ["ssh://me@db:2222/a%20b", "/old", "/srv/app"]
    );
}

#[test]
fn picking_a_remote_project_asks_to_open_it() {
    for (keys, how) in [
        ("ret", ProjectOpen::Switch),
        ("C-o", ProjectOpen::NewWindow),
    ] {
        let mut editor = seeded(true);
        assert_eq!(run(&mut editor, "project_picker"), Ok(()));
        editor.take_requests();
        key(&mut editor, "down");
        key(&mut editor, keys);
        assert!(editor.picker().is_none());
        let opened: Vec<Request> = editor
            .take_requests()
            .into_iter()
            .filter(|request| matches!(request, Request::OpenProject { .. }))
            .collect();
        assert_eq!(
            opened,
            [Request::OpenProject {
                project: remote("ssh://box", "/srv/app"),
                how,
            }]
        );
    }
}

#[test]
fn a_remote_project_is_forgotten_with_a_d() {
    let mut editor = seeded(true);
    assert_eq!(run(&mut editor, "project_picker"), Ok(()));
    key(&mut editor, "A-d");
    assert_eq!(rows(&editor), ["ssh://box/srv/app", "/old"]);
    assert!(
        editor
            .projects_state()
            .forgotten
            .contains_key(&remote("ssh://me@db:2222", "/a b"))
    );
}

fn input(editor: &Editor) -> Option<&str> {
    editor.prompt().map(glyph_editor::Prompt::input)
}

/// The target prompt open with the config's `hosts` read.
fn prompt_with(editor: &mut Editor, hosts: &[&str]) {
    assert_eq!(run(editor, "exp_ssh_connect"), Ok(()));
    let requests = editor.take_requests();
    let [Request::SshHosts { seq }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    editor.set_ssh_hosts(*seq, hosts.iter().map(|&host| host.to_owned()).collect());
}

#[test]
fn tab_completes_the_common_prefix_then_cycles() {
    let mut editor = editor(true);
    prompt_with(&mut editor, &["web-2", "web-1", "db"]);
    type_text(&mut editor, "w");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), Some("ssh://web-"));
    key(&mut editor, "tab");
    assert_eq!(input(&editor), Some("ssh://web-1"));
    key(&mut editor, "tab");
    assert_eq!(input(&editor), Some("ssh://web-2"));
    key(&mut editor, "S-tab");
    assert_eq!(input(&editor), Some("ssh://web-1"));
}

#[test]
fn tab_after_the_scheme_offers_every_host() {
    let mut editor = editor(true);
    prompt_with(&mut editor, &["b", "a"]);
    key(&mut editor, "tab");
    assert_eq!(input(&editor), Some("ssh://a"));
    key(&mut editor, "tab");
    assert_eq!(input(&editor), Some("ssh://b"));
}

#[test]
fn the_host_after_a_user_is_completed() {
    let mut editor = editor(true);
    prompt_with(&mut editor, &["box"]);
    type_text(&mut editor, "me@b");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), Some("ssh://me@box"));
}

#[test]
fn nothing_is_completed_past_the_host() {
    for typed in ["box/", "box:", "[::1]"] {
        let mut editor = editor(true);
        prompt_with(&mut editor, &["box", "box2"]);
        type_text(&mut editor, typed);
        key(&mut editor, "tab");
        assert_eq!(input(&editor), Some(format!("ssh://{typed}").as_str()));
    }
}

#[test]
fn recent_and_typed_hosts_complete_before_the_config_answers() {
    let mut editor = seeded(true);
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    type_text(&mut editor, "typed-host/x");
    key(&mut editor, "ret");
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    editor.take_requests();
    let mut seen = Vec::new();
    for _ in 0..3 {
        key(&mut editor, "tab");
        seen.extend(input(&editor).map(str::to_owned));
    }
    assert_eq!(seen, ["ssh://box", "ssh://db", "ssh://typed-host"]);
}

#[test]
fn a_late_or_stale_answer_is_dropped() {
    let mut editor = editor(true);
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    key(&mut editor, "esc");
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    let requests = editor.take_requests();
    assert_eq!(
        requests,
        [Request::SshHosts { seq: 1 }, Request::SshHosts { seq: 2 }]
    );
    editor.set_ssh_hosts(1, vec!["old".to_owned()]);
    key(&mut editor, "tab");
    assert_eq!(input(&editor), Some("ssh://"));
    key(&mut editor, "esc");
    editor.set_ssh_hosts(2, vec!["late".to_owned()]);
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    key(&mut editor, "tab");
    assert_eq!(input(&editor), Some("ssh://"));
}

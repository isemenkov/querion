use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::common::keys;
use glyph_config::keymap::{self, KeymapFile};
use glyph_config::{Experiments, KeySequence, Languages};
use glyph_core::Rope;
use glyph_editor::{
    Axis, DashboardAction, Editor, EditorError, FileText, Invocation, Keymap, Mode, Place,
    PromptKind, RecentProjects, Request, Run, SESSION_VERSION, SavedLayout, SavedSelection,
    SavedView, Workspace,
};

const ROOT: &str = "/w";

fn editor_with(user: &str) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let user =
        keymap::parse(user, Path::new("keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_directories(PathBuf::from(ROOT), PathBuf::from(ROOT));
    editor.set_languages(Languages::default());
    let mut projects = RecentProjects::default();
    for (n, root) in ["/old", "/home/u/code/x", "/w", "/gone"]
        .into_iter()
        .enumerate()
    {
        projects.touch(PathBuf::from(root), n as u64);
    }
    editor.seed_projects(&projects, BTreeSet::from([PathBuf::from("/gone")]));
    editor.set_home(Some(PathBuf::from("/home/u")));
    editor
}

fn editor() -> Editor {
    editor_with("")
}

fn shown() -> Editor {
    let mut editor = editor();
    editor.show_dashboard();
    editor
}

fn open(editor: &mut Editor, path: &str, text: &str) {
    editor.open_file(
        PathBuf::from(path),
        FileText::new(Rope::from_str(text)),
        Place::Focused,
    );
}

fn labels(editor: &Editor) -> Vec<(char, String, String)> {
    editor
        .dashboard()
        .map(|dashboard| {
            dashboard
                .rows()
                .iter()
                .map(|row| (row.key, row.label.clone(), row.keys.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn row(key: char, label: &str, keys: &str) -> (char, String, String) {
    (key, label.to_owned(), keys.to_owned())
}

fn selected(editor: &Editor) -> Option<usize> {
    editor.dashboard().map(glyph_editor::Dashboard::selected)
}

#[test]
fn rows_are_the_menu_with_its_keys_then_the_projects() {
    let editor = shown();
    assert_eq!(
        labels(&editor),
        [
            row('f', "Find file", "space f"),
            row('o', "Recent projects", "space o"),
            row('p', "Command palette", "space ?"),
            row('n', "New file", ""),
            row('q', "Quit", ":qa"),
            row('1', "~/code/x", ""),
            row('2', "/old", ""),
        ]
    );
    let dashboard = editor.dashboard().unwrap_or_else(|| panic!("not shown"));
    assert_eq!(dashboard.menu().len(), 5);
    assert_eq!(
        dashboard.projects()[0].action,
        DashboardAction::Project(PathBuf::from("/home/u/code/x"))
    );
    assert_eq!(
        dashboard.menu()[0].action,
        DashboardAction::Run(Run::Registered("file_picker"))
    );
}

#[test]
fn an_unbound_command_shows_no_keys_and_a_rebound_one_its_new_keys() {
    let mut editor =
        editor_with("[normal]\n\"space o\" = \"\"\n\"space ?\" = \"\"\nF = \"command_palette\"\n");
    editor.show_dashboard();
    let rows = labels(&editor);
    assert_eq!(rows[1], row('o', "Recent projects", ""));
    assert_eq!(rows[2], row('p', "Command palette", "F"));
}

fn explorer_on(editor: &mut Editor) {
    let mut experiments = Experiments::default();
    assert!(experiments.set("explorer", true));
    editor.set_experiments(experiments);
}

#[test]
fn the_explorer_row_is_left_out_while_its_experiment_is_off() {
    let mut editor = shown();
    let menu: String = editor
        .dashboard()
        .map(|d| d.menu().iter().map(|row| row.key).collect())
        .unwrap_or_default();
    assert_eq!(menu, "fopnq");
    keys(&mut editor, "e");
    assert!(editor.explorer().is_none());
    assert!(editor.dashboard().is_some());
}

#[test]
fn the_explorer_row_follows_find_file_while_its_experiment_is_on() {
    let mut editor = editor();
    explorer_on(&mut editor);
    editor.show_dashboard();
    let rows = labels(&editor);
    assert_eq!(rows[0], row('f', "Find file", "space f"));
    assert_eq!(rows[1], row('e', "File explorer", ""));
    assert_eq!(rows[2], row('o', "Recent projects", "space o"));
    let dashboard = editor.dashboard().unwrap_or_else(|| panic!("not shown"));
    assert_eq!(dashboard.menu().len(), 6);
    assert_eq!(
        dashboard.menu()[1].action,
        DashboardAction::Run(Run::Registered("exp_explorer_root"))
    );
}

#[test]
fn the_explorer_row_shows_its_binding() {
    let mut editor = editor_with("[normal]\n\"space e\" = \"exp_explorer_root\"\n");
    explorer_on(&mut editor);
    editor.show_dashboard();
    assert_eq!(labels(&editor)[1], row('e', "File explorer", "space e"));
}

#[test]
fn e_opens_the_explorer_on_the_root_over_the_dashboard() {
    let mut editor = editor();
    explorer_on(&mut editor);
    editor.show_dashboard();
    keys(&mut editor, "e");
    assert!(editor.explorer().is_some());
    assert!(editor.dashboard().is_some());
    let dirs: Vec<PathBuf> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::ListDir { dir, .. } => Some(dir),
            _ => None,
        })
        .collect();
    assert_eq!(dirs, [PathBuf::from(ROOT)]);
}

#[test]
fn projects_stop_at_nine() {
    let mut editor = editor();
    let mut projects = RecentProjects::default();
    for n in 0..12u64 {
        projects.touch(PathBuf::from(format!("/p{n}")), n);
    }
    editor.seed_projects(&projects, BTreeSet::new());
    editor.show_dashboard();
    let dashboard = editor.dashboard().unwrap_or_else(|| panic!("not shown"));
    let keys: String = dashboard.projects().iter().map(|row| row.key).collect();
    assert_eq!(keys, "123456789");
    assert_eq!(dashboard.projects()[0].label, "/p11");
}

#[test]
fn no_projects_leave_only_the_menu() {
    let mut editor = editor();
    editor.seed_projects(&RecentProjects::default(), BTreeSet::new());
    editor.show_dashboard();
    assert!(editor.dashboard().is_some_and(|d| d.projects().is_empty()));
}

#[test]
fn moves_wrap_and_leave_the_text_alone() {
    let mut editor = shown();
    keys(&mut editor, "k");
    assert_eq!(selected(&editor), Some(6));
    keys(&mut editor, "j j tab");
    assert_eq!(selected(&editor), Some(2));
    keys(&mut editor, "S-tab up");
    assert_eq!(selected(&editor), Some(0));
    assert!(editor.dashboard().is_some());
}

#[test]
fn esc_closes_and_leaves_the_panes_as_they_were() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    let layout = editor.layout().clone();
    let focused = editor.focused();
    editor
        .run("dashboard", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.dashboard().is_some());
    keys(&mut editor, "esc");
    assert!(editor.dashboard().is_none());
    assert_eq!(editor.layout(), &layout);
    assert_eq!(editor.focused(), focused);
}

#[test]
fn the_colon_line_shows_it() {
    let mut editor = editor();
    editor
        .run_typed("dashboard", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.dashboard().is_some());
}

#[test]
fn exp_dashboard_is_gone() {
    let mut editor = editor();
    assert_eq!(
        editor.run("exp_dashboard", Invocation::new(Instant::now())),
        Err(EditorError::UnknownCommand("exp_dashboard".to_owned()))
    );
    assert!(editor.dashboard().is_none());
}

#[test]
fn a_binding_to_exp_dashboard_warns_and_is_ignored() {
    let editor = Editor::with_builtin_commands();
    let user = keymap::parse(
        "[normal]\nF = \"exp_dashboard\"\n",
        Path::new("keymap.toml"),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let resolved = Keymap::resolve_with_warnings(&keymap::defaults(), &user, editor.registry());
    let Ok((keymap, warnings)) = resolved else {
        panic!("{resolved:?}");
    };
    assert_eq!(
        warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
        ["keymap.toml:2: no command named exp_dashboard, ignored"]
    );
    let builtin = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let f = KeySequence::parse("F").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        keymap.lookup(Mode::Normal, f.keys()),
        builtin.lookup(Mode::Normal, f.keys())
    );
}

#[test]
fn a_colon_opens_the_prompt_over_the_dashboard() {
    let mut editor = shown();
    keys(&mut editor, ":");
    assert!(
        editor
            .prompt()
            .is_some_and(|p| *p.kind() == PromptKind::Command)
    );
    assert!(editor.dashboard().is_some());
    keys(&mut editor, "esc");
    assert!(editor.prompt().is_none());
    assert!(editor.dashboard().is_some());
}

#[test]
fn a_file_chosen_in_the_picker_closes_the_dashboard_once_it_lands() {
    let mut editor = shown();
    keys(&mut editor, "space f");
    assert!(editor.picker().is_some());
    assert!(editor.dashboard().is_some());
    let requests = editor.take_requests();
    let [Request::ListFiles { picker, .. }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    assert!(editor.picker_items(*picker, vec!["a.rs".to_owned()], true));
    keys(&mut editor, "ret");
    assert!(editor.picker().is_none());
    assert!(editor.dashboard().is_some());
    open(&mut editor, "/w/a.rs", "a\n");
    editor.settle_dashboard();
    assert!(editor.dashboard().is_none());
}

#[test]
fn the_menu_key_opens_its_picker_over_the_dashboard() {
    let mut editor = shown();
    keys(&mut editor, "f");
    assert!(editor.picker().is_some());
    assert!(editor.dashboard().is_some());
    keys(&mut editor, "esc");
    assert!(editor.picker().is_none());
    assert!(editor.dashboard().is_some());
    keys(&mut editor, "p");
    assert!(editor.picker().is_some());
}

#[test]
fn entering_insert_mode_closes_it() {
    let mut editor = shown();
    keys(&mut editor, "i");
    assert_eq!(editor.mode(), Mode::Insert);
    assert!(editor.dashboard().is_none());
}

#[test]
fn a_motion_passes_through_without_closing_it() {
    let mut editor = shown();
    keys(&mut editor, "w");
    assert!(editor.dashboard().is_some());
}

#[test]
fn keys_after_a_prefix_go_to_the_keymap() {
    let mut editor = shown();
    keys(&mut editor, "space f");
    assert!(editor.picker().is_some());
    keys(&mut editor, "esc");
    keys(&mut editor, "g g");
    assert!(editor.dashboard().is_some());
}

#[test]
fn n_keeps_the_empty_scratch_focused() {
    let mut editor = shown();
    let scratch = editor.focused_view().document();
    keys(&mut editor, "n");
    assert!(editor.dashboard().is_none());
    assert_eq!(editor.focused_view().document(), scratch);
    assert_eq!(editor.documents().count(), 1);
}

#[test]
fn closing_hides_it() {
    let mut editor = shown();
    editor.close_dashboard();
    assert!(editor.dashboard().is_none());
}

#[test]
fn n_over_a_scratch_with_text_shows_a_new_scratch() {
    let mut editor = editor();
    keys(&mut editor, "i x esc");
    let typed = editor.focused_view().document();
    editor.show_dashboard();
    keys(&mut editor, "n");
    assert_ne!(editor.focused_view().document(), typed);
    assert_eq!(editor.focused_document().text().len_chars(), 0);
    assert_eq!(editor.documents().count(), 2);
}

#[test]
fn n_over_an_empty_file_shows_a_new_scratch() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "");
    editor.show_dashboard();
    keys(&mut editor, "n");
    assert!(editor.focused_document().path().is_none());
}

#[test]
fn n_over_a_file_shows_a_new_scratch() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    editor.show_dashboard();
    keys(&mut editor, "n");
    assert!(editor.dashboard().is_none());
    let doc = editor.focused_document();
    assert!(doc.path().is_none());
    assert_eq!(doc.text().len_chars(), 0);
}

#[test]
fn a_project_row_opens_the_project() {
    let mut editor = shown();
    keys(&mut editor, "2");
    assert_eq!(
        editor.take_requests(),
        [Request::OpenProject {
            root: PathBuf::from("/old")
        }]
    );
    let mut editor = shown();
    keys(&mut editor, "j j j j j ret");
    assert_eq!(
        editor.take_requests(),
        [Request::OpenProject {
            root: PathBuf::from("/home/u/code/x")
        }]
    );
}

#[test]
fn a_digit_without_a_project_is_a_count() {
    let mut editor = shown();
    open(&mut editor, "/w/a.rs", "one two three four\n");
    editor.show_dashboard();
    keys(&mut editor, "3 w");
    assert!(editor.dashboard().is_some());
    keys(&mut editor, "esc");
    assert_eq!(editor.focused_view().selection().primary().head, 14);
}

#[test]
fn q_quits() {
    let mut editor = shown();
    keys(&mut editor, "q");
    assert_eq!(editor.take_requests(), [Request::Quit { force: false }]);
}

#[test]
fn q_quits_over_splits() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.show_dashboard();
    keys(&mut editor, "q");
    assert_eq!(editor.views().count(), 2);
    assert_eq!(editor.take_requests(), [Request::Quit { force: false }]);
}

#[test]
fn hover_selects_and_a_click_runs() {
    let mut editor = shown();
    assert!(editor.hover_dashboard(4));
    assert!(!editor.hover_dashboard(4));
    assert!(!editor.hover_dashboard(40));
    assert_eq!(selected(&editor), Some(4));
    assert_eq!(editor.click_dashboard(40, Instant::now()), Ok(false));
    assert_eq!(editor.click_dashboard(6, Instant::now()), Ok(true));
    assert_eq!(
        editor.take_requests(),
        [Request::OpenProject {
            root: PathBuf::from("/old")
        }]
    );
    assert_eq!(editor.click_dashboard(3, Instant::now()), Ok(true));
    assert!(editor.dashboard().is_none());
    assert_eq!(editor.click_dashboard(0, Instant::now()), Ok(false));
}

#[test]
fn showing_it_leaves_select_mode() {
    let mut editor = editor();
    editor.set_mode(Mode::Select);
    editor.show_dashboard();
    assert_eq!(editor.mode(), Mode::Normal);
    assert!(editor.dashboard().is_some());
}

fn workspace(paths: &[&str]) -> Workspace {
    let view = |path: &str| {
        SavedLayout::View(SavedView {
            path: PathBuf::from(path),
            selection: SavedSelection {
                ranges: vec![[0, 0]],
                primary: 0,
            },
            top: 0,
            jumps: Vec::new(),
            jump_position: 0,
        })
    };
    Workspace {
        version: SESSION_VERSION,
        root: PathBuf::from(ROOT),
        layout: if paths.len() == 1 {
            view(paths[0])
        } else {
            SavedLayout::Split {
                axis: glyph_editor::SavedAxis::Vertical,
                children: paths.iter().map(|path| view(path)).collect(),
            }
        },
        focused: 0,
        marks: std::collections::BTreeMap::new(),
        docks: glyph_editor::SavedDocks::default(),
        focus_panel: None,
    }
}

#[test]
fn every_restored_file_failing_shows_the_dashboard() {
    let mut editor = editor();
    editor.restore_session(workspace(&["/w/a.rs", "/w/b.rs"]));
    editor.take_requests();
    editor.restore_failed(Path::new("/w/a.rs"));
    assert!(editor.dashboard().is_none());
    editor.restore_failed(Path::new("/w/b.rs"));
    assert!(editor.dashboard().is_some());
    assert_eq!(editor.focused_document().text().len_chars(), 0);
    assert_eq!(editor.views().count(), 1);
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(
        editor.message(),
        Some("2 files from the last session could not be opened")
    );
}

#[test]
fn a_restored_file_opening_shows_no_dashboard() {
    let mut editor = editor();
    editor.restore_session(workspace(&["/w/a.rs", "/w/b.rs"]));
    editor.take_requests();
    editor.restore_failed(Path::new("/w/a.rs"));
    editor.open_file(
        PathBuf::from("/w/b.rs"),
        FileText::new(Rope::from_str("b\n")),
        Place::Restored,
    );
    assert!(editor.dashboard().is_none());
    assert!(!editor.is_restoring());
}

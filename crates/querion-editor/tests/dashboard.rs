use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::common::{keys, taken};
use querion_config::keymap::{self, KeymapFile};
use querion_config::{KeySequence, Languages};
use querion_core::Rope;
use querion_editor::{
    Axis, CurrentProject, DashboardAction, Editor, EditorError, FileText, GitHead, Invocation,
    Keymap, Mode, Place, ProjectAt, ProjectOpen, PromptKind, RecentProjects, Repo, Request, Run,
    SESSION_VERSION, SavedLayout, SavedSelection, SavedView, Workspace,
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
        projects.touch(ProjectAt::local(PathBuf::from(root)), n as u64);
    }
    editor.seed_projects(
        &projects,
        BTreeSet::from([ProjectAt::local(PathBuf::from("/gone"))]),
    );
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
    editor.dashboard().map_or_default(|dashboard| {
        dashboard
            .rows()
            .iter()
            .map(|row| (row.key, row.label.clone(), row.keys.clone()))
            .collect()
    })
}

fn row(key: char, label: &str, keys: &str) -> (char, String, String) {
    (key, label.to_owned(), keys.to_owned())
}

fn selected(editor: &Editor) -> Option<usize> {
    editor.dashboard().map(querion_editor::Dashboard::selected)
}

#[test]
fn rows_are_the_menu_with_its_keys_then_the_projects() {
    let editor = shown();
    assert_eq!(
        labels(&editor),
        [
            row('f', "Find file", "space f"),
            row('e', "File explorer", "space e"),
            row('o', "Recent projects", "space o"),
            row('p', "Command palette", "space ?"),
            row('n', "New file", ""),
            row('q', "Quit", ":qa"),
            row('1', "~/code/x", ""),
            row('2', "/old", ""),
        ]
    );
    let dashboard = editor.dashboard().unwrap_or_else(|| panic!("not shown"));
    assert_eq!(dashboard.menu().len(), 6);
    assert_eq!(
        dashboard.projects()[0].action,
        DashboardAction::Project(ProjectAt::local(PathBuf::from("/home/u/code/x")))
    );
    assert_eq!(
        dashboard.menu()[0].action,
        DashboardAction::Run(Run::Registered("file_picker"))
    );
    assert_eq!(
        dashboard.menu()[1].action,
        DashboardAction::Run(Run::Registered("file_explorer"))
    );
}

#[test]
fn an_unbound_command_shows_no_keys_and_a_rebound_one_its_new_keys() {
    let mut editor =
        editor_with("[normal]\n\"space o\" = \"\"\n\"space ?\" = \"\"\nF = \"command_palette\"\n");
    editor.show_dashboard();
    let rows = labels(&editor);
    assert_eq!(rows[2], row('o', "Recent projects", ""));
    assert_eq!(rows[3], row('p', "Command palette", "F"));
}

#[test]
fn the_explorer_row_shows_its_binding() {
    let mut editor = editor_with("[normal]\n\"space e\" = \"\"\nA-e = \"file_explorer\"\n");
    editor.show_dashboard();
    assert_eq!(labels(&editor)[1], row('e', "File explorer", "A-e"));
}

#[test]
fn e_opens_the_explorer_on_the_root_over_the_dashboard() {
    let mut editor = shown();
    keys(&mut editor, "e");
    assert!(editor.explorer().is_some());
    assert!(editor.dashboard().is_some());
    let dirs: Vec<PathBuf> = taken(&mut editor)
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
        projects.touch(ProjectAt::local(PathBuf::from(format!("/p{n}"))), n);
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
    assert_eq!(selected(&editor), Some(7));
    keys(&mut editor, "j j tab");
    assert_eq!(selected(&editor), Some(2));
    keys(&mut editor, "S-tab up");
    assert_eq!(selected(&editor), Some(0));
    keys(&mut editor, "C-n C-n C-p");
    assert_eq!(selected(&editor), Some(1));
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
    let requests = taken(&mut editor);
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
        taken(&mut editor),
        [Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/old")),
            how: ProjectOpen::Switch,
        }]
    );
    let mut editor = shown();
    keys(&mut editor, "j j j j j j ret");
    assert_eq!(
        taken(&mut editor),
        [Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/home/u/code/x")),
            how: ProjectOpen::Switch,
        }]
    );
}

#[test]
fn c_o_opens_the_selected_project_in_a_new_window() {
    let mut editor = shown();
    keys(&mut editor, "C-o");
    assert_eq!(taken(&mut editor), []);
    assert!(editor.dashboard().is_some());
    keys(&mut editor, "j j j j j j C-o");
    assert_eq!(
        taken(&mut editor),
        [Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/home/u/code/x")),
            how: ProjectOpen::NewWindow,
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
    assert_eq!(taken(&mut editor), [Request::Quit { force: false }]);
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
    assert_eq!(taken(&mut editor), [Request::Quit { force: false }]);
}

#[test]
fn hover_selects_and_a_click_runs() {
    let mut editor = shown();
    assert!(editor.hover_dashboard(4));
    assert!(!editor.hover_dashboard(4));
    assert!(!editor.hover_dashboard(40));
    assert_eq!(selected(&editor), Some(4));
    let switch = ProjectOpen::Switch;
    assert_eq!(
        editor.click_dashboard(40, switch, Instant::now()),
        Ok(false)
    );
    assert_eq!(editor.click_dashboard(7, switch, Instant::now()), Ok(true));
    assert_eq!(
        taken(&mut editor),
        [Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/old")),
            how: ProjectOpen::Switch,
        }]
    );
    let new_window = ProjectOpen::NewWindow;
    assert_eq!(
        editor.click_dashboard(7, new_window, Instant::now()),
        Ok(true)
    );
    assert_eq!(
        taken(&mut editor),
        [Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/old")),
            how: ProjectOpen::NewWindow,
        }]
    );
    assert_eq!(
        editor.click_dashboard(4, new_window, Instant::now()),
        Ok(true)
    );
    assert!(editor.dashboard().is_none());
    assert_eq!(editor.click_dashboard(0, switch, Instant::now()), Ok(false));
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
        windows: vec![querion_editor::SavedWindow {
            layout: if paths.len() == 1 {
                view(paths[0])
            } else {
                SavedLayout::Split {
                    axis: querion_editor::SavedAxis::Vertical,
                    children: paths.iter().map(|path| view(path)).collect(),
                }
            },
            focused: 0,
            docks: querion_editor::SavedDocks::default(),
            focus_panel: None,
        }],
        active: 0,
        marks: std::collections::BTreeMap::new(),
    }
}

#[test]
fn every_restored_file_failing_shows_the_dashboard() {
    let mut editor = editor();
    editor.restore_session(workspace(&["/w/a.rs", "/w/b.rs"]));
    taken(&mut editor);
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
    taken(&mut editor);
    editor.restore_failed(Path::new("/w/a.rs"));
    editor.open_file(
        PathBuf::from("/w/b.rs"),
        FileText::new(Rope::from_str("b\n")),
        Place::Restored,
    );
    assert!(editor.dashboard().is_none());
    assert!(!editor.is_restoring());
}

fn bc(editor: &mut Editor, line: &str) -> Result<(), EditorError> {
    editor.run_typed(line, Instant::now())
}

#[test]
fn closing_the_last_file_shows_it_over_an_empty_scratch() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, ": b c ret");
    assert!(editor.dashboard().is_some());
    assert_eq!(editor.mode(), Mode::Normal);
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(editor.focused_document().text().to_string(), "");
    assert_eq!(editor.focused_document().path(), None);
    keys(&mut editor, "j");
    assert!(editor.dashboard().is_some());
    keys(&mut editor, "esc");
    assert!(editor.dashboard().is_none());
    keys(&mut editor, "i x");
    assert_eq!(editor.focused_document().text().to_string(), "x");
}

#[test]
fn closing_a_file_with_another_tab_shows_that_tab() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    open(&mut editor, "/w/b.rs", "b\n");
    keys(&mut editor, ": b c ret");
    assert!(editor.dashboard().is_none());
    assert_eq!(editor.focused_document().path(), Some(Path::new("/w/a.rs")));
}

#[test]
fn a_forced_close_of_the_last_modified_file_shows_it_and_a_plain_one_refuses() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "i x esc");
    let document = editor.focused_view().document();
    assert_eq!(bc(&mut editor, "bc"), Err(EditorError::Unsaved));
    assert!(editor.dashboard().is_none());
    assert_eq!(editor.focused_view().document(), document);
    assert_eq!(bc(&mut editor, "bc!"), Ok(()));
    assert!(editor.dashboard().is_some());
    assert!(editor.document(document).is_err());
}

#[test]
fn closing_the_only_scratch_shows_it_again_and_again() {
    let mut editor = editor();
    assert_eq!(bc(&mut editor, "bc"), Ok(()));
    assert!(editor.dashboard().is_some());
    assert_eq!(bc(&mut editor, "bc"), Ok(()));
    assert!(editor.dashboard().is_some());
    assert_eq!(editor.documents().count(), 1);
}

#[test]
fn closing_the_last_file_over_splits_keeps_the_layout() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    let layout = editor.layout().clone();
    keys(&mut editor, ": b c ret");
    assert!(editor.dashboard().is_some());
    assert_eq!(editor.layout(), &layout);
    let scratch = editor.focused_view().document();
    assert!(editor.views().all(|(_, view)| view.document() == scratch));
    keys(&mut editor, "esc");
    assert!(editor.dashboard().is_none());
    assert_eq!(editor.layout(), &layout);
}

#[test]
fn a_middle_click_on_the_last_tab_shows_it() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    let document = editor.focused_view().document();
    assert_eq!(editor.close_tab(document), Ok(true));
    assert!(editor.dashboard().is_some());
    editor.settle_dashboard();
    assert!(editor.dashboard().is_some());
}

#[test]
fn turned_off_every_close_leaves_the_bare_scratch() {
    let mut editor = editor();
    editor.set_dashboard_on_last_close(false);
    open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, ": b c ret");
    assert!(editor.dashboard().is_none());
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(bc(&mut editor, "bc"), Ok(()));
    assert!(editor.dashboard().is_none());
    open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "i x esc");
    assert_eq!(bc(&mut editor, "bc!"), Ok(()));
    assert!(editor.dashboard().is_none());
    open(&mut editor, "/w/a.rs", "a\n");
    let document = editor.focused_view().document();
    assert_eq!(editor.close_tab(document), Ok(true));
    assert!(editor.dashboard().is_none());
    open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "space b A-d");
    assert!(editor.dashboard().is_none());
    assert!(editor.picker().is_some());
}

#[test]
fn closing_the_last_buffer_in_the_picker_closes_it_for_the_dashboard() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    open(&mut editor, "/w/b.rs", "b\n");
    keys(&mut editor, "space b A-d");
    assert!(editor.picker().is_some());
    assert!(editor.dashboard().is_none());
    keys(&mut editor, "A-d");
    assert!(editor.picker().is_none());
    assert!(editor.dashboard().is_some());
    assert_eq!(editor.documents().count(), 1);
}

/// The project `HEAD` reads queued, as their numbers and roots.
fn project_reads(editor: &mut Editor) -> Vec<(u64, PathBuf)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::ProjectHead { seq, root } => Some((seq, root)),
            _ => None,
        })
        .collect()
}

fn repo(root: &str) -> Repo {
    Repo {
        root: PathBuf::from(root),
        git_dir: PathBuf::from(root).join(".git"),
        common_dir: PathBuf::from(root).join(".git"),
    }
}

fn on(branch: &str) -> GitHead {
    GitHead::Branch(branch.to_owned())
}

#[test]
fn no_project_for_an_empty_root_slash_or_home() {
    for root in ["", "/", "/home/u"] {
        let mut editor = editor();
        editor.set_directories(PathBuf::from(ROOT), PathBuf::from(root));
        editor.show_dashboard();
        assert_eq!(editor.current_project(), None, "{root:?}");
        assert_eq!(project_reads(&mut editor), [], "{root:?}");
    }
}

#[test]
fn the_project_is_labelled_as_the_project_rows() {
    let mut editor = editor();
    editor.set_directories(PathBuf::from(ROOT), PathBuf::from("/home/u/code/x"));
    assert_eq!(
        editor.current_project(),
        Some(CurrentProject {
            label: "~/code/x".to_owned(),
            head: None,
        })
    );
    assert_eq!(project_reads(&mut editor), []);
}

#[test]
fn showing_reads_the_head_once_and_takes_the_newest_answer() {
    let mut editor = editor();
    editor.show_dashboard();
    editor.show_dashboard();
    let reads = project_reads(&mut editor);
    assert_eq!(reads.len(), 1, "{reads:?}");
    let (old, root) = reads[0].clone();
    assert_eq!(root, PathBuf::from(ROOT));
    editor.refresh_project_head();
    let [(seq, _)] = project_reads(&mut editor)[..] else {
        panic!("no second read");
    };
    let at = repo(ROOT);
    assert!(!editor.set_project_head(old, Path::new(ROOT), Some((at.clone(), Some(on("old"))))));
    assert!(!editor.set_project_head(
        seq,
        Path::new("/other"),
        Some((repo("/other"), Some(on("x"))))
    ));
    assert_eq!(editor.project_repo(), None);
    assert!(editor.set_project_head(seq, Path::new(ROOT), Some((at.clone(), Some(on("main"))))));
    assert_eq!(
        editor.current_project().and_then(|project| project.head),
        Some(on("main"))
    );
    assert_eq!(editor.project_repo(), Some(&at));
    keys(&mut editor, "j");
    assert_eq!(selected(&editor), Some(1));
    keys(&mut editor, "esc");
    assert_eq!(editor.project_repo(), None);
    editor.refresh_project_head();
    assert_eq!(project_reads(&mut editor), []);
}

#[test]
fn no_repository_shows_no_branch() {
    let mut editor = shown();
    let [(seq, _)] = project_reads(&mut editor)[..] else {
        panic!("no read");
    };
    assert!(editor.set_project_head(seq, Path::new(ROOT), None));
    assert_eq!(
        editor.current_project().and_then(|project| project.head),
        None
    );
    assert_eq!(editor.project_repo(), None);
}

#[test]
fn a_new_root_under_the_dashboard_reads_again() {
    let mut editor = shown();
    let [(seq, _)] = project_reads(&mut editor)[..] else {
        panic!("no read");
    };
    assert!(editor.set_project_head(seq, Path::new(ROOT), Some((repo(ROOT), Some(on("main"))))));
    editor.set_directories(PathBuf::from(ROOT), PathBuf::from("/srv/b"));
    let reads = project_reads(&mut editor);
    assert_eq!(reads.len(), 1, "{reads:?}");
    assert_eq!(reads[0].1, PathBuf::from("/srv/b"));
    assert_eq!(
        editor.current_project(),
        Some(CurrentProject {
            label: "/srv/b".to_owned(),
            head: None,
        })
    );
    assert_eq!(editor.project_repo(), None);
}

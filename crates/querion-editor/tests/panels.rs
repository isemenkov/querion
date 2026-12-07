use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::common::keys;
use querion_config::keymap::{self, KeymapFile};
use querion_core::Rope;
use querion_editor::{
    DockSide, DocumentId, Editor, FileText, Focus, Invocation, Keymap, Mode, PanelKind,
    PanelSettings, Place, SavedDocks, ViewId, cursor_position,
};

const TEXT: &str = "zero\none\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";

const CONNECTIONS: &str = "[connections.shop]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     [connections.notes]\n\
     engine = \"sqlite\"\n\
     path = \"/data/notes.db\"\n";

fn file(text: &str) -> FileText {
    FileText::new(Rope::from_str(text))
}

fn open(editor: &mut Editor, path: &str, text: &str) -> DocumentId {
    editor.open_file(PathBuf::from(path), file(text), Place::Focused)
}

/// `/t/a.txt` holding `TEXT` in the only view, with the built-in keymap,
/// two connections and the Database panel in the bottom dock.
fn editor() -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_working_dir(PathBuf::from("/t"));
    let databases = querion_config::Databases::parse(CONNECTIONS, Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    editor.set_panel_settings(PanelSettings {
        database: DockSide::Bottom,
        ..PanelSettings::default()
    });
    let doc = open(&mut editor, "/t/a.txt", TEXT);
    let view = editor.focused();
    editor
        .set_view_size(view, 6, 80)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    (editor, doc)
}

fn line(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    text.char_to_line(cursor_position(
        text,
        editor.focused_view().selection().primary(),
    ))
}

fn panel_focused(editor: &Editor) -> bool {
    let id = editor
        .panel_of(PanelKind::Database)
        .map(querion_editor::Panel::id);
    matches!(editor.focused_on(), Focus::Panel(panel) if Some(panel) == id)
}

fn selected(editor: &Editor) -> usize {
    editor
        .panel_of(PanelKind::Database)
        .map_or(usize::MAX, |panel| panel.list().selected())
}

#[test]
fn a_toggle_opens_and_focuses_then_closes_and_returns() {
    let (mut editor, _) = editor();
    let view = editor.focused();
    keys(&mut editor, "space -");
    assert!(panel_focused(&editor));
    assert!(editor.docks().get(DockSide::Bottom).is_open());
    assert_eq!(editor.focused(), view);
    keys(&mut editor, "space -");
    assert_eq!(editor.focused_on(), Focus::View(view));
    assert!(!editor.docks().get(DockSide::Bottom).is_open());
}

#[test]
fn an_empty_dock_is_never_shown() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space ]");
    assert_eq!(editor.message(), Some("no panels in the right dock"));
    assert!(!editor.docks().get(DockSide::Right).is_shown());
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    keys(&mut editor, "C-w l");
    assert!(matches!(editor.focused_on(), Focus::View(_)));
}

#[test]
fn the_panel_key_goes_there_and_esc_and_q_leave() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space q t");
    assert!(panel_focused(&editor));
    keys(&mut editor, "esc");
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    assert!(editor.docks().get(DockSide::Bottom).is_open());
    keys(&mut editor, "space q t q");
    assert!(!editor.docks().get(DockSide::Bottom).is_open());
    assert!(matches!(editor.focused_on(), Focus::View(_)));
}

#[test]
fn entering_a_panel_ends_insert_mode() {
    let (mut editor, _) = editor();
    keys(&mut editor, "i");
    assert_eq!(editor.mode(), Mode::Insert);
    editor
        .run("database_tree", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.mode(), Mode::Normal);
    assert!(panel_focused(&editor));
}

/// `a` above `b`, `b` focused, the bottom dock open and unfocused.
fn stacked() -> (Editor, ViewId, ViewId) {
    let (mut editor, _) = editor();
    let a = editor.focused();
    keys(&mut editor, "C-w s");
    let b = editor.focused();
    keys(&mut editor, "space - esc");
    (editor, a, b)
}

#[test]
fn c_w_j_from_the_bottom_view_enters_the_bottom_dock_and_c_w_k_returns() {
    let (mut editor, a, b) = stacked();
    keys(&mut editor, "C-w k");
    assert_eq!(editor.focused_on(), Focus::View(a));
    keys(&mut editor, "C-w j");
    assert_eq!(editor.focused_on(), Focus::View(b));
    keys(&mut editor, "C-w j");
    assert!(panel_focused(&editor));
    keys(&mut editor, "C-w k");
    assert_eq!(editor.focused_on(), Focus::View(b));
}

#[test]
fn side_docks_are_entered_from_the_edge_views() {
    let (mut editor, _) = editor();
    editor.set_panel_settings(PanelSettings::default());
    let left = editor.focused();
    keys(&mut editor, "C-w v");
    let right = editor.focused();
    keys(&mut editor, "C-w l");
    assert_eq!(editor.focused_on(), Focus::View(right));
    keys(&mut editor, "space [ esc");
    keys(&mut editor, "C-w h");
    assert_eq!(editor.focused_on(), Focus::View(left));
    keys(&mut editor, "C-w h");
    assert!(panel_focused(&editor));
    keys(&mut editor, "C-w j");
    assert!(panel_focused(&editor));
    keys(&mut editor, "C-w l");
    assert_eq!(editor.focused_on(), Focus::View(left));
}

#[test]
fn c_w_w_cycles_views_only() {
    let (mut editor, a, b) = stacked();
    keys(&mut editor, "C-w w");
    assert_eq!(editor.focused_on(), Focus::View(a));
    keys(&mut editor, "C-w w");
    assert_eq!(editor.focused_on(), Focus::View(b));
    keys(&mut editor, "C-w j C-w w");
    assert_eq!(editor.focused_on(), Focus::View(b));
}

#[test]
fn no_room_to_draw_drops_the_focus_to_the_view() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space q t");
    editor.set_dock_size(DockSide::Bottom, 0, 80);
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    keys(&mut editor, "C-w j");
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    editor.set_dock_size(DockSide::Bottom, 5, 80);
    keys(&mut editor, "C-w j");
    assert!(panel_focused(&editor));
}

#[test]
fn text_commands_never_run_from_a_panel() {
    let (mut editor, doc) = editor();
    keys(&mut editor, "space q t x i");
    assert!(panel_focused(&editor));
    let text = editor
        .document(doc)
        .map_or_default(|doc| doc.text().to_string());
    assert_eq!(text, TEXT);
    assert_eq!(editor.mode(), Mode::Normal);
}

#[test]
fn global_commands_run_from_a_panel() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space q t space b");
    assert!(editor.picker().is_some());
    keys(&mut editor, "esc");
    keys(&mut editor, ":");
    assert!(editor.prompt().is_some());
}

#[test]
fn a_text_command_from_the_palette_returns_to_the_view_first() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space q t");
    editor
        .run(
            "goto_last_line",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    assert!(line(&editor) > 0);
}

#[test]
fn a_panel_binding_to_a_text_command_is_an_error() {
    let editor = Editor::with_builtin_commands();
    let user = keymap::parse(
        "[panel]\nj = \"panel_down\"\n\nd = \"delete_selection\"\n",
        Path::new("/c/querion/keymap.toml"),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let errors = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .err()
        .unwrap_or_default();
    let shown: Vec<String> = errors.iter().map(ToString::to_string).collect();
    assert_eq!(
        shown,
        ["/c/querion/keymap.toml:4: delete_selection edits text and cannot run in a panel"]
    );
}

#[test]
fn grow_and_shrink_the_last_focused_dock_by_count() {
    let (mut editor, _) = editor();
    keys(&mut editor, "C-w >");
    assert_eq!(editor.message(), Some("no dock to resize"));
    keys(&mut editor, "space q t C-w + esc");
    assert_eq!(editor.docks().get(DockSide::Bottom).size(), 14);
    keys(&mut editor, "3 C-w -");
    assert_eq!(editor.docks().get(DockSide::Bottom).size(), 8);
    keys(&mut editor, "9 C-w <");
    assert_eq!(editor.docks().get(DockSide::Bottom).size(), 3);
    assert!(editor.resize_dock(DockSide::Bottom, 500));
    assert_eq!(editor.docks().get(DockSide::Bottom).size(), 100);
}

#[test]
fn docks_come_back_with_the_session() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space q t C-w + C-w +");
    let workspace = editor.session().unwrap_or_else(|| panic!("no session"));
    let docks = &workspace.windows[0].docks;
    assert!(docks.bottom.open);
    assert_eq!(docks.bottom.size, Some(16));
    assert_eq!(docks.bottom.active.as_deref(), Some("database"));
    assert_eq!(docks.bottom.panels, ["database".to_owned()]);
    let mut restored = Editor::with_builtin_commands();
    restored.set_panel_settings(PanelSettings {
        database: DockSide::Bottom,
        ..PanelSettings::default()
    });
    restored.restore_session(workspace);
    assert!(panel_focused(&restored));
    assert_eq!(restored.docks().get(DockSide::Bottom).size(), 16);
}

#[test]
fn a_session_without_docks_loads_with_closed_docks() {
    let (editor, _) = editor();
    let mut workspace = editor.session().unwrap_or_else(|| panic!("no session"));
    workspace.windows[0].docks = SavedDocks::default();
    workspace.windows[0].focus_panel = None;
    let mut value = serde_json::to_value(&workspace).unwrap_or_else(|err| panic!("{err}"));
    if let Some(object) = value["windows"][0].as_object_mut() {
        assert!(object.remove("docks").is_some());
        assert!(object.remove("focus-panel").is_some());
    }
    let back: querion_editor::Workspace =
        serde_json::from_value(value).unwrap_or_else(|err| panic!("{err}"));
    let mut restored = Editor::with_builtin_commands();
    restored.restore_session(back);
    for side in DockSide::ALL {
        assert!(!restored.docks().get(side).is_open());
    }
    assert_eq!(restored.docks().get(DockSide::Bottom).size(), 12);
    assert!(matches!(restored.focused_on(), Focus::View(_)));
}

#[test]
fn clicks_select_focus_and_open() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space - esc");
    editor.set_dock_size(DockSide::Bottom, 10, 80);
    assert_eq!(editor.click_panel(DockSide::Bottom, 1, 1), Ok(true));
    assert!(panel_focused(&editor));
    assert_eq!(selected(&editor), 1);
    let rows = |editor: &Editor| {
        editor
            .panel_of(PanelKind::Database)
            .map_or(0, |panel| panel.list().rows().len())
    };
    let before = rows(&editor);
    assert_eq!(editor.click_panel(DockSide::Bottom, 0, 2), Ok(true));
    assert_eq!(selected(&editor), 0);
    assert!(rows(&editor) > before);
    assert_eq!(editor.click_panel(DockSide::Bottom, 9, 1), Ok(true));
    assert_eq!(selected(&editor), 0);
}

#[test]
fn a_click_on_a_tab_shows_and_focuses_its_panel() {
    let (mut editor, _) = editor();
    let id = editor
        .panel_of(PanelKind::Database)
        .map_or_else(|| panic!("no panel"), querion_editor::Panel::id);
    assert!(!panel_focused(&editor));
    assert!(editor.click_panel_tab(id));
    assert!(panel_focused(&editor));
    assert!(editor.docks().get(DockSide::Bottom).is_open());
}

#[test]
fn the_wheel_scrolls_a_dock_s_list_and_keeps_the_selection_inside() {
    let connections = (0..30).fold(String::new(), |text, n| {
        text + &format!("[connections.c{n:02}]\nengine = \"sqlite\"\npath = \"/d/{n}.db\"\n")
    });
    let (mut editor, _) = editor();
    let databases = querion_config::Databases::parse(&connections, Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    keys(&mut editor, "space -");
    editor.set_dock_size(DockSide::Bottom, 5, 40);
    assert_eq!(selected(&editor), 0);
    assert!(!editor.scroll_panel(DockSide::Right, 1), "no panel there");
    assert!(!editor.scroll_panel(DockSide::Bottom, -1), "at the top");
    assert!(editor.scroll_panel(DockSide::Bottom, 10));
    assert_eq!(selected(&editor), 11, "a row of margin below the top");
    assert!(editor.scroll_panel(DockSide::Bottom, 100));
    assert_eq!(selected(&editor), 26);
    assert!(!editor.scroll_panel(DockSide::Bottom, 1), "at the bottom");
    assert!(editor.scroll_panel(DockSide::Bottom, -100));
    assert_eq!(selected(&editor), 3, "a row of margin above the bottom");
}

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::common::keys;
use querion_config::keymap::{self, KeymapFile};
use querion_core::{Rope, Selection};
use querion_editor::{
    Diagnostic, DockSide, DocumentId, Editor, FileText, Focus, Keymap, Mode, PanelKind,
    PanelSettings, Place, Request, SavedDocks, Severity, ViewId, Where, cursor_position,
};

const TEXT: &str = "zero\none\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";

fn file(text: &str) -> FileText {
    FileText::new(Rope::from_str(text))
}

fn open(editor: &mut Editor, path: &str, text: &str) -> DocumentId {
    editor.open_file(PathBuf::from(path), file(text), Place::Focused)
}

/// `/t/a.txt` holding `TEXT` in the only view, with the built-in keymap.
fn editor() -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_directories(PathBuf::from("/t"), PathBuf::from("/t"));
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

fn go(editor: &mut Editor, line: usize) {
    let at = editor.focused_document().text().line_to_char(line);
    let view = editor.focused();
    editor
        .set_selection(view, Selection::single(at, at + 1))
        .unwrap_or_else(|err| panic!("{err}"));
}

fn panel_focused(editor: &Editor, kind: PanelKind) -> bool {
    let id = editor.panel_of(kind).map(querion_editor::Panel::id);
    matches!(editor.focused_on(), Focus::Panel(panel) if Some(panel) == id)
}

fn rows(editor: &Editor, kind: PanelKind) -> Vec<String> {
    editor.panel_of(kind).map_or_default(|panel| {
        panel
            .list()
            .rows()
            .iter()
            .map(|row| {
                let mut text = format!("{}{}", "  ".repeat(usize::from(row.depth)), row.label);
                if !row.right.is_empty() {
                    text.push_str(" | ");
                    text.push_str(&row.right);
                }
                text
            })
            .collect()
    })
}

fn selected(editor: &Editor, kind: PanelKind) -> usize {
    editor
        .panel_of(kind)
        .map_or(usize::MAX, |panel| panel.list().selected())
}

fn diagnostic(start: usize, end: usize, severity: Severity, message: &str) -> Diagnostic {
    Diagnostic {
        start,
        end,
        severity,
        message: message.to_owned(),
        source: Some("rustc".to_owned()),
        code: None,
        docs: None,
        server: 0,
    }
}

fn set_diagnostics(editor: &mut Editor, doc: DocumentId, items: Vec<Diagnostic>) {
    editor
        .set_diagnostics(doc, items)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.settle_panels();
}

#[test]
fn a_toggle_opens_and_focuses_then_closes_and_returns() {
    let (mut editor, _) = editor();
    let view = editor.focused();
    keys(&mut editor, "space -");
    assert!(panel_focused(&editor, PanelKind::Problems));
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
fn the_panel_key_goes_there_and_back() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space d");
    assert!(panel_focused(&editor, PanelKind::Problems));
    keys(&mut editor, "space d");
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    keys(&mut editor, "space l");
    assert!(panel_focused(&editor, PanelKind::Locations));
    keys(&mut editor, "esc");
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    assert!(editor.docks().get(DockSide::Bottom).is_open());
    keys(&mut editor, "space l q");
    assert!(!editor.docks().get(DockSide::Bottom).is_open());
    assert!(matches!(editor.focused_on(), Focus::View(_)));
}

#[test]
fn entering_a_panel_ends_insert_mode() {
    let (mut editor, _) = editor();
    keys(&mut editor, "i");
    assert_eq!(editor.mode(), Mode::Insert);
    editor.run_typed("problems", Instant::now()).ok();
    assert_eq!(editor.mode(), Mode::Normal);
    assert!(panel_focused(&editor, PanelKind::Problems));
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
    assert!(panel_focused(&editor, PanelKind::Problems));
    keys(&mut editor, "C-w k");
    assert_eq!(editor.focused_on(), Focus::View(b));
}

#[test]
fn side_docks_are_entered_from_the_edge_views() {
    let (mut editor, _) = editor();
    editor.set_panel_settings(PanelSettings {
        problems: DockSide::Left,
        locations: DockSide::Right,
        database: DockSide::Bottom,
        ..PanelSettings::default()
    });
    let left = editor.focused();
    keys(&mut editor, "C-w v");
    let right = editor.focused();
    keys(&mut editor, "C-w l");
    assert_eq!(editor.focused_on(), Focus::View(right));
    keys(&mut editor, "space [ esc space ] esc");
    keys(&mut editor, "C-w l");
    assert!(panel_focused(&editor, PanelKind::Locations));
    keys(&mut editor, "C-w h");
    assert_eq!(editor.focused_on(), Focus::View(right));
    keys(&mut editor, "C-w h C-w h");
    assert!(panel_focused(&editor, PanelKind::Problems));
    keys(&mut editor, "C-w j");
    assert!(panel_focused(&editor, PanelKind::Problems));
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
    keys(&mut editor, "space d");
    editor.set_dock_size(DockSide::Bottom, 0, 80);
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    keys(&mut editor, "C-w j");
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    editor.set_dock_size(DockSide::Bottom, 5, 80);
    keys(&mut editor, "C-w j");
    assert!(panel_focused(&editor, PanelKind::Problems));
}

#[test]
fn text_commands_never_run_from_a_panel() {
    let (mut editor, doc) = editor();
    keys(&mut editor, "space d d x i");
    assert!(panel_focused(&editor, PanelKind::Problems));
    let text = editor
        .document(doc)
        .map_or_default(|doc| doc.text().to_string());
    assert_eq!(text, TEXT);
    assert_eq!(editor.mode(), Mode::Normal);
}

#[test]
fn global_commands_run_from_a_panel() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space d space b");
    assert!(editor.picker().is_some());
    keys(&mut editor, "esc");
    keys(&mut editor, ":");
    assert!(editor.prompt().is_some());
}

#[test]
fn a_text_command_from_the_palette_returns_to_the_view_first() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space d");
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
    keys(&mut editor, "space d C-w + esc");
    assert_eq!(editor.docks().get(DockSide::Bottom).size(), 14);
    keys(&mut editor, "3 C-w -");
    assert_eq!(editor.docks().get(DockSide::Bottom).size(), 8);
    keys(&mut editor, "9 C-w <");
    assert_eq!(editor.docks().get(DockSide::Bottom).size(), 3);
    assert!(editor.resize_dock(DockSide::Bottom, 500));
    assert_eq!(editor.docks().get(DockSide::Bottom).size(), 100);
}

/// `a.txt` with two problems, `b.rs` with one, both open.
fn with_problems() -> (Editor, DocumentId, DocumentId) {
    let (mut editor, a) = editor();
    let b = open(&mut editor, "/t/src/b.rs", "fn main() {}\nlet x;\n");
    editor.show_document(a).ok();
    set_diagnostics(
        &mut editor,
        a,
        vec![
            diagnostic(5, 8, Severity::Warning, "unused\nmore"),
            diagnostic(13, 14, Severity::Error, "bad"),
        ],
    );
    set_diagnostics(
        &mut editor,
        b,
        vec![diagnostic(17, 18, Severity::Error, "type")],
    );
    (editor, a, b)
}

#[test]
fn problems_are_grouped_by_file_and_ordered_by_severity() {
    let (editor, _, _) = with_problems();
    assert_eq!(
        rows(&editor, PanelKind::Problems),
        [
            "a.txt | E1 W1",
            "  bad | 4:1",
            "  unused | 2:1",
            "b.rs | E1",
            "  type | 2:5",
        ]
    );
    let panel = editor
        .panel_of(PanelKind::Problems)
        .unwrap_or_else(|| panic!("no panel"));
    assert_eq!(panel.count(), "E2 W1");
    assert_eq!(panel.list().rows()[1].detail, "rustc");
    assert_eq!(panel.list().rows()[3].detail, "src");
}

#[test]
fn problems_rebuild_only_when_diagnostics_change() {
    let (mut editor, a, _) = with_problems();
    keys(&mut editor, "space d j j j");
    assert_eq!(selected(&editor, PanelKind::Problems), 3);
    set_diagnostics(&mut editor, a, Vec::new());
    assert_eq!(
        rows(&editor, PanelKind::Problems),
        ["b.rs | E1", "  type | 2:5"]
    );
    assert_eq!(selected(&editor, PanelKind::Problems), 0);
    set_diagnostics(&mut editor, a, vec![diagnostic(0, 1, Severity::Hint, "h")]);
    assert_eq!(rows(&editor, PanelKind::Problems)[0], "a.txt");
    assert_eq!(
        rows(&editor, PanelKind::Problems)[selected(&editor, PanelKind::Problems)],
        "b.rs | E1"
    );
}

#[test]
fn no_problems_is_one_row() {
    let (mut editor, _) = editor();
    editor.settle_panels();
    assert_eq!(
        rows(&editor, PanelKind::Problems),
        ["No problems in open files"]
    );
    let panel = editor
        .panel_of(PanelKind::Problems)
        .unwrap_or_else(|| panic!("no panel"));
    assert_eq!(panel.count(), "");
}

#[test]
fn moving_in_problems_previews_and_ret_goes_there() {
    let (mut editor, a, b) = with_problems();
    let before = editor.focused_view().jumps().entries().len();
    keys(&mut editor, "space d j");
    assert!(panel_focused(&editor, PanelKind::Problems));
    assert_eq!(line(&editor), 3);
    assert_eq!(editor.focused_view().jumps().entries().len(), before);
    keys(&mut editor, "j");
    assert_eq!(line(&editor), 1);
    keys(&mut editor, "j j");
    assert_eq!(editor.focused_view().document(), b);
    keys(&mut editor, "ret");
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    assert_eq!(editor.focused_view().document(), b);
    let entries = editor.focused_view().jumps().entries();
    let last = entries.last().unwrap_or_else(|| panic!("no jump"));
    assert_eq!(last.at(), &Where::Open(a));
    assert_eq!(cursor_position(TEXT.into(), last.selection().primary()), 0);
}

#[test]
fn preview_can_be_turned_off() {
    let (mut editor, _, _) = with_problems();
    editor.set_panel_settings(PanelSettings {
        preview: false,
        ..PanelSettings::default()
    });
    keys(&mut editor, "space d j j");
    assert_eq!(line(&editor), 0);
    keys(&mut editor, "ret");
    assert_eq!(line(&editor), 1);
}

#[test]
fn ret_on_a_group_folds_it_and_h_l_too() {
    let (mut editor, _, _) = with_problems();
    keys(&mut editor, "space d ret");
    assert_eq!(rows(&editor, PanelKind::Problems).len(), 3);
    keys(&mut editor, "l");
    assert_eq!(rows(&editor, PanelKind::Problems).len(), 5);
    keys(&mut editor, "j h");
    assert_eq!(rows(&editor, PanelKind::Problems).len(), 3);
    assert_eq!(selected(&editor, PanelKind::Problems), 0);
    keys(&mut editor, "G");
    assert_eq!(selected(&editor, PanelKind::Problems), 2);
    keys(&mut editor, "g g");
    assert_eq!(selected(&editor, PanelKind::Problems), 0);
}

#[test]
fn the_filter_narrows_rows_and_keeps_or_clears() {
    let (mut editor, _, _) = with_problems();
    keys(&mut editor, "space d / t y");
    assert_eq!(
        rows(&editor, PanelKind::Problems),
        ["b.rs | E1", "  type | 2:5"]
    );
    let list = editor
        .panel_of(PanelKind::Problems)
        .map_or_else(|| panic!("no panel"), |panel| panel.list().clone());
    assert_eq!(list.filter(), Some("ty"));
    assert_eq!(list.filter_cursor(), Some(2));
    keys(&mut editor, "ret");
    assert!(panel_focused(&editor, PanelKind::Problems));
    assert_eq!(rows(&editor, PanelKind::Problems).len(), 2);
    keys(&mut editor, "/ esc");
    assert_eq!(rows(&editor, PanelKind::Problems).len(), 5);
    let at = selected(&editor, PanelKind::Problems);
    keys(&mut editor, "/ C-n");
    assert_ne!(selected(&editor, PanelKind::Problems), at);
    keys(&mut editor, "C-p");
    assert_eq!(selected(&editor, PanelKind::Problems), at);
}

#[test]
fn tab_switches_the_panels_of_a_dock() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space d tab");
    assert!(panel_focused(&editor, PanelKind::Locations));
    keys(&mut editor, "S-tab");
    assert!(panel_focused(&editor, PanelKind::Problems));
}

/// Marks `a`, `b`, `c` on lines 2, 5 and 8.
fn marked() -> (Editor, DocumentId) {
    let (mut editor, doc) = editor();
    for (name, line) in [('a', 2), ('b', 5), ('c', 8)] {
        go(&mut editor, line);
        keys(&mut editor, &format!("M {name}"));
    }
    go(&mut editor, 0);
    (editor, doc)
}

#[test]
fn c_q_keeps_every_matched_row_and_stays_in_the_view() {
    let (mut editor, _) = marked();
    keys(&mut editor, "space ' C-q");
    assert!(editor.picker().is_none());
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    assert_eq!(
        rows(&editor, PanelKind::Locations),
        ["a.txt | 3", "  two | 3:1", "  five | 6:1", "  eight | 9:1"]
    );
    assert_eq!(selected(&editor, PanelKind::Locations), 1);
    let panel = editor
        .panel_of(PanelKind::Locations)
        .unwrap_or_else(|| panic!("no panel"));
    assert_eq!(panel.title(), "Marks");
    assert_eq!(panel.count(), "3");
    let bottom = editor.docks().get(DockSide::Bottom);
    assert!(bottom.is_open());
    assert_eq!(bottom.active(), Some(panel.id()));
}

#[test]
fn c_q_takes_the_marked_rows_in_item_order() {
    let (mut editor, _) = marked();
    keys(&mut editor, "space ' tab down tab C-q");
    assert_eq!(
        rows(&editor, PanelKind::Locations),
        ["a.txt | 2", "  two | 3:1", "  eight | 9:1"]
    );
}

#[test]
fn c_q_takes_the_matched_rows_in_rank_order() {
    let (mut editor, _) = marked();
    keys(&mut editor, "space ' f i v");
    crate::picker::answer(&mut editor);
    keys(&mut editor, "C-q");
    assert_eq!(
        rows(&editor, PanelKind::Locations),
        ["a.txt | 1", "  five | 6:1"]
    );
}

#[test]
fn bracket_q_steps_through_the_locations_wrapping() {
    let (mut editor, _) = marked();
    keys(&mut editor, "] l");
    assert_eq!(editor.message(), Some("no locations"));
    keys(&mut editor, "space ' C-q ] l");
    assert_eq!(line(&editor), 2);
    assert_eq!(editor.message(), Some("location 1 of 3"));
    keys(&mut editor, "] l ] l");
    assert_eq!(line(&editor), 8);
    keys(&mut editor, "] l");
    assert_eq!(
        (line(&editor), editor.message()),
        (2, Some("location 1 of 3"))
    );
    keys(&mut editor, "[ l");
    assert_eq!(
        (line(&editor), editor.message()),
        (8, Some("location 3 of 3"))
    );
    assert_eq!(selected(&editor, PanelKind::Locations), 3);
    keys(&mut editor, "C-o");
    assert_eq!(line(&editor), 2);
}

#[test]
fn locations_follow_edits() {
    let (mut editor, doc) = marked();
    keys(&mut editor, "space ' C-q");
    go(&mut editor, 0);
    keys(&mut editor, "i n e w ret esc");
    keys(&mut editor, "] l");
    assert_eq!(line(&editor), 3);
    editor.settle_panels();
    assert_eq!(rows(&editor, PanelKind::Locations)[1], "  two | 4:1");
    go(&mut editor, 6);
    keys(&mut editor, "x d");
    let text = editor
        .document(doc)
        .map_or_default(|doc| doc.text().to_string());
    assert!(!text.contains("five"), "{text}");
    keys(&mut editor, "] l");
    assert_eq!(line(&editor), 6);
}

#[test]
fn a_closed_file_previews_as_one_preview_document() {
    let (mut editor, a) = editor();
    let b = open(&mut editor, "/t/b.txt", "bee\none\n");
    let c = open(&mut editor, "/t/c.txt", "sea\none\ntwo\n");
    go(&mut editor, 1);
    keys(&mut editor, "M c");
    editor.show_document(b).ok();
    go(&mut editor, 1);
    keys(&mut editor, "M b");
    editor.show_document(a).ok();
    editor.close_document(b).ok();
    editor.close_document(c).ok();
    editor.take_requests();
    keys(&mut editor, "space ' C-q space l k");
    let opened = |editor: &mut Editor| -> Vec<PathBuf> {
        editor
            .take_requests()
            .into_iter()
            .filter_map(|request| match request {
                Request::Open { path, .. } => Some(path),
                _ => None,
            })
            .collect()
    };
    keys(&mut editor, "j");
    assert_eq!(opened(&mut editor), [PathBuf::from("/t/b.txt")]);
    let b = open(&mut editor, "/t/b.txt", "bee\none\n");
    assert_eq!(editor.preview_document(), Some(b));
    assert_eq!(line(&editor), 1);
    keys(&mut editor, "j j");
    assert_eq!(opened(&mut editor), [PathBuf::from("/t/c.txt")]);
    let c = open(&mut editor, "/t/c.txt", "sea\none\ntwo\n");
    assert_eq!(editor.preview_document(), Some(c));
    assert!(editor.document(b).is_err());
    assert!(editor.dashboard().is_none());
    keys(&mut editor, "ret");
    assert_eq!(editor.preview_document(), None);
    assert!(editor.document(c).is_ok());
}

#[test]
fn an_edit_makes_the_preview_document_ordinary() {
    let (mut editor, a) = editor();
    let b = open(&mut editor, "/t/b.txt", "bee\none\n");
    go(&mut editor, 1);
    keys(&mut editor, "M b");
    editor.show_document(a).ok();
    editor.close_document(b).ok();
    keys(&mut editor, "space ' C-q space l k j");
    let b = open(&mut editor, "/t/b.txt", "bee\none\n");
    assert_eq!(editor.preview_document(), Some(b));
    keys(&mut editor, "esc i x esc");
    assert_eq!(editor.preview_document(), None);
}

#[test]
fn docks_come_back_with_the_session() {
    let (mut editor, _) = editor();
    keys(&mut editor, "space l C-w + C-w +");
    let workspace = editor.session().unwrap_or_else(|| panic!("no session"));
    let docks = &workspace.windows[0].docks;
    assert!(docks.bottom.open);
    assert_eq!(docks.bottom.size, Some(16));
    assert_eq!(docks.bottom.active.as_deref(), Some("locations"));
    assert_eq!(
        docks.bottom.panels,
        ["problems".to_owned(), "locations".to_owned()]
    );
    let mut restored = Editor::with_builtin_commands();
    restored.restore_session(workspace);
    assert!(panel_focused(&restored, PanelKind::Locations));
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
    let (mut editor, _, b) = with_problems();
    keys(&mut editor, "space - esc");
    editor.set_dock_size(DockSide::Bottom, 10, 80);
    assert_eq!(editor.click_panel(DockSide::Bottom, 4, 1), Ok(true));
    assert!(panel_focused(&editor, PanelKind::Problems));
    assert_eq!(selected(&editor, PanelKind::Problems), 4);
    assert_eq!(editor.click_panel(DockSide::Bottom, 4, 2), Ok(true));
    assert_eq!(editor.focused_view().document(), b);
    assert!(matches!(editor.focused_on(), Focus::View(_)));
    let locations = editor
        .panel_of(PanelKind::Locations)
        .map_or_else(|| panic!("no panel"), querion_editor::Panel::id);
    assert!(editor.click_panel_tab(locations));
    assert!(panel_focused(&editor, PanelKind::Locations));
}

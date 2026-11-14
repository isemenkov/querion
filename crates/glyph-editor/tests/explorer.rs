use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_config::Experiments;
use glyph_core::Rope;
use glyph_editor::{
    Cell, CellStyle, Diagnostic, DirEntry, Editor, EditorError, EntryKind, Explorer, ExplorerMode,
    Invocation, PickerId, PreviewBody, PreviewFile, Prompt, PromptKind, Ranked, Request, Row,
};

use crate::common::{keys, try_keys};
use crate::picker::{ROOT, editor, file_picker, open};

pub(crate) fn on() -> Editor {
    let mut editor = editor();
    let mut experiments = Experiments::default();
    assert!(experiments.set("explorer", true));
    editor.set_experiments(experiments);
    editor.set_home(Some(PathBuf::from("/home/u")));
    editor.set_picker_room(10, None);
    editor
}

pub(crate) fn run(editor: &mut Editor, name: &str) {
    editor
        .run(name, Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{name}: {err}"));
}

/// The `ListDir` requests asked for, as `(explorer, generation, dir, hidden)`.
pub(crate) fn listings(editor: &mut Editor) -> Vec<(PickerId, u64, PathBuf, bool)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::ListDir {
                explorer,
                generation,
                dir,
                hidden,
            } => Some((explorer, generation, dir, hidden)),
            _ => None,
        })
        .collect()
}

/// The one listing asked for.
pub(crate) fn listing(editor: &mut Editor) -> (PickerId, u64, PathBuf) {
    let asked = listings(editor);
    let [(explorer, generation, dir, _)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    (*explorer, *generation, dir.clone())
}

pub(crate) fn entry(name: &str) -> DirEntry {
    let (name, kind) = match name.strip_suffix('/') {
        Some(name) => (name, EntryKind::Dir),
        None => (name, EntryKind::File),
    };
    DirEntry {
        name: name.to_owned(),
        kind,
        link: None,
    }
}

/// Answers the listing asked for with `names`, a `/` after a directory's.
pub(crate) fn answer(editor: &mut Editor, names: &[&str]) -> PathBuf {
    let (explorer, generation, dir) = listing(editor);
    let entries = names.iter().map(|name| entry(name)).collect();
    assert!(editor.explorer_listed(explorer, generation, entries, true));
    dir
}

pub(crate) fn open_at(editor: &mut Editor, names: &[&str]) -> PathBuf {
    run(editor, "exp_explorer_root");
    answer(editor, names)
}

pub(crate) fn explorer(editor: &Editor) -> &Explorer {
    editor.explorer().unwrap_or_else(|| panic!("no explorer"))
}

/// The names of the rows shown.
pub(crate) fn names(editor: &Editor) -> Vec<String> {
    let explorer = explorer(editor);
    (0..explorer.len())
        .filter_map(|n| explorer.row(n))
        .map(|(item, _)| item.cells[1].text.to_string())
        .collect()
}

pub(crate) fn selected_name(editor: &Editor) -> Option<String> {
    let explorer = explorer(editor);
    let (item, _) = explorer.row(explorer.selected()?)?;
    Some(item.cells[1].text.to_string())
}

#[test]
fn the_commands_need_the_experiment() {
    let mut editor = editor();
    assert_eq!(
        editor.run("exp_explorer", Invocation::new(Instant::now())),
        Err(EditorError::ExperimentOff("explorer".to_owned()))
    );
    assert_eq!(
        editor.run("exp_explorer_root", Invocation::new(Instant::now())),
        Err(EditorError::ExperimentOff("explorer".to_owned()))
    );
    assert!(editor.explorer().is_none());
    assert!(!editor.experiment("explorer"));
    assert!(on().experiment("explorer"));
}

#[test]
fn the_root_lists_and_rows_come_in_order() {
    let mut editor = on();
    let dir = open_at(&mut editor, &["src/", "a2", "a10"]);
    assert_eq!(dir, PathBuf::from(ROOT));
    assert_eq!(names(&editor), ["src", "a2", "a10"]);
    assert_eq!(selected_name(&editor).as_deref(), Some("src"));
    assert_eq!(editor.explorer_label().as_deref(), Some(ROOT));
    let first = explorer(&editor)
        .row(0)
        .map(|(item, _)| item.cells[0].clone());
    assert_eq!(first, Some(Cell::styled("▸", CellStyle::Dir)));
}

#[test]
fn the_document_directory_opens_on_its_row() {
    let mut editor = on();
    open(&mut editor, "/w/src/b.rs", "");
    run(&mut editor, "exp_explorer");
    let dir = answer(&mut editor, &["a.rs", "b.rs", "c.rs"]);
    assert_eq!(dir, PathBuf::from("/w/src"));
    assert_eq!(selected_name(&editor).as_deref(), Some("b.rs"));
}

#[test]
fn row_keys_move_and_stop_at_the_ends() {
    let mut editor = on();
    open_at(&mut editor, &["a", "b", "c", "d"]);
    keys(&mut editor, "k");
    assert_eq!(selected_name(&editor).as_deref(), Some("a"));
    keys(&mut editor, "j down C-n");
    assert_eq!(selected_name(&editor).as_deref(), Some("d"));
    keys(&mut editor, "j");
    assert_eq!(selected_name(&editor).as_deref(), Some("d"));
    keys(&mut editor, "g g");
    assert_eq!(selected_name(&editor).as_deref(), Some("a"));
    keys(&mut editor, "end");
    assert_eq!(selected_name(&editor).as_deref(), Some("d"));
    keys(&mut editor, "home up C-p");
    assert_eq!(selected_name(&editor).as_deref(), Some("a"));
    keys(&mut editor, "C-d");
    assert_eq!(selected_name(&editor).as_deref(), Some("d"));
    keys(&mut editor, "pageup");
    assert_eq!(selected_name(&editor).as_deref(), Some("a"));
}

#[test]
fn l_enters_and_h_goes_up_onto_the_directory_left() {
    let mut editor = on();
    open_at(&mut editor, &["docs/", "src/", "x"]);
    keys(&mut editor, "j l");
    let dir = answer(&mut editor, &["main.rs"]);
    assert_eq!(dir, PathBuf::from("/w/src"));
    keys(&mut editor, "h");
    let dir = answer(&mut editor, &["docs/", "src/", "x"]);
    assert_eq!(dir, PathBuf::from(ROOT));
    assert_eq!(selected_name(&editor).as_deref(), Some("src"));
    keys(&mut editor, "h");
    answer(&mut editor, &["w/"]);
    keys(&mut editor, "h");
    assert_eq!(listings(&mut editor), []);
    assert_eq!(explorer(&editor).dir(), Path::new("/"));
}

#[test]
fn ret_on_a_file_opens_it_and_closes() {
    let mut editor = on();
    open_at(&mut editor, &["a.rs"]);
    keys(&mut editor, "ret");
    assert!(editor.explorer().is_none());
    let opened = editor.take_requests().into_iter().any(
        |request| matches!(request, Request::Open { path, .. } if path == Path::new("/w/a.rs")),
    );
    assert!(opened);
}

#[test]
fn a_split_opens_beside() {
    let mut editor = on();
    let from = editor.focused();
    open_at(&mut editor, &["a.rs"]);
    keys(&mut editor, "C-v");
    assert!(editor.explorer().is_none());
    assert_eq!(
        editor.take_requests(),
        [Request::Open {
            path: PathBuf::from("/w/a.rs"),
            place: glyph_editor::Place::Split {
                from,
                axis: glyph_editor::Axis::Vertical,
            },
        }]
    );
}

#[test]
fn the_filter_ranks_names_and_esc_clears_it_then_closes() {
    let mut editor = on();
    let dir = open_at(&mut editor, &["alpha", "beta", "gamma"]);
    keys(&mut editor, "/ b e");
    assert_eq!(explorer(&editor).mode(), ExplorerMode::Filter);
    assert_eq!(explorer(&editor).filter(), Some("be"));
    let ranked: Vec<(PickerId, u64, String)> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::RankPicker {
                picker,
                generation,
                query,
                kind,
                ..
            } => {
                assert_eq!(kind, glyph_editor::PickerKind::Files { root: dir.clone() });
                Some((picker, generation, query))
            }
            _ => None,
        })
        .collect();
    let [(id, generation, query)] = ranked.as_slice() else {
        panic!("{ranked:?}");
    };
    assert_eq!(query, "be");
    let rows = Ranked {
        rows: vec![Row {
            item: 1,
            indices: Vec::new(),
        }]
        .into(),
        total: 1,
        ..Ranked::default()
    };
    assert!(editor.picker_ranked(*id, *generation, rows));
    assert_eq!(names(&editor), ["beta"]);
    keys(&mut editor, "ret");
    assert_eq!(explorer(&editor).mode(), ExplorerMode::Rows);
    assert_eq!(explorer(&editor).filter(), Some("be"));
    keys(&mut editor, "j");
    assert_eq!(selected_name(&editor).as_deref(), Some("beta"));
    keys(&mut editor, "esc");
    assert_eq!(explorer(&editor).filter(), None);
    assert_eq!(names(&editor).len(), 3);
    assert_eq!(selected_name(&editor).as_deref(), Some("beta"));
    keys(&mut editor, "esc");
    assert!(editor.explorer().is_none());
}

#[test]
fn letters_in_the_filter_are_typed_not_commands() {
    let mut editor = on();
    open_at(&mut editor, &["a", "b"]);
    keys(&mut editor, "/ q h l");
    assert_eq!(explorer(&editor).filter(), Some("qhl"));
    keys(&mut editor, "backspace backspace backspace backspace");
    assert_eq!(explorer(&editor).filter(), None);
    assert_eq!(explorer(&editor).mode(), ExplorerMode::Rows);
}

#[test]
fn tab_searches_every_file_below_and_h_leaves() {
    let mut editor = on();
    open_at(&mut editor, &["src/", "a.rs"]);
    keys(&mut editor, "tab");
    let requests = editor.take_requests();
    let [Request::ListFiles { picker, root }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    assert_eq!(root, Path::new(ROOT));
    assert!(explorer(&editor).deep());
    assert_eq!(editor.listing_id(), Some(*picker));
    let labels = vec!["a.rs".to_owned(), "src/main.rs".to_owned()];
    assert!(editor.picker_items(*picker, labels, true));
    assert_eq!(names(&editor), ["a.rs", "src/main.rs"]);
    keys(&mut editor, "j ret");
    assert!(editor.explorer().is_none());

    let mut editor = on();
    open_at(&mut editor, &["src/", "a.rs"]);
    keys(&mut editor, "tab");
    editor.take_requests();
    keys(&mut editor, "h");
    assert!(!explorer(&editor).deep());
    answer(&mut editor, &["src/", "a.rs"]);
    assert_eq!(names(&editor), ["src", "a.rs"]);
}

#[test]
fn home_document_and_root_keys_go_there() {
    let mut editor = on();
    open(&mut editor, "/w/src/b.rs", "");
    open_at(&mut editor, &["src/"]);
    keys(&mut editor, "~");
    assert_eq!(listing(&mut editor).2, PathBuf::from("/home/u"));
    assert_eq!(editor.explorer_label().as_deref(), Some("~"));
    keys(&mut editor, "-");
    let dir = answer(&mut editor, &["b.rs"]);
    assert_eq!(dir, PathBuf::from("/w/src"));
    assert_eq!(selected_name(&editor).as_deref(), Some("b.rs"));
    keys(&mut editor, "_");
    assert_eq!(listing(&mut editor).2, PathBuf::from(ROOT));
}

#[test]
fn dot_toggles_hidden_entries_for_this_run() {
    let mut editor = on();
    open_at(&mut editor, &["a"]);
    keys(&mut editor, ".");
    let asked = listings(&mut editor);
    assert_eq!(asked.len(), 1);
    assert!(asked[0].3);
    keys(&mut editor, "q");
    run(&mut editor, "exp_explorer_root");
    assert!(listings(&mut editor)[0].3);
}

#[test]
fn question_mark_lists_the_keys_until_the_next_key() {
    let mut editor = on();
    open_at(&mut editor, &["a", "b"]);
    keys(&mut editor, "?");
    assert!(explorer(&editor).help());
    keys(&mut editor, "j");
    assert!(!explorer(&editor).help());
    assert_eq!(selected_name(&editor).as_deref(), Some("b"));
}

#[test]
fn a_refresh_keeps_the_rows_and_the_selection_by_name() {
    let mut editor = on();
    open_at(&mut editor, &["a", "b", "c"]);
    keys(&mut editor, "j j");
    editor.refresh_explorer();
    let (explorer_id, generation, _) = listing(&mut editor);
    assert_eq!(names(&editor), ["a", "b", "c"]);
    let entries = ["new", "c", "z"].iter().map(|name| entry(name)).collect();
    assert!(editor.explorer_listed(explorer_id, generation, entries, true));
    assert_eq!(names(&editor), ["new", "c", "z"]);
    assert_eq!(selected_name(&editor).as_deref(), Some("c"));
}

#[test]
fn an_older_listing_is_dropped() {
    let mut editor = on();
    run(&mut editor, "exp_explorer_root");
    let (id, old, _) = listing(&mut editor);
    editor.refresh_explorer();
    let (_, new, _) = listing(&mut editor);
    assert!(!editor.explorer_listed(id, old, vec![entry("stale")], true));
    assert!(editor.explorer_listed(id, new, vec![entry("fresh")], true));
    assert_eq!(names(&editor), ["fresh"]);
}

#[test]
fn listings_stream_in_chunks() {
    let mut editor = on();
    run(&mut editor, "exp_explorer_root");
    let (id, generation, _) = listing(&mut editor);
    let chunk = |from: usize| {
        (from..from + 512)
            .map(|n| entry(&format!("f{n}")))
            .collect()
    };
    assert!(editor.explorer_listed(id, generation, chunk(0), false));
    assert!(explorer(&editor).is_stale());
    assert!(editor.explorer_listed(id, generation, chunk(512), true));
    assert!(!explorer(&editor).is_stale());
    assert_eq!(explorer(&editor).len(), 1024);
}

#[test]
fn empty_and_unreadable_directories_say_so() {
    let mut editor = on();
    open_at(&mut editor, &[]);
    assert!(explorer(&editor).is_empty_dir());
    keys(&mut editor, "_");
    let (id, generation, _) = listing(&mut editor);
    assert!(editor.explorer_list_failed(id, generation, "Permission denied"));
    assert_eq!(
        explorer(&editor).error(),
        Some("cannot read /w: Permission denied")
    );
    keys(&mut editor, "h");
    assert_eq!(listing(&mut editor).2, PathBuf::from("/"));
}

#[test]
fn a_save_into_the_directory_lists_it_again() {
    let mut editor = on();
    let doc = open(&mut editor, "/w/a.rs", "x");
    open_at(&mut editor, &["a.rs"]);
    editor
        .mark_saved(doc, glyph_core::Revision::ROOT)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(listings(&mut editor).len(), 1);
}

#[test]
fn rows_mark_open_modified_documents_and_diagnostics_rolled_up() {
    let mut editor = on();
    open(&mut editor, "/w/a.rs", "x");
    let b = open(&mut editor, "/w/src/b.rs", "one two");
    keys(&mut editor, "i X esc");
    let diagnostic = |severity| Diagnostic {
        start: 0,
        end: 1,
        severity,
        message: String::new(),
        source: None,
        code: None,
    };
    editor
        .set_diagnostics(
            b,
            vec![
                diagnostic(glyph_editor::Severity::Error),
                diagnostic(glyph_editor::Severity::Error),
                diagnostic(glyph_editor::Severity::Warning),
            ],
        )
        .unwrap_or_else(|err| panic!("{err}"));
    open_at(&mut editor, &["src/", "a.rs", "c.rs"]);
    let cells = |n: usize| -> Vec<String> {
        let explorer = explorer(&editor);
        explorer.row(n).map_or_else(Vec::new, |(item, _)| {
            item.cells[3..]
                .iter()
                .map(|cell| cell.text.to_string())
                .collect()
        })
    };
    assert_eq!(cells(0), ["●+", "E2", "W1"]);
    assert_eq!(cells(1), ["●", "", ""]);
    assert_eq!(cells(2), ["", "", ""]);
}

#[test]
fn opening_the_explorer_closes_a_prompt_or_picker_and_the_other_way() {
    let mut editor = on();
    file_picker(&mut editor);
    run(&mut editor, "exp_explorer_root");
    assert!(editor.picker().is_none());
    assert!(editor.explorer().is_some());
    editor.take_requests();
    keys(&mut editor, "q");
    keys(&mut editor, ":");
    run(&mut editor, "exp_explorer_root");
    assert!(editor.prompt().is_none());
    editor.take_requests();
    keys(&mut editor, "q");
    run(&mut editor, "exp_explorer_root");
    run(&mut editor, "file_picker");
    assert!(editor.explorer().is_none());
    assert!(editor.picker().is_some());
}

#[test]
fn insert_mode_opens_nothing() {
    let mut editor = on();
    keys(&mut editor, "i");
    run(&mut editor, "exp_explorer");
    assert!(editor.explorer().is_none());
}

#[test]
fn the_recovery_offer_waits_for_the_explorer() {
    let mut editor = on();
    run(&mut editor, "exp_explorer_root");
    editor.offer_recovery(&["a.txt".to_owned()]);
    assert!(editor.prompt().is_none());
    keys(&mut editor, "q");
    assert!(matches!(
        editor.prompt().map(Prompt::kind),
        Some(PromptKind::Recover)
    ));
}

#[test]
fn the_root_command_opens_where_it_was_left() {
    let mut editor = on();
    open_at(&mut editor, &["src/"]);
    keys(&mut editor, "l");
    answer(&mut editor, &["a.rs", "b.rs"]);
    keys(&mut editor, "j q");
    run(&mut editor, "exp_explorer_root");
    let dir = answer(&mut editor, &["a.rs", "b.rs"]);
    assert_eq!(dir, PathBuf::from("/w/src"));
    assert_eq!(selected_name(&editor).as_deref(), Some("b.rs"));
}

#[test]
fn previews_show_a_file_and_list_a_directory() {
    let mut editor = on();
    editor.set_picker_room(10, Some(9));
    open(&mut editor, "/w/open.rs", "unsaved\n");
    open_at(&mut editor, &["src/", "closed.rs", "open.rs"]);
    let asked: Vec<(PickerId, u64, PathBuf, bool)> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::PreviewDir {
                picker,
                generation,
                path,
                hidden,
            } => Some((picker, generation, path, hidden)),
            _ => None,
        })
        .collect();
    let [(id, generation, path, false)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!(path, Path::new("/w/src"));
    assert!(matches!(
        editor.picker_preview().map(|pane| pane.body),
        Some(PreviewBody::Loading)
    ));
    let listing = PreviewFile::Listing("main.rs\n".to_owned());
    assert!(editor.preview_result(*id, *generation, path.clone(), listing));
    let pane = editor
        .picker_preview()
        .unwrap_or_else(|| panic!("no preview"));
    assert_eq!(pane.title, "src/");
    assert!(matches!(pane.body, PreviewBody::Plain(text) if text == "main.rs\n"));
    keys(&mut editor, "j");
    let asked = editor.take_requests();
    assert!(
        asked.iter().any(
            |request| matches!(request, Request::Preview { path, .. } if path == Path::new("/w/closed.rs"))
        ),
        "{asked:?}"
    );
    keys(&mut editor, "j");
    let pane = editor
        .picker_preview()
        .unwrap_or_else(|| panic!("no preview"));
    assert!(
        matches!(pane.body, PreviewBody::Text { text, .. } if *text == Rope::from_str("unsaved\n"))
    );
    keys(&mut editor, "v");
    assert!(!editor.picker_shows_preview());
    assert!(editor.picker_preview().is_none());
    keys(&mut editor, "A-p");
    assert!(editor.picker_shows_preview());
}

#[test]
fn clicks_select_and_a_double_click_opens() {
    let mut editor = on();
    open_at(&mut editor, &["a", "b"]);
    assert_eq!(editor.click_explorer(1, 1), Ok(true));
    assert_eq!(selected_name(&editor).as_deref(), Some("b"));
    assert_eq!(editor.click_explorer(5, 1), Ok(false));
    assert_eq!(editor.click_explorer(0, 2), Ok(true));
    assert!(editor.explorer().is_none());
    assert!(try_keys(&mut editor, "j").is_ok());
}

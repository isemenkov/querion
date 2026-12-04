use std::path::PathBuf;
use std::time::{Duration, Instant};

use querion_config::{Color, KeymapFile, keymap};
use querion_core::position::Encoding;
use querion_core::{Rope, Selection};
use querion_editor::{
    DocumentId, Editor, InlayContent, Invocation, Keymap, Mode, Request, ServerFeatures,
};

use crate::common::{file_editor, keys};

const RED: [u8; 4] = [0xff, 0, 0, 0xff];
const BLUE: [u8; 4] = [0, 0, 0xff, 0xff];

/// The swatches of the focused view's document once the editor took its
/// requests.
fn swatches(editor: &mut Editor) -> Vec<(usize, [u8; 4])> {
    editor.take_requests();
    editor
        .inlays(editor.focused(), 0..usize::MAX)
        .iter()
        .filter_map(|inlay| match inlay.content {
            InlayContent::Swatch { color } => Some((inlay.pos, color.0)),
            InlayContent::Text { .. } => None,
        })
        .collect()
}

fn run(editor: &mut Editor, command: &str) {
    assert_eq!(editor.run(command, Invocation::new(Instant::now())), Ok(()));
}

#[test]
fn colors_in_a_file_get_swatches_by_the_language_formats() {
    let text = "#[a|]# { color: #ff0000; background: rgb(0 0 255); } red #fff";
    let mut css = file_editor(Mode::Normal, text, "/w/a.css");
    assert_eq!(
        swatches(&mut css),
        [(11, RED), (32, BLUE), (48, RED), (52, [0xff; 4])]
    );
    let mut rust = file_editor(Mode::Normal, text, "/w/a.rs");
    assert_eq!(swatches(&mut rust), [(11, RED), (32, BLUE)]);
    let mut plain = file_editor(Mode::Normal, text, "/w/notes");
    assert_eq!(swatches(&mut plain), [(11, RED), (32, BLUE)]);
}

#[test]
fn colors_after_wide_chars_land_on_their_chars() {
    let mut editor = file_editor(Mode::Normal, "#[🎨|]# é #00ff00\n#ff0000", "/w/a.rs");
    assert_eq!(swatches(&mut editor), [(4, [0, 0xff, 0, 0xff]), (12, RED)]);
}

#[test]
fn lines_over_the_limit_get_no_swatches() {
    let long = format!(
        "#[#|]#ff0000 {}\n#0000ff",
        "x".repeat(querion_editor::HIGHLIGHT_LINE_LIMIT)
    );
    let mut editor = file_editor(Mode::Normal, &long, "/w/a.rs");
    let pos = long.chars().count() - "#[|]#".len() - 7;
    assert_eq!(swatches(&mut editor), [(pos, BLUE)]);
}

#[test]
fn the_toggle_and_the_setting_hide_every_swatch() {
    let mut editor = file_editor(Mode::Normal, "#[a|]# #ff0000", "/w/a.rs");
    assert_eq!(swatches(&mut editor), [(2, RED)]);
    run(&mut editor, "toggle_color_preview");
    assert_eq!(editor.message(), Some("color preview hidden"));
    assert_eq!(swatches(&mut editor), []);
    run(&mut editor, "toggle_color_preview");
    assert_eq!(editor.message(), Some("color preview shown"));
    assert_eq!(swatches(&mut editor), [(2, RED)]);
    editor.set_color_preview(false);
    assert_eq!(swatches(&mut editor), []);
    editor.set_color_preview(true);
    assert_eq!(swatches(&mut editor), [(2, RED)]);
}

#[test]
fn typing_a_color_shows_its_swatch_only_after_insert_mode() {
    let mut editor = file_editor(Mode::Normal, "#[x|]#", "/w/a.rs");
    keys(&mut editor, "i end space");
    for key in ["#", "1", "e", "6", "6", "f", "5"] {
        keys(&mut editor, key);
        assert_eq!(swatches(&mut editor), [], "{key}");
    }
    assert_eq!(editor.focused_document().text().to_string(), "x #1e66f5");
    editor.close_popups();
    keys(&mut editor, "esc");
    assert_eq!(swatches(&mut editor), [(2, [0x1e, 0x66, 0xf5, 0xff])]);
}

#[test]
fn the_edited_line_keeps_its_swatches_until_the_cursor_leaves_it() {
    let mut editor = file_editor(Mode::Normal, "#[x|]# #ff0000\ny", "/w/a.rs");
    assert_eq!(swatches(&mut editor), [(2, RED)]);
    keys(&mut editor, "i a b");
    assert_eq!(swatches(&mut editor), [(4, RED)], "moved with its text");
    keys(
        &mut editor,
        "end backspace backspace backspace backspace backspace backspace 0 0 0 0 f f space # 0 0 0 0 f f",
    );
    assert_eq!(swatches(&mut editor), [(4, RED)], "the old color stays");
    keys(&mut editor, "down");
    assert_eq!(
        swatches(&mut editor),
        [(4, BLUE), (12, BLUE)],
        "leaving the line rescans it"
    );
}

fn served(text: &str, colors: bool) -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    editor.set_keymap(keymap);
    let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/w/a.rs")));
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_server_features(
            doc,
            ServerFeatures {
                document_colors: colors,
                ..ServerFeatures::default()
            },
        )
        .unwrap_or_else(|err| panic!("{err}"));
    (editor, doc)
}

/// The sequence numbers of the color requests taken now.
fn asked(editor: &mut Editor) -> Vec<u64> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::DocumentColors { seq, .. } => Some(seq),
            _ => None,
        })
        .collect()
}

#[test]
fn the_server_is_asked_at_once_then_after_edits_settle() {
    let (mut editor, _) = served("a", true);
    let first = asked(&mut editor);
    assert_eq!(first.len(), 1);
    assert_eq!(asked(&mut editor), Vec::<u64>::new());
    editor.set_mode(Mode::Insert);
    keys(&mut editor, "x");
    assert_eq!(asked(&mut editor), Vec::<u64>::new());
    keys(&mut editor, "y");
    assert_eq!(asked(&mut editor), Vec::<u64>::new());
    editor.tick(Instant::now() + Duration::from_millis(100));
    assert_eq!(
        asked(&mut editor),
        Vec::<u64>::new(),
        "too soon after the last edit"
    );
    editor.tick(Instant::now() + Duration::from_millis(400));
    let after = asked(&mut editor);
    assert_eq!(after.len(), 1, "one request for both edits");
    assert!(after[0] > first[0]);
}

#[test]
fn a_server_without_colors_is_not_asked() {
    let (mut editor, _) = served("a", false);
    assert_eq!(asked(&mut editor), Vec::<u64>::new());
    let (mut editor, _) = served("a", true);
    editor.set_color_preview(false);
    assert_eq!(asked(&mut editor), Vec::<u64>::new());
}

#[test]
fn server_colors_win_at_the_same_start_and_add_their_own() {
    let (mut editor, doc) = served("a #ff0000 bg-blue-500", true);
    let seq = asked(&mut editor)[0];
    editor.document_colors_result(
        doc,
        seq,
        vec![(2, Color::rgb(0, 0, 0xfe)), (10, Color::rgb(0, 0, 0xff))],
    );
    assert_eq!(swatches(&mut editor), [(2, [0, 0, 0xfe, 0xff]), (10, BLUE)]);
    editor.set_color_preview(false);
    assert_eq!(swatches(&mut editor), []);
}

#[test]
fn an_answer_for_an_older_text_is_moved_through_the_edits() {
    let (mut editor, doc) = served("a bg-blue-500", true);
    let seq = asked(&mut editor)[0];
    assert_eq!(
        editor.set_selection(editor.focused(), Selection::point(0)),
        Ok(())
    );
    keys(&mut editor, "i x y esc");
    editor.document_colors_result(doc, seq, vec![(2, Color::rgb(0, 0, 0xff))]);
    assert_eq!(swatches(&mut editor), [(4, BLUE)]);
    editor.document_colors_result(doc, seq, vec![(0, Color::rgb(0xff, 0, 0))]);
    assert_eq!(swatches(&mut editor), [(4, BLUE)], "answered once");
}

#[test]
fn edits_rescan_the_lines_they_touch_and_move_the_others() {
    let mut editor = file_editor(
        Mode::Normal,
        "#[a|]#\n#ff0000\nb #00ff00\n#0000ff",
        "/w/a.rs",
    );
    assert_eq!(
        swatches(&mut editor),
        [(2, RED), (12, [0, 0xff, 0, 0xff]), (20, BLUE)]
    );
    let changes = querion_core::ChangeSet::from_edits(
        27,
        [
            querion_core::Edit::insert(0, "x\n"),
            querion_core::Edit::replace(13, 19, "ffffff"),
        ],
    )
    .unwrap_or_else(|err| panic!("{err}"));
    let view = editor.focused();
    assert_eq!(
        editor.apply(
            view,
            &querion_core::Transaction::new(changes),
            Instant::now()
        ),
        Ok(())
    );
    assert_eq!(
        swatches(&mut editor),
        [(4, RED), (14, [0xff; 4]), (22, BLUE)]
    );
    keys(&mut editor, "u");
    assert_eq!(
        swatches(&mut editor),
        [(2, RED), (12, [0, 0xff, 0, 0xff]), (20, BLUE)]
    );
}

#[test]
fn the_setting_reads_back() {
    let mut editor = file_editor(Mode::Normal, "#[a|]#", "/w/a.rs");
    assert!(editor.color_preview());
    editor.set_color_preview(false);
    assert!(!editor.color_preview());
}

#[test]
fn a_new_language_rescans_by_its_formats() {
    let mut editor = file_editor(Mode::Normal, "#[a|]# red", "/w/a.css");
    assert_eq!(swatches(&mut editor), [(2, RED)]);
    let user = querion_config::Languages::parse(
        "[[language]]\nname = \"css\"\ngrammar = \"css\"\nfile-types = [\"css\"]\ncolor-formats = [\"hex\"]\n",
        std::path::Path::new("languages.toml"),
        &["css"],
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_languages(querion_config::Languages::builtin().merged(&user));
    assert_eq!(swatches(&mut editor), []);
}

#[test]
fn an_empty_last_line_shows_the_swatch_at_its_start_and_keeps_it_while_typed_on() {
    let (mut editor, doc) = served("a #ff0000\n", true);
    let seq = asked(&mut editor)[0];
    editor.document_colors_result(doc, seq, vec![(10, Color::rgb(0, 0, 0xff))]);
    assert_eq!(swatches(&mut editor), [(2, RED), (10, BLUE)]);
    assert_eq!(
        editor.set_selection(editor.focused(), Selection::point(10)),
        Ok(())
    );
    editor.set_mode(Mode::Insert);
    assert_eq!(swatches(&mut editor), [(2, RED), (10, BLUE)]);
}

/// A second view of the focused document, both `rows` high, the second
/// scrolled to `top`.
fn two_views(editor: &mut Editor, rows: usize, top: usize) {
    let first = editor.focused();
    let second = editor
        .split_view(querion_editor::Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    for view in [first, second] {
        editor
            .set_view_size(view, rows, 80)
            .unwrap_or_else(|err| panic!("{err}"));
    }
    editor
        .scroll_view_to(second, top)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.focus(first).unwrap_or_else(|err| panic!("{err}"));
}

#[test]
fn views_far_apart_scan_only_their_own_lines_and_close_ones_once() {
    let mut text = "#[#ff0000|]#\n".to_owned();
    for line in 1..400 {
        text.push_str(if line == 150 || line == 300 {
            "#0000ff\n"
        } else {
            "x\n"
        });
    }
    let mut editor = file_editor(Mode::Normal, &text, "/w/a.rs");
    two_views(&mut editor, 10, 300);
    let far = editor.focused_document().text().line_to_char(300);
    assert_eq!(swatches(&mut editor), [(0, RED), (far, BLUE)]);
    let mut editor = file_editor(Mode::Normal, &text, "/w/a.rs");
    two_views(&mut editor, 10, 0);
    assert_eq!(swatches(&mut editor), [(0, RED)]);
}

#[test]
fn every_edit_restarts_the_wait_for_the_server() {
    let (mut editor, _) = served("a", true);
    assert_eq!(asked(&mut editor).len(), 1);
    editor.set_mode(Mode::Insert);
    let before = Instant::now();
    keys(&mut editor, "x");
    asked(&mut editor);
    let first = editor.deadline().unwrap_or_else(|| panic!("no deadline"));
    assert!(first >= before + Duration::from_millis(300));
    std::thread::sleep(Duration::from_millis(1));
    keys(&mut editor, "y");
    asked(&mut editor);
    assert!(editor.deadline().is_some_and(|due| due > first));
}

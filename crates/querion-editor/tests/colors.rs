use std::time::Instant;

use querion_editor::{Editor, InlayContent, Invocation, Mode};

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

/// The built-in languages and `styles` files with the color `formats`.
fn styles(formats: &str) -> querion_config::Languages {
    let user = querion_config::Languages::parse(
        &format!(
            "[[language]]\nname = \"styles\"\ngrammar = \"toml\"\nfile-types = [\"styles\"]\ncolor-formats = [{formats}]\n"
        ),
        std::path::Path::new("languages.toml"),
        &["toml"],
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    querion_config::Languages::builtin().merged(&user)
}

const EVERY_FORMAT: &str = "\"hex\", \"hex-short\", \"functions\", \"names\"";

#[test]
fn colors_in_a_file_get_swatches_by_the_language_formats() {
    let text = "#[a|]# { color: #ff0000; background: rgb(0 0 255); } red #fff";
    let mut styled = file_editor(Mode::Normal, text, "/w/a.styles");
    styled.set_languages(styles(EVERY_FORMAT));
    assert_eq!(
        swatches(&mut styled),
        [(11, RED), (32, BLUE), (48, RED), (52, [0xff; 4])]
    );
    let mut sql = file_editor(Mode::Normal, text, "/w/a.sql");
    assert_eq!(swatches(&mut sql), [(11, RED), (32, BLUE)]);
    let mut plain = file_editor(Mode::Normal, text, "/w/notes");
    assert_eq!(swatches(&mut plain), [(11, RED), (32, BLUE)]);
}

#[test]
fn colors_after_wide_chars_land_on_their_chars() {
    let mut editor = file_editor(Mode::Normal, "#[🎨|]# é #00ff00\n#ff0000", "/w/a.sql");
    assert_eq!(swatches(&mut editor), [(4, [0, 0xff, 0, 0xff]), (12, RED)]);
}

#[test]
fn lines_over_the_limit_get_no_swatches() {
    let long = format!(
        "#[#|]#ff0000 {}\n#0000ff",
        "x".repeat(querion_editor::HIGHLIGHT_LINE_LIMIT)
    );
    let mut editor = file_editor(Mode::Normal, &long, "/w/a.sql");
    let pos = long.chars().count() - "#[|]#".len() - 7;
    assert_eq!(swatches(&mut editor), [(pos, BLUE)]);
}

#[test]
fn the_toggle_and_the_setting_hide_every_swatch() {
    let mut editor = file_editor(Mode::Normal, "#[a|]# #ff0000", "/w/a.sql");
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
    let mut editor = file_editor(Mode::Normal, "#[x|]#", "/w/a.sql");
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
    let mut editor = file_editor(Mode::Normal, "#[x|]# #ff0000\ny", "/w/a.sql");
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

#[test]
fn edits_rescan_the_lines_they_touch_and_move_the_others() {
    let mut editor = file_editor(
        Mode::Normal,
        "#[a|]#\n#ff0000\nb #00ff00\n#0000ff",
        "/w/a.sql",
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
    let mut editor = file_editor(Mode::Normal, "#[a|]#", "/w/a.sql");
    assert!(editor.color_preview());
    editor.set_color_preview(false);
    assert!(!editor.color_preview());
}

#[test]
fn a_new_language_rescans_by_its_formats() {
    let mut editor = file_editor(Mode::Normal, "#[a|]# red", "/w/a.styles");
    editor.set_languages(styles(EVERY_FORMAT));
    assert_eq!(swatches(&mut editor), [(2, RED)]);
    editor.set_languages(styles("\"hex\""));
    assert_eq!(swatches(&mut editor), []);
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
    let mut editor = file_editor(Mode::Normal, &text, "/w/a.sql");
    two_views(&mut editor, 10, 300);
    let far = editor.focused_document().text().line_to_char(300);
    assert_eq!(swatches(&mut editor), [(0, RED), (far, BLUE)]);
    let mut editor = file_editor(Mode::Normal, &text, "/w/a.sql");
    two_views(&mut editor, 10, 0);
    assert_eq!(swatches(&mut editor), [(0, RED)]);
}

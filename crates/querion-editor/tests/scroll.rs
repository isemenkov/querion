use std::time::Instant;

use proptest::prelude::*;
use querion_core::{Rope, Selection};
use querion_editor::{Editor, Invocation, Mode, cursor_position};

const PIECES: [&str; 6] = ["a", " ", "\n", "\r\n", "é", "👩\u{200d}💻"];

fn editor_with(text: &str) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(Rope::from_str(text), None);
    editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor
}

fn cursor_line(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    let pos = cursor_position(text, editor.focused_view().selection().primary());
    text.char_to_line(pos)
}

fn run(editor: &mut Editor, name: &str, times: usize) {
    for _ in 0..times {
        let result = editor.run(name, Invocation::new(Instant::now()));
        assert_eq!(result, Ok(()), "{name}");
    }
}

#[test]
fn commands_scroll_the_focused_view() {
    let mut editor = editor_with(&"line\n".repeat(60));
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 10, 0), Ok(()));
    run(&mut editor, "move_line_down", 6);
    assert_eq!(editor.focused_view().top(), 0);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(editor.focused_view().top(), 1);
    run(&mut editor, "move_line_down", 40);
    assert_eq!(cursor_line(&editor), 47);
    assert_eq!(editor.focused_view().top(), 41);
    run(&mut editor, "move_line_up", 3);
    assert_eq!(editor.focused_view().top(), 41);
    run(&mut editor, "move_line_up", 1);
    assert_eq!(editor.focused_view().top(), 40);
}

#[test]
fn typing_scrolls_the_focused_view() {
    let mut editor = editor_with("");
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 5, 0), Ok(()));
    editor.set_mode(Mode::Insert);
    let now = Instant::now();
    for _ in 0..8 {
        assert_eq!(editor.insert_text("x\n", now), Ok(true));
    }
    assert_eq!(cursor_line(&editor), 8);
    assert_eq!(editor.focused_view().top(), 4);
}

proptest! {
    #[test]
    fn primary_cursor_stays_visible(
        pieces in prop::collection::vec(prop::sample::select(PIECES.to_vec()), 0..80),
        anchor in any::<usize>(),
        head in any::<usize>(),
        height in 1..30_usize,
        start in any::<usize>(),
    ) {
        let text: String = pieces.concat();
        let mut editor = editor_with(&text);
        let view = editor.focused();
        let len = editor.focused_document().text().len_chars();
        let lines = editor.focused_document().text().len_lines();
        let at = start % (len + 1);
        prop_assert_eq!(editor.set_selection(view, Selection::point(at)), Ok(()));
        prop_assert_eq!(editor.set_view_size(view, height, 0), Ok(()));
        let selection = Selection::single(anchor % (len + 1), head % (len + 1));
        prop_assert_eq!(editor.set_selection(view, selection), Ok(()));
        let top = editor.focused_view().top();
        let line = cursor_line(&editor);
        prop_assert!(top <= line && line < top + height, "line {line}, top {top}");
        prop_assert!(top < lines);
    }
}

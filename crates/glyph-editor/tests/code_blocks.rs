use std::sync::Arc;
use std::time::Instant;

use glyph_core::Selection;
use glyph_editor::{CodeBlock, CodeBlocks, Editor, Mode};

use crate::common::{file_editor, parse_trees, run, setup};

const RUST: &str = "fn f(x: u8) {\n    if x > 1 {\n        g(|y| {\n            y\n        });\n    } else {\n        h();\n    }\n}\n";

fn blocks(editor: &Editor, lines: std::ops::Range<usize>) -> CodeBlocks {
    editor.code_blocks(editor.focused(), lines)
}

fn shown(found: &CodeBlocks) -> Vec<(usize, usize, usize, usize)> {
    found
        .blocks
        .iter()
        .map(|block| {
            (
                *block.lines.start(),
                *block.lines.end(),
                block.depth,
                block.indent,
            )
        })
        .collect()
}

fn cursor_at(editor: &mut Editor, line: usize) -> Option<(usize, usize)> {
    let view = editor.focused();
    let text = editor.focused_document().text();
    let pos = text.line_to_char(line);
    assert_eq!(editor.set_selection(view, Selection::point(pos)), Ok(()));
    blocks(editor, 0..9)
        .cursor
        .map(|block: CodeBlock| (*block.lines.start(), *block.lines.end()))
}

#[test]
fn rust_blocks_nest_by_distinct_line_ranges() {
    let editor = file_editor(Mode::Normal, "#[|f]#n f() { g(1); }\n", "/p/a.rs");
    assert!(blocks(&editor, 0..2).blocks.is_empty());
    let editor = rust_editor();
    assert_eq!(
        shown(&blocks(&editor, 0..10)),
        [(0, 8, 1, 0), (1, 5, 2, 4), (2, 4, 3, 8), (5, 7, 2, 4)]
    );
}

#[test]
fn the_cursor_block_is_the_one_a_header_opens_and_its_closer_closes() {
    let mut editor = rust_editor();
    assert_eq!(cursor_at(&mut editor, 0), Some((0, 8)));
    assert_eq!(cursor_at(&mut editor, 1), Some((1, 5)));
    assert_eq!(cursor_at(&mut editor, 3), Some((2, 4)));
    assert_eq!(cursor_at(&mut editor, 4), Some((2, 4)));
    assert_eq!(cursor_at(&mut editor, 5), Some((5, 7)));
    assert_eq!(cursor_at(&mut editor, 8), Some((0, 8)));
    assert_eq!(cursor_at(&mut editor, 9), None);
}

#[test]
fn a_cursor_off_the_lines_finds_its_block_on_its_own_line() {
    let mut editor = rust_editor();
    let view = editor.focused();
    let pos = editor.focused_document().text().line_to_char(3);
    assert_eq!(
        editor.set_selection(view, Selection::single(pos, pos + 1)),
        Ok(())
    );
    let found = editor.code_blocks(view, 6..8);
    assert_eq!(
        shown(&found),
        [(0, 8, 1, 0), (5, 7, 2, 4)],
        "only the blocks over the lines"
    );
    let cursor = found
        .cursor
        .map(|block| (*block.lines.start(), block.depth));
    assert_eq!(cursor, Some((2, 3)));
}

#[test]
fn blocks_are_kept_until_the_text_or_lines_change() {
    let mut editor = rust_editor();
    let first = blocks(&editor, 0..9);
    assert!(Arc::ptr_eq(&first.blocks, &blocks(&editor, 0..9).blocks));
    let _ = cursor_at(&mut editor, 6);
    let moved = blocks(&editor, 0..9);
    assert!(Arc::ptr_eq(&first.blocks, &moved.blocks), "cursor moved");
    let scrolled = blocks(&editor, 1..9);
    assert!(!Arc::ptr_eq(&first.blocks, &scrolled.blocks));
    let again = blocks(&editor, 1..9);
    assert!(Arc::ptr_eq(&scrolled.blocks, &again.blocks));
    editor.set_mode(Mode::Insert);
    editor
        .insert_text("x", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let edited = blocks(&editor, 1..9);
    assert!(!Arc::ptr_eq(&again.blocks, &edited.blocks), "edited");
    parse_trees(&mut editor);
    let parsed = blocks(&editor, 1..9);
    assert!(!Arc::ptr_eq(&edited.blocks, &parsed.blocks), "parsed");
}

#[test]
fn text_without_a_grammar_gets_blocks_by_indentation() {
    let editor = setup(
        Mode::Normal,
        "#[|f]#unction f()\n  if a then\n\tb()\n  end\nend\n",
    );
    let found = blocks(&editor, 0..6);
    assert_eq!(shown(&found), [(0, 4, 1, 0), (1, 3, 2, 2)]);
    assert_eq!(found.cursor.map(|block| *block.lines.start()), Some(0));
}

#[test]
fn a_grammar_shows_no_blocks_until_its_first_tree() {
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(
        glyph_core::Rope::from_str(RUST),
        Some(std::path::PathBuf::from("/p/a.rs")),
    );
    editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert!(blocks(&editor, 0..9).blocks.is_empty());
    parse_trees(&mut editor);
    assert_eq!(blocks(&editor, 0..9).blocks.len(), 4);
}

#[test]
fn tabs_count_at_the_tab_width() {
    let mut editor = setup(Mode::Normal, "#[|a]#\n\tb\n\t\tc\n\td\n");
    assert_eq!(shown(&blocks(&editor, 0..5)), [(0, 3, 1, 0), (1, 2, 2, 4)]);
    editor.set_tab_width(8);
    assert_eq!(shown(&blocks(&editor, 0..5)), [(0, 3, 1, 0), (1, 2, 2, 8)]);
}

#[test]
fn toggling_turns_every_views_blocks_off_and_on() {
    let mut editor = rust_editor();
    assert!(editor.code_blocks_on());
    run(&mut editor, "toggle_code_blocks", 1, Instant::now());
    assert!(!editor.code_blocks_on());
    assert_eq!(editor.message(), Some("code blocks off"));
    assert_eq!(blocks(&editor, 0..9), CodeBlocks::default());
    run(&mut editor, "toggle_code_blocks", 1, Instant::now());
    assert_eq!(editor.message(), Some("code blocks on"));
    assert_eq!(blocks(&editor, 0..9).blocks.len(), 4);
}

fn rust_editor() -> Editor {
    let marked = format!("#[|{}]#{}", &RUST[..1], &RUST[1..]);
    file_editor(Mode::Normal, &marked, "/p/a.rs")
}

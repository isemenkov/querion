use std::time::Instant;

use glyph_editor::{
    Block, BlockSource, Diagnostic, Editor, EndOfLine, InlineDiagnostics, Mode, Severity,
    VirtualRow,
};

use crate::common::{file_editor, keys, run, taken};

fn item(start: usize, severity: Severity, message: &str) -> Diagnostic {
    Diagnostic {
        start,
        end: start + 1,
        severity,
        message: message.to_owned(),
        source: None,
        code: None,
        docs: None,
        server: 0,
    }
}

/// `marked` in an 80 columns wide view with `items`.
fn shown(marked: &str, items: Vec<Diagnostic>) -> Editor {
    let mut editor = file_editor(Mode::Normal, marked, "/t/a.txt");
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 20, 80), Ok(()));
    set(&mut editor, items);
    editor
}

fn set(editor: &mut Editor, items: Vec<Diagnostic>) {
    let doc = editor.focused_view().document();
    assert_eq!(editor.set_diagnostics(doc, items), Ok(()));
}

fn blocks(editor: &Editor) -> Vec<(usize, Vec<String>)> {
    blocks_of(editor, editor.focused())
}

fn blocks_of(editor: &Editor, view: glyph_editor::ViewId) -> Vec<(usize, Vec<String>)> {
    editor
        .blocks(view)
        .unwrap_or_else(|err| panic!("{err}"))
        .iter()
        .map(|block| {
            (
                block.line,
                block.rows.iter().map(|row| row.text.clone()).collect(),
            )
        })
        .collect()
}

fn texts(rows: &[&str]) -> Vec<String> {
    rows.iter().map(|row| (*row).to_owned()).collect()
}

fn end_of_line(editor: &Editor) -> Vec<EndOfLine<'_>> {
    editor
        .end_of_line_diagnostics(editor.focused(), 0..usize::MAX)
        .unwrap_or_else(|err| panic!("{err}"))
}

const TEXT: &str = "#[l|]#et a = b;\nlet c = d;\nlet e = f;";

#[test]
fn the_cursor_line_shows_rows_under_it() {
    let editor = shown(TEXT, vec![item(4, Severity::Error, "unused")]);
    assert_eq!(blocks(&editor), [(1, texts(&["    └─ unused"]))]);
}

#[test]
fn the_last_line_shows_its_rows_after_the_text() {
    let mut editor = shown(TEXT, vec![item(26, Severity::Warning, "last")]);
    assert_eq!(blocks(&editor), []);
    keys(&mut editor, "G");
    taken(&mut editor);
    assert_eq!(blocks(&editor), [(3, texts(&["    └─ last"]))]);
}

#[test]
fn thresholds_filter_each_placement() {
    let items = vec![
        item(0, Severity::Hint, "hint"),
        item(4, Severity::Warning, "warn"),
        item(15, Severity::Error, "other"),
    ];
    let mut editor = shown(TEXT, items);
    assert_eq!(blocks(&editor), [(1, texts(&["    └─ warn"]))]);
    editor.set_inline_diagnostics(InlineDiagnostics {
        cursor_line: Some(Severity::Hint),
        other_lines: Some(Severity::Error),
        end_of_line: None,
    });
    assert_eq!(
        blocks(&editor),
        [
            (1, texts(&["│   └─ warn", "└─ hint"])),
            (2, texts(&["    └─ other"])),
        ]
    );
    editor.set_inline_diagnostics(InlineDiagnostics {
        cursor_line: None,
        other_lines: None,
        end_of_line: None,
    });
    assert_eq!(blocks(&editor), []);
}

#[test]
fn rows_follow_the_cursor_line() {
    let items = vec![
        item(4, Severity::Error, "first"),
        item(15, Severity::Error, "second"),
    ];
    let mut editor = shown(TEXT, items);
    assert_eq!(blocks(&editor), [(1, texts(&["    └─ first"]))]);
    keys(&mut editor, "j");
    taken(&mut editor);
    assert_eq!(blocks(&editor), [(2, texts(&["    └─ second"]))]);
    keys(&mut editor, "j");
    taken(&mut editor);
    assert_eq!(blocks(&editor), []);
}

#[test]
fn other_lines_give_every_line_rows() {
    let items = vec![
        item(4, Severity::Error, "first"),
        item(15, Severity::Error, "second"),
    ];
    let mut editor = shown(TEXT, items);
    editor.set_inline_diagnostics(InlineDiagnostics {
        other_lines: Some(Severity::Error),
        ..InlineDiagnostics::default()
    });
    assert_eq!(
        blocks(&editor),
        [
            (1, texts(&["    └─ first"])),
            (2, texts(&["    └─ second"]))
        ]
    );
}

#[test]
fn rows_sit_above_a_git_diff_block_on_the_same_line() {
    let mut editor = shown(TEXT, vec![item(4, Severity::Error, "bad")]);
    let view = editor.focused();
    let old = Block {
        line: 1,
        rows: vec![VirtualRow {
            text: "old".to_owned(),
            ..VirtualRow::default()
        }],
    };
    assert_eq!(
        editor.set_blocks(view, BlockSource::GitDiff, vec![old]),
        Ok(())
    );
    assert_eq!(blocks(&editor), [(1, texts(&["    └─ bad", "old"]))]);
}

#[test]
fn each_view_has_rows_of_its_own_cursor() {
    let items = vec![
        item(4, Severity::Error, "first"),
        item(15, Severity::Error, "second"),
    ];
    let mut editor = shown(TEXT, items);
    let first = editor.focused();
    run(&mut editor, "vsplit", 1, Instant::now());
    let second = editor.focused();
    assert_ne!(first, second);
    assert_eq!(editor.set_view_size(second, 20, 80), Ok(()));
    keys(&mut editor, "j");
    taken(&mut editor);
    assert_eq!(blocks_of(&editor, first), [(1, texts(&["    └─ first"]))]);
    assert_eq!(blocks_of(&editor, second), [(2, texts(&["    └─ second"]))]);
}

#[test]
fn the_toggle_hides_and_shows_both_placements() {
    let items = vec![
        item(4, Severity::Error, "first"),
        item(15, Severity::Error, "second"),
    ];
    let mut editor = shown(TEXT, items);
    assert_eq!(end_of_line(&editor).len(), 1);
    keys(&mut editor, "space t d");
    assert_eq!(editor.message(), Some("inline diagnostics hidden"));
    assert_eq!(blocks(&editor), []);
    assert_eq!(end_of_line(&editor), []);
    keys(&mut editor, "space t d");
    assert_eq!(editor.message(), Some("inline diagnostics shown"));
    assert_eq!(blocks(&editor), [(1, texts(&["    └─ first"]))]);
    editor.set_inline_diagnostics(InlineDiagnostics::default());
    assert!(editor.inline_diagnostics_shown());
}

#[test]
fn insert_mode_freezes_the_rows_until_it_ends() {
    let mut editor = shown(TEXT, vec![item(4, Severity::Error, "old")]);
    keys(&mut editor, "i");
    taken(&mut editor);
    assert_eq!(editor.mode(), Mode::Insert);
    set(&mut editor, vec![item(4, Severity::Error, "new")]);
    keys(&mut editor, "x");
    taken(&mut editor);
    assert_eq!(blocks(&editor), [(1, texts(&["    └─ old"]))]);
    keys(&mut editor, "esc");
    taken(&mut editor);
    assert_eq!(blocks(&editor), [(1, texts(&["     └─ new"]))]);
}

#[test]
fn a_frozen_view_keeps_its_top_row() {
    let text = (0..60).fold(String::new(), |text, n| text + &format!("line {n}\n"));
    let mut editor = shown(&format!("#[l|]#{}", &text[1..]), Vec::new());
    editor.set_inline_diagnostics(InlineDiagnostics {
        other_lines: Some(Severity::Error),
        ..InlineDiagnostics::default()
    });
    keys(&mut editor, "4 0 j");
    taken(&mut editor);
    let top = editor.focused_view().top();
    assert!(top > 3);
    keys(&mut editor, "i");
    taken(&mut editor);
    set(&mut editor, vec![item(7 * 3, Severity::Error, "above")]);
    taken(&mut editor);
    assert_eq!(blocks(&editor), []);
    assert_eq!(editor.focused_view().top(), top);
    keys(&mut editor, "esc");
    taken(&mut editor);
    assert_eq!(blocks(&editor), [(4, texts(&["└─ above"]))]);
    assert_eq!(editor.focused_view().top(), top);
}

#[test]
fn end_of_line_text_shows_the_most_severe_and_counts_the_rest() {
    let items = vec![
        item(4, Severity::Error, "first"),
        item(11, Severity::Warning, "warn\nmore"),
        item(13, Severity::Error, "worse"),
        item(15, Severity::Hint, "hint"),
        item(22, Severity::Info, "info"),
    ];
    let editor = shown(TEXT, items);
    assert_eq!(
        end_of_line(&editor),
        [EndOfLine {
            line: 1,
            severity: Severity::Error,
            message: "worse",
            more: 1,
        }]
    );
}

#[test]
fn end_of_line_text_skips_the_cursor_line_while_typing() {
    let items = vec![item(4, Severity::Error, "first")];
    let mut editor = shown(TEXT, items);
    editor.set_inline_diagnostics(InlineDiagnostics {
        cursor_line: None,
        ..InlineDiagnostics::default()
    });
    assert_eq!(end_of_line(&editor).len(), 1);
    keys(&mut editor, "i");
    taken(&mut editor);
    assert_eq!(end_of_line(&editor), []);
    keys(&mut editor, "esc");
    taken(&mut editor);
    assert_eq!(end_of_line(&editor).len(), 1);
}

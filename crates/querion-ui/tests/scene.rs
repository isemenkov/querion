mod common;

use std::collections::BTreeMap;
use std::fmt::Write;

use common::{Case, TEXT_MARKS};
use std::time::{Duration, Instant};

use insta::assert_snapshot;
use querion_core::{Range, Rope, Selection};
use querion_editor::{
    ActivityId, Block, Diagnostic, Encoding, FileText, Mode, RANK_CAP, ReadOnly, Request, Role,
    RoleSpan, Severity, VirtualRow,
};
use querion_render::Rgba;
use querion_render::convert;
use querion_ui::{LineNumbers, Minibuffer, Options, StatusBar, SyntaxStyle, TabBarMode, Theme};

const CODE: &str = "fn main() {\n    body();\n}\n";
/// A statement with a keyword, a function, brackets, a table name and
/// a delimiter for the scenes of syntax colors.
const QUERY: &str = "select max(id)\n  from body;\n";

#[test]
fn empty_scratch() {
    assert_snapshot!(Case::new("", None).snapshot(true));
}

#[test]
fn highlighted_sql_under_a_selection() {
    let theme = Theme {
        syntax: BTreeMap::from([
            (
                "keyword".to_owned(),
                SyntaxStyle::from(Rgba::rgb(0xcb, 0xa6, 0xf7)),
            ),
            (
                "function".to_owned(),
                SyntaxStyle::from(Rgba::rgb(0x89, 0xb4, 0xfa)),
            ),
            (
                "punctuation".to_owned(),
                SyntaxStyle::from(Rgba::rgb(0x93, 0x99, 0xb2)),
            ),
        ]),
        ..Theme::default()
    };
    let mut case = Case::themed(QUERY, Some("q.sql"), common::SIZE, theme)
        .parsed()
        .select(Selection::single(3, 17));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn styled_highlights_draw_in_their_faces() {
    let theme = Theme {
        syntax: BTreeMap::from([
            (
                "keyword".to_owned(),
                SyntaxStyle {
                    color: Some(Rgba::rgb(0xcf, 0x8e, 0x6d)),
                    bold: true,
                    italic: false,
                },
            ),
            (
                "function".to_owned(),
                SyntaxStyle {
                    color: None,
                    bold: false,
                    italic: true,
                },
            ),
            (
                "punctuation".to_owned(),
                SyntaxStyle {
                    color: Some(Rgba::rgb(0x93, 0x99, 0xb2)),
                    bold: true,
                    italic: true,
                },
            ),
            (
                "punctuation.delimiter".to_owned(),
                SyntaxStyle::from(Rgba::rgb(0xbc, 0xbe, 0xc4)),
            ),
        ]),
        ..Theme::default()
    };
    let mut case = Case::themed(QUERY, Some("q.sql"), common::SIZE, theme).parsed();
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn normal_block_at_line_start() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::single(0, 1));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn normal_block_mid_line() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::single(16, 17));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn insert_bar_at_line_end() {
    let mut case = Case::new(CODE, Some("main.rs"))
        .mode(Mode::Insert)
        .select(Selection::point(11));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn end_cursor_on_the_empty_last_line() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::point(26));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn primary_and_other_cursor() {
    let ranges = vec![Range::new(0, 1), Range::new(16, 17)];
    let selection = Selection::new(ranges, 1).unwrap_or_else(|err| panic!("{err}"));
    let mut case = Case::new(CODE, Some("main.rs")).select(selection);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn selection_over_two_lines_with_its_break() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::single(3, 17));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn cursor_hidden_by_the_blink() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::single(16, 17));
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn view_scrolled_to_the_cursor() {
    let text = (0..40).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "line {n}");
        text
    });
    let case = Case::new(&text, None);
    let at = case.editor.focused_document().text().line_to_char(30);
    let mut case = case.select(Selection::single(at, at + 1));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn block_over_a_tab() {
    let mut case =
        Case::new("\tx \u{1f469}\u{200d}\u{1f4bb} y\n", None).select(Selection::single(0, 1));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn block_over_a_zwj_emoji() {
    let mut case =
        Case::new("\tx \u{1f469}\u{200d}\u{1f4bb} y\n", None).select(Selection::single(3, 6));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn line_wider_than_the_pane_is_clipped() {
    let mut case = Case::new(&"x".repeat(200), None).select(Selection::single(150, 151));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_wrapped_line_draws_on_rows_with_one_number() {
    let line = "abcdefghi ".repeat(9);
    let mut case = Case::new(&format!("{line}\nnext\n"), None)
        .wrapped()
        .select(Selection::single(35, 75));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_with_path_and_crlf() {
    let mut case =
        Case::new("ab\r\ncd\r\n", Some("/tmp/dir/notes.txt")).select(Selection::single(5, 6));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn tiny_window_shows_only_the_minibuffer() {
    let mut case = Case::sized(CODE, None, (400.0, 15.0));
    assert_eq!(case.editor.focused_view().height(), 0);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_the_pending_count() {
    let mut case = Case::new(CODE, Some("main.rs")).keys("2");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_the_pending_keys() {
    let mut case = Case::new(CODE, Some("main.rs")).keys("g");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_the_count_and_keys() {
    let mut case = Case::new(CODE, Some("main.rs")).keys("3 g");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_select_mode() {
    let mut case = Case::new(CODE, Some("main.rs")).keys("v l");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_the_primary_and_the_range_count() {
    let ranges = [0, 3, 12, 16, 24].map(|pos| Range::new(pos, pos + 1));
    let selection = Selection::new(ranges.to_vec(), 1).unwrap_or_else(|err| panic!("{err}"));
    let mut case = Case::new(CODE, Some("main.rs")).select(selection);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_the_count_before_the_range_count() {
    let mut case = Case::new(CODE, Some("main.rs")).keys("C 2");
    let (_, right) = StatusBar::texts(&case.editor, case.editor.focused(), false);
    assert_eq!(right, "2  2/2  2:1  rust  UTF-8  LF");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_a_prompts_register_prefix() {
    let case = Case::new(CODE, Some("main.rs")).keys(": C-r");
    let (_, right) = StatusBar::texts(&case.editor, case.editor.focused(), false);
    assert!(right.starts_with("C-r  "), "{right}");
}

#[test]
fn caret_is_the_block_in_normal_mode() {
    let mut case = Case::new(CODE, None).select(Selection::single(16, 17));
    assert_eq!(case.caret(), Some("92.00 24.00 8.40 20.00".to_owned()));
}

#[test]
fn caret_is_the_bar_in_insert_mode() {
    let mut case = Case::new(CODE, None)
        .mode(Mode::Insert)
        .select(Selection::point(11));
    assert_eq!(case.caret(), Some("150.80 4.00 2.00 20.00".to_owned()));
}

#[test]
fn caret_at_the_end_is_one_cell() {
    let mut case = Case::new(CODE, None).select(Selection::point(26));
    assert_eq!(case.caret(), Some("58.40 64.00 8.40 20.00".to_owned()));
}

#[test]
fn caret_past_the_right_edge_is_scrolled_into_the_pane() {
    let mut case = Case::new(&"x".repeat(200), None).select(Selection::single(150, 151));
    let caret = case.caret().unwrap_or_else(|| panic!("no caret"));
    let parts: Vec<f32> = caret
        .split(' ')
        .map(|part| part.parse().unwrap_or_else(|err| panic!("{err}")))
        .collect();
    assert!(
        parts[0] + parts[2] <= 400.0 - 3.0 * parts[2] + 0.01,
        "{caret}"
    );
    assert!(case.editor.focused_view().left() > 0.0);
}

#[test]
fn caret_outside_the_pane_is_none() {
    let mut tiny = Case::sized(CODE, None, (400.0, 15.0));
    assert_eq!(tiny.caret(), None);
}

#[test]
fn minibuffer_shows_the_message() {
    let mut case =
        Case::file(FileText::new(Rope::from_str(CODE)), "/src/main.rs").mode(Mode::Insert);
    let typed = case.editor.insert_text("x", Instant::now());
    assert_eq!(typed, Ok(true));
    case.editor
        .set_message("main.rs changed on disk; not saved");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_read_only_and_the_bom() {
    let file = FileText {
        text: Rope::from_str("a\0b\n"),
        encoding: Encoding::Utf8Bom,
        read_only: Some(ReadOnly::Binary),
    };
    let mut case = Case::file(file, "/data.bin");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_texts() {
    let case = Case::file(FileText::new(Rope::from_str("ab\r\n")), "/a.txt");
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false),
        ("NOR  a.txt".to_owned(), "1:1  UTF-8  CRLF".to_owned())
    );
    let mut case = case.mode(Mode::Insert);
    assert_eq!(case.editor.insert_text("x", Instant::now()), Ok(true));
    case.editor.set_message("saved");
    let file = FileText {
        read_only: Some(ReadOnly::InvalidUtf8),
        encoding: Encoding::Utf8Bom,
        ..FileText::new(Rope::from_str("a"))
    };
    let read_only = Case::file(file, "/b.txt");
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).0,
        "INS  a.txt [+]"
    );
    assert_eq!(
        StatusBar::texts(&read_only.editor, read_only.editor.focused(), false),
        (
            "NOR  b.txt [RO]".to_owned(),
            "1:1  UTF-8 BOM  LF".to_owned()
        )
    );
}

#[test]
fn status_bar_names_the_file_after_the_mode_from_any_directory() {
    let mut case = Case::new(CODE, Some("main.rs"));
    for dir in ["/p/querion", "/home/u", "/"] {
        case.editor.set_working_dir(dir.into());
        assert_eq!(
            StatusBar::texts(&case.editor, case.editor.focused(), false).0,
            "NOR  main.rs",
            "{dir}"
        );
    }
}

#[test]
fn command_prompt_with_the_caret_mid_input() {
    let mut case = Case::new(CODE, Some("main.rs")).keys(":");
    assert_eq!(
        case.editor.insert_text("w new.txt", Instant::now()),
        Ok(true)
    );
    let mut case = case.keys("left left left left");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn quit_question() {
    let mut case =
        Case::file(FileText::new(Rope::from_str(CODE)), "/src/main.rs").mode(Mode::Insert);
    assert_eq!(case.editor.insert_text("x", Instant::now()), Ok(true));
    case.editor.set_mode(Mode::Normal);
    assert_eq!(case.editor.run_typed("q", Instant::now()), Ok(()));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_long_prompt_scrolls_to_the_caret() {
    let mut case = Case::new(CODE, None).keys(":");
    let long = format!("o {}", "d/".repeat(40));
    assert_eq!(case.editor.insert_text(&long, Instant::now()), Ok(true));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn caret_follows_the_prompt() {
    let mut case = Case::new(CODE, None).keys(":");
    assert_eq!(case.caret(), Some("16.40 178.00 2.00 20.00".to_owned()));
    assert_eq!(case.editor.insert_text("ab", Instant::now()), Ok(true));
    assert_eq!(case.caret(), Some("33.20 178.00 2.00 20.00".to_owned()));
    let mut case = case.keys("esc");
    assert_eq!(case.caret(), Some("58.40 4.00 8.40 20.00".to_owned()));
}

#[test]
fn minibuffer_text() {
    let mut case = Case::new(CODE, None);
    assert_eq!(Minibuffer::text(&case.editor, true), (String::new(), None));
    case.editor.set_message("a.txt saved");
    assert_eq!(
        Minibuffer::text(&case.editor, true),
        ("a.txt saved".to_owned(), None)
    );
    let case = case.keys(":");
    assert_eq!(
        Minibuffer::text(&case.editor, true),
        (":".to_owned(), Some(1))
    );
}

#[test]
fn a_secret_prompt_shows_a_lock_and_nothing_typed() {
    let mut case = Case::new(CODE, None);
    case.editor
        .database_ssh_ask(1, 1, "Password for 'h': ".to_owned());
    let case = case.keys("s e c r e t");
    let shown = ("\u{ea75} Password for 'h': ".to_owned(), Some(20));
    assert_eq!(Minibuffer::text(&case.editor, true), shown);
    assert_eq!(
        Minibuffer::text(&case.editor, false),
        ("[hidden] Password for 'h': ".to_owned(), Some(27))
    );
    assert_eq!(
        case.editor.prompt().map(|prompt| prompt.input().to_owned()),
        Some("secret".to_owned())
    );
}

#[test]
fn search_hits_under_the_selection() {
    let mut case = Case::new("ab ab ab\nab\n", Some("a.txt")).search("ab");
    let (_, right) = StatusBar::texts(&case.editor, case.editor.focused(), false);
    assert_eq!(right, "1/4  1:2  UTF-8  LF");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn search_hits_partly_in_view() {
    let text = (0..40).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "line {n}");
        text
    });
    let case = Case::new(&text, None).search(r"\d\nl");
    let at = case.editor.focused_document().text().line_to_char(30);
    let mut case = case.select(Selection::single(at, at + 1));
    let (_, right) = StatusBar::texts(&case.editor, case.editor.focused(), false);
    assert_eq!(right, "39  31:1  UTF-8  LF");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn search_hit_counts() {
    let case = Case::new("ab ab ab ab ab", None).search("ab");
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).1,
        "1/5  1:2  UTF-8  LF"
    );
    let case = case.keys("n");
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).1,
        "2/5  1:5  UTF-8  LF"
    );
    let case = case.keys("l");
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).1,
        "5  1:6  UTF-8  LF"
    );
    let case = case.keys("i");
    let mut case = case;
    assert_eq!(case.editor.insert_text("x", Instant::now()), Ok(true));
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).1,
        "…  1:7  UTF-8  LF"
    );
    let case = case.keys("esc").answer();
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).1,
        "5  1:7  UTF-8  LF"
    );
    let case = case.keys("esc");
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).1,
        "1:7  UTF-8  LF"
    );
    let many = "a".repeat(querion_editor::HIT_CAP + 1);
    let case = Case::new(&many, None).search("a");
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).1,
        "1/100000+  1:1  UTF-8  LF"
    );
}

fn diagnostic(start: usize, end: usize, severity: Severity, message: &str) -> Diagnostic {
    Diagnostic {
        start,
        end,
        severity,
        message: message.to_owned(),
        source: Some("rustc".to_owned()),
        code: None,
        server: 0,
    }
}

/// `case` with `items`, not shown inside the text.
fn with_diagnostics(mut case: Case, items: Vec<Diagnostic>) -> Case {
    let document = case.editor.focused_view().document();
    case.editor.set_inline_diagnostics_shown(false);
    case.editor
        .set_diagnostics(document, items)
        .unwrap_or_else(|err| panic!("{err}"));
    case
}

/// `case` with `items` shown inside the text as the binary shows them
/// after the input that put the cursor where it is.
fn shown_inline(mut case: Case, items: Vec<Diagnostic>) -> Case {
    let document = case.editor.focused_view().document();
    case.editor
        .set_diagnostics(document, items)
        .unwrap_or_else(|err| panic!("{err}"));
    case.editor.take_requests();
    case
}

const INLINE_DIAGNOSTICS: &str = "let total = parse(input) + offset;\nlet x = 1;\nlet y = 2;\n";

#[test]
fn the_cursor_line_shows_rows_pointing_at_each_diagnostic() {
    let items = vec![
        diagnostic(18, 23, Severity::Warning, "unused variable: `input`"),
        diagnostic(27, 33, Severity::Error, "cannot add `&str` to `u32`"),
        diagnostic(39, 40, Severity::Error, "x is never read"),
    ];
    let case = Case::sized(INLINE_DIAGNOSTICS, Some("a.rs"), (700.0, 200.0));
    let mut case = shown_inline(case, items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn stacked_and_wrapped_diagnostics_join_their_connectors() {
    let items = vec![
        diagnostic(18, 23, Severity::Warning, "unused variable: `input`"),
        diagnostic(18, 23, Severity::Error, "mismatched types"),
        diagnostic(27, 33, Severity::Warning, "consider borrowing\nhere"),
    ];
    let case = Case::sized(INLINE_DIAGNOSTICS, Some("a.rs"), (700.0, 240.0));
    let mut case = shown_inline(case, items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn other_lines_show_their_most_severe_message_after_the_text() {
    let long = "a message far too long to fit in what is left of this narrow pane";
    let items = vec![
        diagnostic(39, 40, Severity::Warning, "first line\nsecond line"),
        diagnostic(41, 42, Severity::Error, "worse"),
        diagnostic(43, 44, Severity::Hint, "hidden hint"),
        diagnostic(51, 52, Severity::Warning, long),
    ];
    let mut case = shown_inline(Case::new(INLINE_DIAGNOSTICS, Some("a.rs")), items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn no_text_after_a_line_with_less_than_eight_cells_left() {
    let text = format!("{}\n{}\nshort\n", "x".repeat(31), "y".repeat(30));
    let items = vec![
        diagnostic(2, 3, Severity::Error, "no room"),
        diagnostic(34, 35, Severity::Error, "just room"),
        diagnostic(64, 65, Severity::Error, "rows"),
    ];
    let case = Case::new(&text, Some("a.rs")).select(Selection::single(67, 67));
    let mut case = shown_inline(case, items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn typing_hides_the_cursor_lines_text_and_keeps_its_rows() {
    let items = vec![diagnostic(39, 40, Severity::Error, "on the cursor line")];
    let case = Case::new(INLINE_DIAGNOSTICS, Some("a.rs")).select(Selection::single(36, 36));
    let mut case = shown_inline(case, items);
    case.editor
        .set_inline_diagnostics(querion_editor::InlineDiagnostics {
            cursor_line: None,
            ..querion_editor::InlineDiagnostics::default()
        });
    let normal = case.snapshot(false);
    assert!(normal.contains("on the cursor line"), "{normal}");
    let mut case = case.keys("i");
    case.editor.take_requests();
    let typing = case.snapshot(false);
    assert!(!typing.contains("on the cursor line"), "{typing}");
}

#[test]
fn text_after_lines_with_icons() {
    let items = vec![diagnostic(39, 40, Severity::Error, "with an icon")];
    let mut case = shown_inline(Case::new(INLINE_DIAGNOSTICS, Some("a.rs")).icons(), items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn gutter_signs_take_the_most_severe_color() {
    let items = vec![
        diagnostic(3, 7, Severity::Hint, "unused"),
        diagnostic(8, 9, Severity::Error, "expected type"),
        diagnostic(16, 20, Severity::Warning, "dead code"),
        diagnostic(26, 26, Severity::Info, "end"),
    ];
    let mut case = with_diagnostics(Case::new(CODE, Some("/w/main.rs")), items)
        .select(Selection::single(26, 26));
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn underlines_follow_a_range_over_lines_and_a_lone_break() {
    let items = vec![
        diagnostic(8, 18, Severity::Error, "spans lines"),
        diagnostic(11, 12, Severity::Warning, "on the break"),
        diagnostic(2, 2, Severity::Hint, "empty"),
    ];
    let mut case = with_diagnostics(Case::new(CODE, Some("/w/main.rs")), items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn diagnostic_underlines_are_dashed_per_cell() {
    let items = vec![
        diagnostic(16, 20, Severity::Error, "four cells"),
        diagnostic(2, 2, Severity::Hint, "empty"),
    ];
    let mut case = with_diagnostics(Case::new(CODE, Some("/w/main.rs")), items);
    let scene = case.scene(false);
    let theme = Theme::default();
    let under = |color: Rgba| -> Vec<querion_render::Rect> {
        scene.layers[1]
            .under
            .iter()
            .filter(|quad| quad.color == color)
            .map(|quad| quad.rect)
            .collect()
    };
    let cell = 8.4;
    let text_x = 58.4;
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let errors = under(theme.error);
    assert_eq!(errors.len(), 4, "{errors:?}");
    for (k, rect) in errors.iter().enumerate() {
        let left = text_x + convert::f32_from_usize(4 + k) * cell;
        assert!(near(rect.x, left + cell / 8.0), "{k}: {rect:?}");
        assert!(near(rect.width, cell * 0.75), "{k}: {rect:?}");
        assert!(near(rect.height, 2.0), "{k}: {rect:?}");
        assert!(near(rect.y, errors[0].y), "{k}: {rect:?}");
    }
    let hints = under(theme.hint);
    assert_eq!(hints.len(), 1, "{hints:?}");
    assert!(
        near(hints[0].x, text_x + 2.0 * cell + cell / 8.0),
        "{hints:?}"
    );
    assert!(near(hints[0].width, cell * 0.75), "{hints:?}");
}

#[test]
fn diagnostics_show_in_a_file_without_a_language() {
    let items = vec![diagnostic(0, 2, Severity::Warning, "w")];
    let mut case = with_diagnostics(Case::new(CODE, Some("notes.txt")), items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn status_counts_and_the_message_under_the_cursor() {
    let items = vec![
        diagnostic(0, 2, Severity::Error, "first\nmore"),
        diagnostic(3, 7, Severity::Warning, "w"),
        diagnostic(16, 20, Severity::Error, "second"),
        diagnostic(17, 18, Severity::Hint, "h"),
    ];
    let mut case = with_diagnostics(Case::new(CODE, Some("/w/main.rs")), items)
        .select(Selection::single(16, 17));
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).1,
        "E2 W1  2:5  rust  UTF-8  LF"
    );
    assert_eq!(
        Minibuffer::text(&case.editor, true),
        ("error: second (rustc)".to_owned(), None)
    );
    case.editor.set_message("saved");
    assert_eq!(
        Minibuffer::text(&case.editor, true),
        ("saved".to_owned(), None)
    );
    let mut case = case.keys("esc").select(Selection::single(0, 1));
    assert_snapshot!(case.snapshot(false));
    let hints = with_diagnostics(
        Case::new(CODE, Some("/w/main.rs")),
        vec![diagnostic(5, 6, Severity::Hint, "h")],
    );
    assert_eq!(
        StatusBar::texts(&hints.editor, hints.editor.focused(), false).1,
        "1:1  rust  UTF-8  LF"
    );
    let warnings = with_diagnostics(
        Case::new(CODE, Some("/w/main.rs")),
        vec![diagnostic(5, 6, Severity::Warning, "w")],
    );
    assert_eq!(
        StatusBar::texts(&warnings.editor, warnings.editor.focused(), false).1,
        "W1  1:1  rust  UTF-8  LF"
    );
}

const LONG: &str = "crates/querion-editor/src/deeply/nested/directory/file_name.rs";

/// `space f` with `labels` listed, then `query` typed and ranked as the
/// binary ranks it.
fn file_picker(case: Case, labels: &[&str], done: bool, query: &str) -> Case {
    let mut case = case.with_picker().keys("space f");
    let picker = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::ListFiles { picker, .. } => Some(picker),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no ListFiles"));
    let labels = labels.iter().map(|label| (*label).to_owned()).collect();
    assert!(case.editor.picker_items(picker, labels, done));
    rank_query(case, query)
}

/// `query` typed into the open picker and ranked as the binary ranks it.
fn rank_query(mut case: Case, query: &str) -> Case {
    if !query.is_empty() {
        case.editor
            .insert_text(query, Instant::now())
            .unwrap_or_else(|err| panic!("{err}"));
    }
    for request in case.editor.take_requests() {
        if let Request::RankPicker {
            picker,
            generation,
            query,
            kind,
            items,
            narrow,
        } = request
        {
            let ranked = querion_editor::picker::rank_after(
                &items,
                &query,
                &kind,
                RANK_CAP,
                narrow.as_ref(),
            );
            assert!(case.editor.picker_ranked(picker, generation, ranked));
        }
    }
    case
}

#[test]
fn file_picker_with_a_query_and_a_long_label() {
    let labels = ["src/main.rs", "src/editor.rs", "README.md", LONG];
    let mut case = file_picker(Case::new(CODE, Some("main.rs")), &labels, false, "ed").keys("down");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn file_picker_scrolls_to_the_selection() {
    let labels: Vec<String> = (0..20).map(|n| format!("f{n:02}.rs")).collect();
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let mut case = file_picker(Case::new(CODE, None), &refs, true, "").keys("up");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn buffer_picker_lists_the_documents() {
    let mut case = Case::new(CODE, Some("/tmp/main.rs"));
    case.editor.open_document(Rope::from_str("x"), None);
    let mut case = case.with_picker().keys("space b down");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn the_picker_selection_stays_inside_the_border() {
    let mut case = Case::new(CODE, Some("/tmp/main.rs"));
    case.editor.open_document(Rope::from_str("x"), None);
    let mut case = case.with_picker().keys("space b down");
    let theme = Theme::default();
    let border = case.boxes(3, theme.border);
    assert_eq!(border.len(), 7);
    let left = border.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
    let right = border
        .iter()
        .map(|r| r.x + r.width)
        .fold(f32::NEG_INFINITY, f32::max);
    let selection = case.boxes(3, theme.selection);
    assert_eq!(selection.len(), 1);
    let row = selection[0];
    assert!(row.x >= left + 1.0, "{row:?} {left}");
    assert!(row.x + row.width <= right - 1.0, "{row:?} {right}");
    assert!(row.width >= right - left - 2.0 - 1e-3, "{row:?}");
}

#[test]
fn a_short_window_shows_only_the_picker_input() {
    let mut case = file_picker(Case::sized(CODE, None, (400.0, 74.0)), &["a.rs"], true, "a");
    assert_eq!(case.viewports().1, Some(0));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn no_picker_draws_nothing_and_takes_no_space() {
    let mut plain = Case::new(CODE, None);
    let mut case = Case::new(CODE, None).with_picker();
    assert_eq!(case.viewports().0, plain.viewports().0);
    let scene = case.scene(true);
    assert_eq!(scene.layers.len(), 4);
    assert_eq!(scene.layers[3], querion_render::Layer::default());
    assert_eq!(scene.layers[..3], plain.scene(true).layers[..]);
}

#[test]
fn the_picker_has_the_caret() {
    let case = file_picker(Case::new(CODE, None), &["a.rs"], true, "ab");
    let mut case = case.keys("left");
    let caret = case.caret();
    assert!(caret.is_some());
    assert_snapshot!(caret.unwrap_or_default());
}

/// The command palette opened with `user` over the built-in keymap, then
/// `query` typed and ranked.
fn command_palette(case: Case, user: &str, query: &str) -> Case {
    let mut case = case.with_picker();
    let user = querion_config::keymap::parse(user, std::path::Path::new("keymap.toml"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = querion_editor::Keymap::resolve(
        &querion_config::keymap::defaults(),
        &user,
        case.editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    case.editor.set_keymap(keymap);
    case.editor
        .run(
            "command_palette",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    rank_query(case, query)
}

const MANY_KEYS: &str = "[normal]\n\"space a\" = \"search_selection\"\n\"space c\" = \"search_selection\"\n\"space d\" = \"search_selection\"\n\"space e\" = \"search_selection\"\n";

#[test]
fn command_palette_shows_names_keys_and_docs_in_columns() {
    let case = Case::sized(CODE, None, (1000.0, 200.0));
    let mut case = command_palette(case, MANY_KEYS, "search_sel");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn marked_files_show_a_dot_and_their_count() {
    let labels = ["a.rs", "b.rs", "c.rs"];
    let mut case = file_picker(Case::new(CODE, None), &labels, true, "").keys("tab down tab");
    assert_snapshot!(case.layer(3));
}

#[test]
fn buffer_rows_show_modified_and_diagnostic_counts() {
    let items = vec![
        diagnostic(0, 2, Severity::Error, "e"),
        diagnostic(3, 4, Severity::Error, "e"),
        diagnostic(5, 6, Severity::Warning, "w"),
    ];
    let case = with_diagnostics(Case::new(CODE, Some("/tmp/main.rs")), items).keys("i x esc");
    let mut case = case.with_picker().keys("space b");
    assert_snapshot!(case.layer(3));
}

#[test]
fn hints_off_give_the_row_to_the_list() {
    let options = Options {
        picker_hints: false,
        ..TEXT_MARKS
    };
    let case = Case::new(CODE, Some("/tmp/main.rs")).options(options);
    let mut case = case.with_picker().keys("space b");
    assert_eq!(case.viewports().1, Some(5));
    assert!(!case.layer(3).contains("ret show"));
}

#[test]
fn command_palette_in_a_narrow_window_leaves_the_doc_out() {
    let case = Case::new(CODE, None);
    let mut case = command_palette(case, "", "goto_l");
    assert_snapshot!(case.snapshot(true));
}

/// `keys` then the view sizes of the new layout, as the next frame sets
/// them.
fn split(case: Case, keys: &str) -> Case {
    let mut case = case.keys(keys);
    case.resize();
    case
}

#[test]
fn two_views_side_by_side() {
    let case = Case::new(CODE, Some("main.rs")).select(Selection::single(16, 17));
    let mut case = split(case, "C-w v");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn two_views_stacked() {
    let case = Case::new(CODE, Some("main.rs")).select(Selection::single(16, 17));
    let mut case = split(case, "C-w s");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn three_views_nested_with_the_separator_through_the_status_lines() {
    let case = Case::new(CODE, Some("main.rs"));
    let mut case = split(case, "C-w v C-w s");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn unfocused_cursors_stay_while_the_focused_one_blinks() {
    let ranges = vec![Range::new(0, 1), Range::new(16, 17)];
    let selection = Selection::new(ranges, 1).unwrap_or_else(|err| panic!("{err}"));
    let case = Case::new(CODE, Some("main.rs")).select(selection);
    let mut case = split(case, "C-w v");
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn an_unfocused_view_in_insert_mode_draws_blocks() {
    let case = Case::new(CODE, Some("main.rs")).select(Selection::single(16, 17));
    let mut case = split(case, "C-w v i");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn odd_widths_give_the_first_pane_the_extra_pixel() {
    let case = Case::sized(CODE, None, (402.0, 200.0));
    let mut case = split(case, "C-w v C-w v");
    let viewports = case.viewports().0;
    assert_eq!(viewports.len(), 3);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_pane_shorter_than_its_status_line_shows_only_part_of_it() {
    let mut case = Case::sized(CODE, None, (400.0, 90.0));
    let view = case.editor.focused();
    case.editor
        .set_view_size(view, 0, 0)
        .unwrap_or_else(|err| panic!("{err}"));
    let mut case = split(case, "C-w s C-w s");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn viewports_list_every_view_with_its_rows_and_columns() {
    let case = Case::new("fn a() {}\n", Some("a.rs"));
    let mut case = split(case, "C-w v C-w s");
    let viewports = case.viewports().0;
    let views = case.editor.layout().leaves();
    let sizes: Vec<_> = viewports
        .iter()
        .map(|viewport| (viewport.view, viewport.rows, viewport.columns))
        .collect();
    assert_eq!(
        sizes,
        [(views[0], 7, 16), (views[1], 3, 16), (views[2], 3, 16)]
    );
    for (view, rows, columns) in sizes {
        let size = case.editor.view(view).map(|v| (v.height(), v.width()));
        assert_eq!(size, Ok((rows, columns)));
    }
}

#[test]
fn caret_comes_from_the_focused_pane() {
    let case = Case::new(CODE, Some("main.rs")).select(Selection::single(16, 17));
    let mut case = split(case, "C-w v");
    assert_eq!(case.caret().as_deref(), Some("293.00 24.00 8.40 20.00"));
    let mut case = split(case, "C-w h");
    assert_eq!(case.caret().as_deref(), Some("92.00 24.00 8.40 20.00"));
}

#[test]
fn an_unfocused_status_line_shows_the_file_and_position() {
    let mut case = Case::new(CODE, Some("main.rs"))
        .select(Selection::single(16, 17))
        .keys("C-w v g g i");
    case.editor
        .insert_text("x", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let mut case = case.keys("esc");
    let views = case.editor.layout().leaves();
    assert_eq!(
        StatusBar::texts(&case.editor, views[0], false),
        ("main.rs [+]".to_owned(), "2:5".to_owned())
    );
    assert_eq!(
        StatusBar::texts(&case.editor, views[1], false).0,
        "NOR  main.rs [+]"
    );
    assert_eq!(case.viewports().0.len(), 2);
}

fn numbered(lines: usize) -> String {
    (0..lines).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "line {n}");
        text
    })
}

/// `lines` numbered lines, the cursor on line `at`.
fn long(lines: usize, at: usize, options: Options) -> Case {
    let case = Case::new(&numbered(lines), Some("notes.txt")).options(options);
    let pos = case.editor.focused_document().text().line_to_char(at);
    case.select(Selection::single(pos, pos + 1))
}

/// A cursor at the start of each of `lines`, the primary one at line
/// `primary`.
fn cursors_on(case: Case, lines: impl IntoIterator<Item = usize>, primary: usize) -> Case {
    let text = case.editor.focused_document().text().clone();
    let lines: Vec<usize> = lines.into_iter().collect();
    let ranges = lines
        .iter()
        .map(|&line| {
            let at = text.line_to_char(line);
            Range::new(at, at + 1)
        })
        .collect();
    let index = lines
        .iter()
        .position(|&line| line == primary)
        .unwrap_or_else(|| panic!("no cursor on line {primary}"));
    case.select(Selection::new(ranges, index).unwrap_or_else(|err| panic!("{err}")))
}

fn cursor_boxes(case: &mut Case) -> (Vec<querion_render::Rect>, Vec<querion_render::Rect>) {
    let theme = Theme::default();
    (
        case.boxes(1, theme.cursor),
        case.boxes(1, theme.secondary_cursor),
    )
}

#[test]
fn cursors_off_screen_draw_nothing_and_the_primary_keeps_its_color() {
    let mut every = cursors_on(Case::new(&numbered(40), None), 0..40, 30);
    let (primary, others) = cursor_boxes(&mut every);
    assert_eq!(primary.len(), 1);
    assert_ne!(others, []);
    let top = every.editor.focused_view().top();
    let rows = every.editor.focused_view().height();
    assert!(top > 1 && top + rows + 1 < 40, "top {top}, rows {rows}");
    let mut shown = cursors_on(Case::new(&numbered(40), None), top - 1..=top + rows + 1, 30);
    assert_eq!(shown.editor.focused_view().top(), top);
    assert_eq!(cursor_boxes(&mut every), cursor_boxes(&mut shown));
}

#[test]
fn a_selection_from_above_the_screen_draws_its_visible_lines() {
    let case = Case::new(&numbered(40), None);
    let text = case.editor.focused_document().text().clone();
    let (from, to) = (text.line_to_char(2), text.line_to_char(38) + 1);
    let mut case = case.select(Selection::single(from, to));
    let top = case.editor.focused_view().top();
    assert!(top > 2, "top {top}");
    let selected = case.boxes(1, Theme::default().selection);
    let rows = case.editor.focused_view().height();
    assert!(
        selected.len() >= rows,
        "{} boxes, {rows} rows",
        selected.len()
    );
}

#[test]
fn the_cursor_at_the_end_draws_after_cursors_above_the_screen() {
    let case = Case::new(&numbered(40), None);
    let end = case.editor.focused_document().text().len_chars();
    let text = case.editor.focused_document().text().clone();
    let mut ranges: Vec<Range> = (0..40)
        .map(|line| {
            let at = text.line_to_char(line);
            Range::new(at, at + 1)
        })
        .collect();
    ranges.push(Range::point(end));
    let mut case = case.select(Selection::new(ranges, 40).unwrap_or_else(|err| panic!("{err}")));
    assert!(case.editor.focused_view().top() > 0);
    let (primary, others) = cursor_boxes(&mut case);
    assert_eq!(primary.len(), 1);
    assert_ne!(others, []);
}

const RELATIVE: Options = Options {
    line_numbers: LineNumbers::Relative,
    tab_bar: TabBarMode::Multiple,
    picker_hints: true,
    icons: false,
};

#[test]
fn relative_numbers_count_from_the_cursor_line() {
    let mut case = long(40, 30, RELATIVE);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn relative_numbers_are_absolute_in_insert_mode() {
    let mut normal = long(40, 30, RELATIVE);
    let mut insert = long(40, 30, RELATIVE).mode(Mode::Insert);
    let mut absolute = long(40, 30, TEXT_MARKS).mode(Mode::Insert);
    assert_ne!(insert.snapshot(true), normal.snapshot(true));
    assert_eq!(insert.snapshot(true), absolute.snapshot(true));
}

#[test]
fn line_numbers_off_keep_the_sign_cell() {
    let options = Options {
        line_numbers: LineNumbers::Off,
        ..TEXT_MARKS
    };
    let items = vec![diagnostic(3, 7, Severity::Error, "e")];
    let mut case = with_diagnostics(Case::new(CODE, Some("main.rs")).options(options), items);
    assert_eq!(case.viewports().0[0].columns, 44);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_thousand_lines_widen_the_number_column() {
    let mut short = Case::new(&numbered(998), None);
    let mut wide = Case::new(&numbered(999), None);
    let (columns, wider) = (
        short.viewports().0[0].columns,
        wide.viewports().0[0].columns,
    );
    assert_eq!(columns, wider + 1);
    let mut case = long(1200, 1199, TEXT_MARKS);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn the_scrollbar_ticks_diagnostics_and_search_hits() {
    let case = long(100, 0, TEXT_MARKS).search("line 5");
    let text = case.editor.focused_document().text().clone();
    let at = |line| text.line_to_char(line);
    let items = vec![
        diagnostic(at(20), at(20) + 1, Severity::Hint, "h"),
        diagnostic(at(50), at(50) + 1, Severity::Error, "e"),
        diagnostic(at(90), at(90) + 1, Severity::Warning, "w"),
    ];
    let mut case = with_diagnostics(case, items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn hits_leave_the_scrollbar_while_the_search_is_stale() {
    let mut case = long(100, 0, TEXT_MARKS).search("line 5");
    let ticks = |case: &mut Case| {
        let scene = case.scene(false);
        scene.layers[1]
            .over
            .iter()
            .filter(|quad| quad.color == Theme::default().scrollbar_hit)
            .count()
    };
    assert_eq!(ticks(&mut case), 2);
    let mut case = case.mode(Mode::Insert);
    assert_eq!(case.editor.insert_text("x", Instant::now()), Ok(true));
    assert_eq!(ticks(&mut case), 0);
}

#[test]
fn side_by_side_gutters_and_scrollbars() {
    let case = long(60, 40, TEXT_MARKS);
    let mut case = split(case, "C-w v g g");
    assert_snapshot!(case.snapshot(true));
}

fn tabs(paths: &[&str], size: (f32, f32), mode: TabBarMode) -> Case {
    let mut case = Case::sized(CODE, Some(paths[0]), size).options(Options {
        tab_bar: mode,
        ..TEXT_MARKS
    });
    for path in &paths[1..] {
        case.editor.open_file(
            std::path::PathBuf::from(path),
            FileText::new(Rope::from_str("x\n")),
            querion_editor::Place::Focused,
        );
    }
    case.resize();
    case
}

/// The font size and the line heights `line-height` 1.0 and 2.0 give
/// with it.
const LINE_HEIGHTS: [f32; 2] = [14.0, 28.0];

#[test]
fn rows_step_by_the_line_height_at_both_ends() {
    for line_height in LINE_HEIGHTS {
        let mut case = tabs(&["/w/a.rs", "/w/b.txt"], common::SIZE, TabBarMode::Multiple)
            .line_height(line_height)
            .keys("C-w v g p")
            .select(Selection::single(16, 17));
        assert_snapshot!(
            format!("rows_step_by_the_line_height_{line_height}"),
            case.snapshot(true)
        );
    }
}

#[test]
fn picker_rows_step_by_the_line_height_at_both_ends() {
    let labels = ["src/main.rs", "src/editor.rs", "README.md", LONG];
    for line_height in LINE_HEIGHTS {
        let case = Case::new(CODE, Some("main.rs")).line_height(line_height);
        let mut case = file_picker(case, &labels, true, "").keys("down");
        assert_snapshot!(
            format!("picker_rows_step_by_the_line_height_{line_height}"),
            case.snapshot(true)
        );
    }
}

#[test]
fn dashboard_fits_a_short_window_at_line_height_two() {
    let mut case = Case::dashboard((400.0, 200.0)).line_height(28.0);
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn one_tab_shows_no_bar_unless_always() {
    let mut one = tabs(&["/w/a.rs"], common::SIZE, TabBarMode::Multiple);
    assert_eq!(one.scene(true).layers[0], querion_render::Layer::default());
    let mut always = tabs(&["/w/a.rs"], common::SIZE, TabBarMode::Always);
    assert_snapshot!(always.snapshot(true));
    assert_eq!(always.viewports().0[0].rows, one.viewports().0[0].rows - 1);
}

#[test]
fn three_tabs_with_the_shown_ones_bright() {
    let mut case = tabs(
        &["/w/a.rs", "/w/b.txt", "/w/c.toml"],
        common::SIZE,
        TabBarMode::Multiple,
    )
    .keys("C-w v g p i");
    assert_eq!(case.editor.insert_text("y", Instant::now()), Ok(true));
    let mut case = case.keys("esc");
    assert_snapshot!(case.snapshot(true));
    let mut never = tabs(
        &["/w/a.rs", "/w/b.txt", "/w/c.toml"],
        common::SIZE,
        TabBarMode::Never,
    );
    assert_eq!(
        never.scene(true).layers[0],
        querion_render::Layer::default()
    );
}

#[test]
fn same_name_tabs_show_their_parents() {
    let mut case = tabs(
        &["/w/core/mod.rs", "/w/ui/mod.rs", "/w/main.rs"],
        common::SIZE,
        TabBarMode::Multiple,
    );
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn overflowing_tabs_keep_the_current_one_in_view() {
    let paths = [
        "/w/first.rs",
        "/w/second.rs",
        "/w/third.rs",
        "/w/fourth.rs",
        "/w/fifth.rs",
        "/w/sixth.rs",
    ];
    let mut case = tabs(&paths, (300.0, 200.0), TabBarMode::Multiple).keys("g n g n g n");
    assert_snapshot!(case.snapshot(true));
}

/// The frame's dump with the version written `<version>` and the x of its
/// centred run written `<x>`, so a bump, even one that changes the
/// version's length, leaves the snapshots alone.
fn versionless(case: &mut Case) -> String {
    let dump = case
        .snapshot(true)
        .replace(env!("CARGO_PKG_VERSION"), "<version>");
    let lines: Vec<&str> = dump.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let before_version = lines
            .get(i + 1)
            .is_some_and(|next| next.contains("\"Querion <version>\""));
        match line.split_once(" at ") {
            Some((head, rest)) if before_version => {
                let y_on = rest.split_once(' ').map_or("", |(_, y_on)| y_on);
                out.push(format!("{head} at <x> {y_on}"));
            }
            _ => out.push((*line).to_owned()),
        }
    }
    let mut joined = out.join("\n");
    if dump.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// The logo as the renderer holds it, when a GPU adapter is there.
fn logo() -> Option<querion_render::ImageId> {
    let gpu = querion_render::Gpu::offscreen().ok()?;
    let mut renderer = querion_render::Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let image = querion_render::Image::new(48, 50, vec![255; 48 * 50 * 4])?;
    Some(renderer.add_image(&gpu, &image))
}

#[test]
fn dashboard_with_logo_and_menu() {
    let Some(logo) = logo() else {
        println!("skipped: no GPU adapter");
        return;
    };
    let mut case = Case::dashboard((800.0, 640.0)).logo(Some(logo));
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn dashboard_keeps_the_logo_space_until_the_image_is_there() {
    let mut case = Case::dashboard((800.0, 640.0));
    let scene = case.scene(true);
    assert_eq!(scene.layers[2].images, []);
    let version = scene.layers[2].text[0].origin.1;
    assert!(version >= 9.0 * 20.0, "{version}");
}

#[test]
fn dashboard_asks_for_the_logo_in_its_physical_pixels() {
    let mut case = Case::dashboard((800.0, 640.0)).logo_source((1228, 1281));
    assert_eq!(case.logo_size(), Some((192, 200)));
    let mut case = Case::dashboard((800.0, 640.0))
        .scaled(1.5)
        .logo_source((1228, 1281));
    assert_eq!(case.logo_size(), Some((288, 300)));
    let mut case = Case::dashboard((400.0, 200.0)).logo_source((1228, 1281));
    assert_eq!(case.logo_size(), None);
}

#[test]
fn dashboard_in_a_short_window_drops_the_logo() {
    let mut case = Case::dashboard((400.0, 200.0));
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn dashboard_is_the_version_and_the_menu() {
    let mut case = Case::dashboard((400.0, 300.0));
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn dashboard_in_a_narrow_window_cuts_the_labels() {
    let mut case = Case::dashboard((150.0, 300.0)).keys("j j");
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn gutter_signs_as_icons() {
    let items = vec![
        diagnostic(3, 7, Severity::Hint, "unused"),
        diagnostic(8, 9, Severity::Error, "expected type"),
        diagnostic(16, 20, Severity::Warning, "dead code"),
        diagnostic(26, 26, Severity::Info, "end"),
    ];
    let mut case = with_diagnostics(Case::new(CODE, Some("/w/main.rs")).icons(), items)
        .select(Selection::single(26, 26));
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn tabs_and_status_bar_marks_as_icons() {
    let mut case = tabs(
        &["/w/a.rs", "/w/b.txt", "/w/c.toml"],
        common::SIZE,
        TabBarMode::Multiple,
    )
    .icons()
    .keys("C-w v g p i");
    assert_eq!(case.editor.insert_text("y", Instant::now()), Ok(true));
    let mut case = case.keys("esc");
    assert_snapshot!(case.snapshot(true));
    let read_only = Case::file(
        FileText {
            text: Rope::from_str("a\0b\n"),
            encoding: Encoding::Utf8,
            read_only: Some(ReadOnly::Binary),
        },
        "/data.bin",
    );
    assert_eq!(
        StatusBar::texts(&read_only.editor, read_only.editor.focused(), true).0,
        "NOR  data.bin \u{ea75}"
    );
}

#[test]
fn a_cut_tab_label_keeps_its_icon() {
    const LABEL_CELLS: usize = 32;
    let long = format!("/w/{}.rs", "d".repeat(40));
    let mut case = tabs(&["/w/b.rs", &long], common::SIZE, TabBarMode::Multiple)
        .icons()
        .keys("i");
    assert_eq!(case.editor.insert_text("y", Instant::now()), Ok(true));
    let tabs = case.editor.tabs();
    let labels = querion_ui::TabBar::labels(&case.editor, &tabs, true);
    let modified = labels
        .iter()
        .find(|label| label.ends_with('\u{ea71}'))
        .unwrap_or_else(|| panic!("{labels:?}"));
    assert!(modified.starts_with('…'), "{modified}");
    assert_eq!(modified.chars().count(), LABEL_CELLS + 2);
}

const CONNECTIONS: &str = "[connections.shop]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     [connections.notes]\n\
     engine = \"sqlite\"\n\
     path = \"/data/notes.db\"\n";

fn connections(case: &mut Case) {
    let databases = querion_config::Databases::parse(CONNECTIONS, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    case.editor.set_databases(databases);
    case.editor.settle_panels();
}

fn left_database() -> Case {
    let mut case = Case::sized(CODE, Some("main.rs"), (640.0, 240.0));
    case.editor
        .set_panel_settings(querion_editor::PanelSettings {
            database: querion_editor::DockSide::Left,
            ..querion_editor::PanelSettings::default()
        });
    connections(&mut case);
    case.with_docks()
}

const RED_TINT: Rgba = Rgba::new(0xff, 0, 0, 0x33);

fn red_shop() -> querion_config::Databases {
    let source = CONNECTIONS.replacen("user = \"me\"\n", "user = \"me\"\ncolor = \"#ff0000\"\n", 1);
    querion_config::Databases::parse(&source, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"))
}

#[test]
fn a_colored_connection_tints_its_rows_under_the_selection() {
    let mut case = left_database();
    case.editor.set_databases(red_shop());
    case.editor.settle_panels();
    let mut case = case.keys("space [");
    let theme = Theme::default();
    let scene = case.scene(true);
    let under = scene
        .layers
        .iter()
        .map(|layer| &layer.under)
        .find(|under| under.iter().any(|quad| quad.color == RED_TINT))
        .unwrap_or_else(|| panic!("no tint"));
    let tints: Vec<usize> = (0..under.len())
        .filter(|&n| under[n].color == RED_TINT)
        .collect();
    assert_ne!(tints, [] as [usize; 0]);
    for &n in &tints {
        let tint = &under[n];
        assert_eq!(
            tint.rect.y, under[tints[0]].rect.y,
            "only shop's row: {under:?}"
        );
        let selected = under
            .iter()
            .position(|quad| quad.color == theme.selection && quad.rect == tint.rect)
            .unwrap_or_else(|| panic!("shop not selected: {under:?}"));
        assert!(n < selected);
    }
}

#[test]
fn a_left_dock_shows_the_connections() {
    let mut case = left_database().keys("space [ j");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn an_unfocused_dock_draws_its_selection_as_the_current_line() {
    let mut case = left_database().keys("space [ esc");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn the_bottom_dock_shows_the_database_panel() {
    let mut case = Case::sized(CODE, Some("main.rs"), (640.0, 360.0));
    case.editor
        .set_panel_settings(querion_editor::PanelSettings {
            database: querion_editor::DockSide::Bottom,
            ..querion_editor::PanelSettings::default()
        });
    connections(&mut case);
    let mut case = case.with_docks().keys("space -");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn the_filter_line_takes_the_header_with_a_caret() {
    let mut case = left_database().keys("space [ / s h o");
    assert_snapshot!(case.snapshot(true));
    assert!(case.caret().is_some());
}

#[test]
fn long_labels_are_cut_and_positions_kept() {
    let mut case = Case::sized(CODE, Some("main.rs"), (420.0, 240.0));
    case.editor
        .set_panel_settings(querion_editor::PanelSettings {
            database: querion_editor::DockSide::Left,
            left_size: 24,
            ..querion_editor::PanelSettings::default()
        });
    connections(&mut case);
    let mut case = case.with_docks().keys("space [");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_narrow_window_hides_the_docks() {
    let mut case = Case::sized(CODE, Some("main.rs"), (240.0, 200.0));
    case.editor
        .set_panel_settings(querion_editor::PanelSettings {
            database: querion_editor::DockSide::Left,
            ..querion_editor::PanelSettings::default()
        });
    let mut case = case.with_docks().keys("space [");
    assert_snapshot!(case.snapshot(true));
    let left = case.editor.docks().get(querion_editor::DockSide::Left);
    assert!(left.is_open());
    assert_eq!(left.drawn().map(|(rows, _)| rows), Some(0));
    assert!(matches!(
        case.editor.focused_on(),
        querion_editor::Focus::View(_)
    ));
}

#[test]
fn docks_are_framed_with_their_pane_facing_corners_rounded() {
    use querion_editor::{DockSide, PanelSettings};
    use querion_render::CornerAt;
    let theme = Theme::default();
    for (side, keys, rounded) in [
        (
            DockSide::Left,
            "space [ j",
            [CornerAt::TopRight, CornerAt::BottomRight],
        ),
        (
            DockSide::Right,
            "space ] j",
            [CornerAt::TopLeft, CornerAt::BottomLeft],
        ),
        (
            DockSide::Bottom,
            "space - j",
            [CornerAt::TopLeft, CornerAt::TopRight],
        ),
    ] {
        let mut case = Case::sized(CODE, Some("main.rs"), (640.0, 360.0));
        case.editor.set_panel_settings(PanelSettings {
            database: side,
            ..PanelSettings::default()
        });
        connections(&mut case);
        let mut case = case.with_docks().keys(keys);
        let scene = case.scene(true);
        let dock = scene
            .layers
            .iter()
            .find(|layer| {
                layer
                    .under
                    .iter()
                    .any(|quad| quad.color == theme.border && quad.corner.is_some())
            })
            .unwrap_or_else(|| panic!("{side:?}: no framed dock"));
        let quads: Vec<_> = dock.under.iter().collect();
        let border: Vec<_> = quads
            .iter()
            .filter(|quad| quad.color == theme.border)
            .collect();
        let at: Vec<CornerAt> = border
            .iter()
            .filter_map(|quad| quad.corner.map(|corner| corner.at))
            .collect();
        assert_eq!(at, rounded, "{side:?}");
        let (left, top, right, bottom) = border.iter().fold(
            (f32::INFINITY, f32::INFINITY, 0.0_f32, 0.0_f32),
            |(l, t, r, b), quad| {
                (
                    l.min(quad.rect.x),
                    t.min(quad.rect.y),
                    r.max(quad.rect.x + quad.rect.width),
                    b.max(quad.rect.y + quad.rect.height),
                )
            },
        );
        if side != DockSide::Bottom {
            let size = case.editor.docks().get(side).size();
            assert!(
                (right - left - (f32::from(size) * 8.4 + 2.0)).abs() < 1e-3,
                "{side:?} {left} {right}"
            );
        }
        let inside = |quad: &&&querion_render::Quad| {
            quad.rect.x >= left + 1.0 - 1e-3
                && quad.rect.y >= top + 1.0 - 1e-3
                && quad.rect.x + quad.rect.width <= right - 1.0 + 1e-3
                && quad.rect.y + quad.rect.height <= bottom - 1.0 + 1e-3
        };
        let within = |quad: &&&querion_render::Quad| {
            quad.rect.x >= left - 1e-3
                && quad.rect.y >= top - 1e-3
                && quad.rect.x + quad.rect.width <= right + 1e-3
                && quad.rect.y + quad.rect.height <= bottom + 1e-3
        };
        let fills: Vec<_> = quads
            .iter()
            .filter(|quad| quad.color != theme.border)
            .filter(within)
            .collect();
        assert!(
            fills.iter().any(|quad| quad.color == theme.selection),
            "{side:?}"
        );
        for quad in &fills {
            assert!(inside(quad), "{side:?} {quad:?}");
        }
    }
}

fn virtual_rows(line: usize, texts: &[&str], background: Option<Role>) -> Block {
    Block {
        line,
        rows: texts
            .iter()
            .map(|text| VirtualRow {
                text: (*text).to_owned(),
                spans: vec![RoleSpan {
                    bytes: 0..1,
                    role: Role::Dim,
                }],
                background,
                marks: Vec::new(),
                guides: Vec::new(),
            })
            .collect(),
    }
}

#[test]
fn virtual_rows_above_lines_and_after_the_last_one() {
    let blocks = vec![
        virtual_rows(0, &["above one"], None),
        virtual_rows(
            2,
            &["old a", "old b"],
            Some(Role::Severity(Severity::Error)),
        ),
        virtual_rows(4, &["after"], None),
    ];
    let mut case = Case::new("one\ntwo\nthree\nfour", Some("notes.txt"))
        .options(TEXT_MARKS)
        .blocks(blocks)
        .select(Selection::single(0, 1));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_selection_around_a_block_draws_on_lines_only() {
    let mut case = Case::new(CODE, Some("main.rs"))
        .options(TEXT_MARKS)
        .blocks(vec![virtual_rows(1, &["removed();"], None)])
        .select(Selection::single(3, 20));
    assert_snapshot!(case.snapshot(false));
}

/// `case` with an activity running for `seconds`.
fn busy(mut case: Case, label: &str, seconds: u64) -> Case {
    let start = Instant::now();
    case.editor
        .activities_mut()
        .start(ActivityId(1), label.to_owned(), start);
    case.editor
        .tick_activities(start + Duration::from_secs(seconds));
    case
}

const MINIBUFFER: usize = 2;

/// The quads of the spinner in the minibuffer's layer, in `color`
/// whatever their alpha.
fn dots(case: &mut Case, layer: usize, color: Rgba) -> Vec<querion_render::Rect> {
    let scene = case.scene(false);
    let rgb = |color: Rgba| [color.0[0], color.0[1], color.0[2]];
    scene.layers[layer]
        .over
        .iter()
        .filter(|quad| rgb(quad.color) == rgb(color))
        .map(|quad| quad.rect)
        .collect()
}

#[test]
fn nothing_is_drawn_without_an_activity() {
    let mut case = Case::new(CODE, None);
    assert_eq!(Minibuffer::loader_text(&case.editor, 40), None);
    assert_eq!(case.scene(false).layers[MINIBUFFER].over, []);
}

#[test]
fn the_loader_is_at_the_right_end_beside_the_message() {
    let mut case = busy(Case::new(CODE, None), "opening main.rs", 4);
    case.editor.set_message("a.txt saved");
    assert_snapshot!(case.layer(MINIBUFFER));
    let drawn = case.layer(MINIBUFFER);
    let mut icons = busy(Case::new(CODE, None), "opening main.rs", 4).icons();
    icons.editor.set_message("a.txt saved");
    assert_eq!(icons.layer(MINIBUFFER), drawn, "icons change nothing");
}

#[test]
fn the_loader_shows_without_a_message() {
    let mut case = busy(Case::new(CODE, None), "opening main.rs", 1);
    let layer = case.layer(MINIBUFFER);
    assert!(layer.contains("\"opening main.rs\""), "{layer}");
    let color = Theme::default().status_foreground;
    assert_eq!(dots(&mut case, MINIBUFFER, color).len(), 8);
}

#[test]
fn a_prompt_leaves_the_loader_its_spinner_and_seconds() {
    let young = busy(Case::new(CODE, None), "opening main.rs", 1).keys(":");
    let text = |case: &Case| Minibuffer::loader_text(&case.editor, 40);
    assert_eq!(text(&young), Some((String::new(), 0)));
    let mut old = busy(Case::new(CODE, None), "opening main.rs", 4).keys(":");
    assert_eq!(text(&old), Some(("4s".to_owned(), 0)));
    let long = format!("o {}", "d/".repeat(60));
    assert_eq!(old.editor.insert_text(&long, Instant::now()), Ok(true));
    let color = Theme::default().status_foreground;
    let spinner = dots(&mut old, MINIBUFFER, color)
        .iter()
        .map(|dot| dot.x)
        .fold(f32::MAX, f32::min);
    let scene = old.scene(true);
    let clip = scene.layers[MINIBUFFER].text[0].clip;
    assert!(clip.x + clip.width <= spinner, "the prompt ends before it");
}

#[test]
fn a_secret_prompt_shows_the_loader_as_any_other() {
    let mut case = busy(Case::new(CODE, None), "connecting to db", 4);
    case.editor.database_ssh_ask(1, 1, "Password: ".to_owned());
    assert_eq!(
        Minibuffer::loader_text(&case.editor, 40),
        Some(("4s".to_owned(), 0))
    );
    let layer = case.layer(MINIBUFFER);
    assert!(layer.contains("\"4s\""), "{layer}");
}

#[test]
fn a_label_too_long_for_half_the_row_is_cut() {
    let case = busy(Case::new(CODE, None), "opening a_rather_long_name.rs", 4);
    assert_eq!(
        Minibuffer::loader_text(&case.editor, 20),
        Some(("opening a_rathe…  4s".to_owned(), 18))
    );
    assert_eq!(
        Minibuffer::loader_text(&case.editor, 4),
        Some((String::new(), 0)),
        "no room for a label"
    );
    let mut narrow = busy(Case::sized(CODE, None, (60.0, 200.0)), "opening main.rs", 4);
    let color = Theme::default().status_foreground;
    assert_eq!(
        dots(&mut narrow, MINIBUFFER, color).len(),
        8,
        "spinner alone"
    );
    let mut tiny = busy(Case::sized(CODE, None, (30.0, 200.0)), "opening main.rs", 4);
    assert_eq!(dots(&mut tiny, MINIBUFFER, color), []);
}

#[test]
fn a_picker_without_rows_says_it_loads() {
    let start = Instant::now();
    let mut case = Case::new(CODE, None).with_picker();
    case.editor.set_working_dir("/w".into());
    assert!(
        case.editor
            .run("file_picker", querion_editor::Invocation::new(start))
            .is_ok()
    );
    case.editor.tick_activities(start);
    assert!(!case.layer(3).contains("loading…"), "not yet");
    case.editor
        .tick_activities(start + Duration::from_millis(300));
    let layer = case.layer(3);
    assert!(layer.contains("\"loading…\""), "{layer}");
    let color = Theme::default().status_foreground;
    assert_eq!(dots(&mut case, 3, color).len(), 8);
}

#[test]
fn a_restored_view_names_the_file_it_waits_for() {
    use querion_editor::{
        SavedDocks, SavedLayout, SavedSelection, SavedView, SavedWindow, Workspace,
    };
    let start = Instant::now();
    let mut case = Case::new("", None);
    let view = SavedView {
        path: "/w/src/main.rs".into(),
        selection: SavedSelection::from(&Selection::single(0, 1)),
        top: 0,
        jumps: Vec::new(),
        jump_position: 0,
    };
    case.editor.restore_session(Workspace {
        version: querion_editor::SESSION_VERSION,
        windows: vec![SavedWindow {
            layout: SavedLayout::View(view),
            focused: 0,
            docks: SavedDocks::default(),
            focus_panel: None,
        }],
        active: 0,
        marks: querion_editor::Dropped,
    });
    case.resize();
    let status = |case: &Case| StatusBar::texts(&case.editor, case.editor.focused(), false).0;
    assert_eq!(status(&case), "NOR  main.rs");
    case.editor.tick_activities(start);
    assert!(!case.layer(1).contains("opening main.rs"));
    case.editor
        .tick_activities(start + Duration::from_millis(300));
    let layer = case.layer(1);
    assert!(layer.contains("\"opening main.rs…\""), "{layer}");
    case.editor
        .restore_failed(std::path::Path::new("/w/src/main.rs"));
    case.editor
        .tick_activities(start + Duration::from_millis(301));
    assert!(!case.layer(1).contains("opening main.rs"));
}

mod grid {
    use insta::assert_snapshot;
    use querion_db_protocol::{Cell, Class, Column, Origin};
    use querion_db_protocol::{FromHelper, RunId, SessionId};
    use querion_editor::Axis;
    use querion_ui::Hit;

    use super::common::Case;

    fn text(value: &str) -> Cell {
        Cell::text(value.as_bytes())
    }

    fn columns() -> Vec<Column> {
        let key = Origin {
            schema: "main".to_owned(),
            table: "t".to_owned(),
            column: "id".to_owned(),
            key: true,
            key_size: 1,
        };
        vec![
            Column::new("id", "", Class::Number, Some(key)),
            Column::new("name", "", Class::Text, None),
            Column::new("note", "", Class::Text, None),
        ]
    }

    fn rows(count: usize) -> Vec<Vec<Cell>> {
        (0..count)
            .map(|n| {
                let (name, note) = match n % 3 {
                    0 => (format!("name {n}"), Cell::Null),
                    1 => (format!("name {n}"), text("NULL")),
                    _ => ("日本 x".to_owned(), text("text")),
                };
                vec![text(&n.to_string()), text(&name), note]
            })
            .collect()
    }

    fn case(count: usize) -> Case {
        Case::sized("", None, (480.0, 200.0)).grid(columns(), rows(count))
    }

    #[test]
    fn a_colored_connection_s_grid_is_tinted_under_its_rows_and_header() {
        let mut case = Case::sized("", None, (480.0, 200.0));
        case.editor.set_databases(super::red_shop());
        let mut case = case.keys("space q c ret");
        case.editor.take_requests();
        case.editor.database_message(FromHelper::Opened {
            session: SessionId(1),
            server: "PostgreSQL 17".to_owned(),
        });
        let mut case = case.keys("space q i");
        case.type_text("select * from t");
        let mut case = case.keys("ret");
        case.editor.take_requests();
        let run = RunId(1);
        case.editor.database_message(FromHelper::Columns {
            run,
            columns: columns(),
        });
        case.editor.database_message(FromHelper::Rows {
            run,
            rows: rows(3),
            more: false,
        });
        case.resize();
        let view = case.editor.focused();
        assert!(case.editor.grid_of_view(view).is_some());
        let scene = case.scene(true);
        let area = case.text_area(view);
        let layer = scene
            .layers
            .iter()
            .find(|layer| {
                layer
                    .base
                    .quads
                    .iter()
                    .any(|quad| quad.color == super::RED_TINT)
            })
            .unwrap_or_else(|| panic!("no tint"));
        let base: Vec<_> = layer
            .base
            .quads
            .iter()
            .filter(|quad| quad.color == super::RED_TINT)
            .collect();
        assert_eq!(base.len(), 1);
        assert_eq!(base[0].rect, area);
        let header: Vec<_> = layer
            .under
            .iter()
            .filter(|quad| quad.color == super::RED_TINT)
            .collect();
        assert_eq!(header.len(), 2);
        assert!(header[0].rect.y + header[0].rect.height <= area.y);
        let gutter = header[1].rect;
        assert_eq!(gutter.x + gutter.width, area.x);
        assert_eq!((gutter.y, gutter.height), (area.y, area.height));
        let tint_at = layer
            .under
            .iter()
            .rposition(|quad| quad.color == super::RED_TINT)
            .unwrap_or_else(|| panic!("no gutter tint"));
        let fill_at = layer
            .under
            .iter()
            .position(|quad| quad.rect == gutter && quad.color != super::RED_TINT)
            .unwrap_or_else(|| panic!("no gutter fill"));
        assert!(fill_at < tint_at);
    }

    #[test]
    fn the_header_names_the_columns_over_the_rows() {
        let mut case = case(3);
        assert_snapshot!(case.snapshot(true));
    }

    #[test]
    fn the_header_stays_as_the_rows_scroll_down_and_moves_sideways() {
        let mut case = case(40).keys("g e");
        let down = case.snapshot(true);
        assert!(
            down.contains("at 58.40 2.00 clip 58.40 0.00 42.00 24.00 #bcbec4ff\n    0 \"* id\""),
            "{down}"
        );
        let mut case = Case::sized("", None, (160.0, 200.0))
            .grid(columns(), rows(3))
            .keys("tab tab");
        assert_snapshot!(case.snapshot(true));
    }

    #[test]
    fn an_unfocused_split_dims_every_name() {
        let mut case = case(3);
        case.editor
            .split_view(Axis::Vertical)
            .unwrap_or_else(|err| panic!("{err}"));
        case.resize();
        let mut case = case.keys("C-w h");
        assert_snapshot!(case.snapshot(true));
    }

    #[test]
    fn a_click_past_wide_chars_lands_in_its_cell() {
        let mut case = case(3);
        case.scene(true);
        let view = case.editor.focused();
        let area = case.text_area(view);
        let grid = case
            .editor
            .grid_of_view(view)
            .map(|grid| grid.widths().to_vec());
        assert_eq!(grid, Some(vec![4, 6, 4]));
        let y = area.y + 2.0 * 20.0 + 10.0;
        let x = area.x + 8.4 * 16.5;
        let Hit::Text { pos, .. } = case.hit((x, y)) else {
            panic!("no text at {x} {y}");
        };
        let text = case.editor.focused_document().text().slice(..);
        let line = text.char_to_line(pos);
        let at = pos - text.line_to_char(line);
        let column = case
            .editor
            .grid_of_view(view)
            .and_then(|grid| grid.column_at(line, at));
        assert_eq!((line, column), (2, Some(2)));
    }
}

#[test]
fn the_database_panel_draws_the_schema_tree_with_icons() {
    use querion_db_protocol::{ColumnInfo, Constraints, EntryKind, FromHelper, SchemaEntry};
    let mut case = Case::sized(CODE, Some("main.rs"), (640.0, 240.0));
    let databases = querion_config::Databases::parse(
        "[connections.notes]\nengine = \"sqlite\"\npath = \"/data/notes.db\"\n",
        std::path::Path::new("/c"),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    case.editor.set_databases(databases);
    let mut case = case.with_docks().icons().keys("space q t l j l");
    let run = case
        .editor
        .take_requests()
        .iter()
        .find_map(|request| match request {
            querion_editor::Request::DatabaseSchema { run, .. } => Some(*run),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no read"));
    case.editor.database_message(FromHelper::Schema {
        run,
        entries: vec![SchemaEntry {
            name: "notes".to_owned(),
            kind: EntryKind::Table {
                detail: String::new(),
            },
        }],
        more: 0,
    });
    let mut case = case.keys("j l j l");
    let run = case
        .editor
        .take_requests()
        .iter()
        .find_map(|request| match request {
            querion_editor::Request::DatabaseSchema { run, .. } => Some(*run),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no read"));
    let column = |name: &str, type_name: &str, primary: bool| SchemaEntry {
        name: name.to_owned(),
        kind: EntryKind::Column(ColumnInfo {
            type_name: type_name.to_owned(),
            default: None,
            generated: false,
            constraints: Constraints {
                not_null: primary,
                primary,
                foreign: false,
            },
        }),
    };
    case.editor.database_message(FromHelper::Schema {
        run,
        entries: vec![column("id", "INTEGER", true), column("body", "TEXT", false)],
        more: 0,
    });
    assert_snapshot!(case.snapshot(true));
}

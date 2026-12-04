mod common;

use std::collections::BTreeMap;
use std::fmt::Write;

use common::{Case, TEXT_MARKS};
use std::time::{Duration, Instant};

use insta::assert_snapshot;
use querion_config::Color;
use querion_core::{Range, Rope, Selection};
use querion_editor::{
    ActivityId, Affinity, Block, Diagnostic, Encoding, FileText, Hunk, HunkKind, Inlay,
    InlayContent, Mode, RANK_CAP, ReadOnly, Request, Role, RoleSpan, Severity, Stage, VirtualRow,
};
use querion_render::Rgba;
use querion_ui::{
    HostState, LineNumbers, Minibuffer, Options, StatusBar, SyntaxStyle, TabBarMode, Theme,
};

const CODE: &str = "fn main() {\n    body();\n}\n";

#[test]
fn empty_scratch() {
    assert_snapshot!(Case::new("", None).snapshot(true));
}

#[test]
fn highlighted_rust_under_a_selection() {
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
    let mut case = Case::themed(CODE, Some("main.rs"), common::SIZE, theme)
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
    let mut case = Case::themed(CODE, Some("main.rs"), common::SIZE, theme).parsed();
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
    assert_eq!(case.caret(), Some("104.40 24.00 8.40 20.00".to_owned()));
}

#[test]
fn caret_is_the_bar_in_insert_mode() {
    let mut case = Case::new(CODE, None)
        .mode(Mode::Insert)
        .select(Selection::point(11));
    assert_eq!(case.caret(), Some("163.20 4.00 2.00 20.00".to_owned()));
}

#[test]
fn caret_at_the_end_is_one_cell() {
    let mut case = Case::new(CODE, None).select(Selection::point(26));
    assert_eq!(case.caret(), Some("70.80 64.00 8.40 20.00".to_owned()));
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
fn the_commit_message_shows_as_commit_in_the_status_bar() {
    let mut case = Case::file(FileText::new(Rope::from_str("a")), "/w/a.txt");
    assert_eq!(
        case.editor.run(
            "git_commit",
            querion_editor::Invocation::new(Instant::now())
        ),
        Ok(())
    );
    let seq = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitCommitMessage { seq, .. } => Some(seq),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no message asked for"));
    let path = std::path::PathBuf::from("/w/.git/COMMIT_EDITMSG");
    let ready = querion_editor::CommitMessage::Ready {
        repo: querion_editor::Repo {
            root: "/w".into(),
            git_dir: "/w/.git".into(),
            common_dir: "/w/.git".into(),
        },
        path: path.clone(),
        comment: "#".to_owned(),
    };
    assert!(case.editor.git_commit_message(seq, Ok(ready)));
    case.editor.open_file(
        path,
        FileText::new(Rope::from_str("\n")),
        querion_editor::Place::Focused,
    );
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).0,
        "NOR  commit"
    );
}

/// A case with `/w/a.txt` focused, in the repository at
/// `/w` with `head`, if any.
fn in_repository(head: Option<querion_editor::GitHead>) -> Case {
    let mut case = Case::new("", None);
    let path = std::path::PathBuf::from("/w/a.txt");
    let doc = case.editor.open_file(
        path.clone(),
        FileText::new(Rope::from_str("a\n")),
        querion_editor::Place::Focused,
    );
    case.editor.take_requests();
    if let Some(head) = head {
        let repo = querion_editor::Repo {
            root: "/w".into(),
            git_dir: "/w/.git".into(),
            common_dir: "/w/.git".into(),
        };
        assert!(case.editor.set_git_repo(doc, &path, Some(repo)));
        assert!(case.editor.set_git_head(doc, 1, Some(head)));
    }
    case
}

#[test]
fn status_bar_shows_the_branch_after_the_file() {
    let mut case = in_repository(Some(querion_editor::GitHead::Branch("feature/x".into())));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_branch_detached_unborn_and_none() {
    let left = |head| {
        let case = in_repository(head);
        StatusBar::texts(&case.editor, case.editor.focused(), false).0
    };
    assert_eq!(
        left(Some(querion_editor::GitHead::Branch("main".into()))),
        "NOR  a.txt  main"
    );
    assert_eq!(
        left(Some(querion_editor::GitHead::Detached("1a2b3c4".into()))),
        "NOR  a.txt  (1a2b3c4)"
    );
    assert_eq!(
        left(Some(querion_editor::GitHead::Unborn("main".into()))),
        "NOR  a.txt  (no commits)"
    );
    assert_eq!(left(None), "NOR  a.txt");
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
fn status_bar_names_the_project_after_the_mode() {
    let mut case = Case::new(CODE, Some("main.rs"));
    case.editor
        .set_directories("/p/querion".into(), "/p/querion".into());
    assert_eq!(
        StatusBar::texts(&case.editor, case.editor.focused(), false).0,
        "NOR  querion  main.rs"
    );
}

#[test]
fn status_bar_names_no_project_for_no_root_or_the_home_directory() {
    let mut case = Case::new(CODE, Some("main.rs"));
    let left = |case: &Case| StatusBar::texts(&case.editor, case.editor.focused(), false).0;
    assert_eq!(left(&case), "NOR  main.rs");
    case.editor.set_home(Some("/home/u".into()));
    case.editor
        .set_directories("/home/u".into(), "/home/u".into());
    assert_eq!(left(&case), "NOR  main.rs");
}

#[test]
fn status_bar_of_an_unfocused_view_names_no_project() {
    let mut case = split(Case::new(CODE, Some("main.rs")), "C-w v");
    case.editor
        .set_directories("/p/querion".into(), "/p/querion".into());
    let focused = case.editor.focused();
    let other = case
        .editor
        .views()
        .map(|(id, _)| id)
        .find(|&id| id != focused)
        .unwrap_or_else(|| panic!("no second view"));
    assert_eq!(
        StatusBar::texts(&case.editor, focused, false).0,
        "NOR  querion  main.rs"
    );
    assert_eq!(StatusBar::texts(&case.editor, other, false).0, "main.rs");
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
    assert_eq!(case.caret(), Some("70.80 4.00 8.40 20.00".to_owned()));
}

#[test]
fn minibuffer_numbers_linked_windows() {
    let mut case = Case::new(CODE, None);
    assert_eq!(Minibuffer::indicator(&case.editor, true), None);
    let second = case.editor.new_window();
    assert_eq!(
        Minibuffer::indicator(&case.editor, true),
        Some("\u{eb23} 1/2".to_owned())
    );
    assert_eq!(
        Minibuffer::indicator(&case.editor, false),
        Some("[1/2]".to_owned())
    );
    assert_eq!(case.editor.show_window(second), Ok(()));
    assert_eq!(
        Minibuffer::indicator(&case.editor, true),
        Some("\u{eb23} 2/2".to_owned())
    );
}

#[test]
fn a_long_message_is_cut_before_the_window_number() {
    let mut case = Case::new(CODE, None);
    case.editor.new_window();
    case.editor.set_message("m".repeat(200));
    assert_snapshot!(case.snapshot(true));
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
    assert!(
        case.editor
            .run("git_push", querion_editor::Invocation::new(Instant::now()))
            .is_ok()
    );
    let job = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitSync { job, .. } => Some(job),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no sync"));
    case.editor
        .git_sync_ask(job, 1, "Password for 'h': ".to_owned());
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
        docs: None,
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
    let text = format!("{}\n{}\nshort\n", "x".repeat(30), "y".repeat(29));
    let items = vec![
        diagnostic(2, 3, Severity::Error, "no room"),
        diagnostic(33, 34, Severity::Error, "just room"),
        diagnostic(62, 63, Severity::Error, "rows"),
    ];
    let case = Case::new(&text, Some("a.rs")).select(Selection::single(65, 65));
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
fn the_gutter_is_the_same_with_or_without_a_server() {
    let mut served = Case::served(CODE, "/w/main.rs");
    let mut plain = Case::new(CODE, Some("/w/main.rs"));
    assert_eq!(served.viewports(), plain.viewports());
    assert_eq!(served.snapshot(true), plain.snapshot(true));
}

#[test]
fn gutter_signs_take_the_most_severe_color() {
    let items = vec![
        diagnostic(3, 7, Severity::Hint, "unused"),
        diagnostic(8, 9, Severity::Error, "expected type"),
        diagnostic(16, 20, Severity::Warning, "dead code"),
        diagnostic(26, 26, Severity::Info, "end"),
    ];
    let mut case =
        with_diagnostics(Case::served(CODE, "/w/main.rs"), items).select(Selection::single(26, 26));
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn underlines_follow_a_range_over_lines_and_a_lone_break() {
    let items = vec![
        diagnostic(8, 18, Severity::Error, "spans lines"),
        diagnostic(11, 12, Severity::Warning, "on the break"),
        diagnostic(2, 2, Severity::Hint, "empty"),
    ];
    let mut case = with_diagnostics(Case::served(CODE, "/w/main.rs"), items);
    assert_snapshot!(case.snapshot(false));
}

#[test]
#[allow(clippy::cast_precision_loss)]
fn diagnostic_underlines_are_dashed_per_cell() {
    let items = vec![
        diagnostic(16, 20, Severity::Error, "four cells"),
        diagnostic(2, 2, Severity::Hint, "empty"),
    ];
    let mut case = with_diagnostics(Case::served(CODE, "/w/main.rs"), items);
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
    let text_x = 70.8;
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let errors = under(theme.error);
    assert_eq!(errors.len(), 4, "{errors:?}");
    for (k, rect) in errors.iter().enumerate() {
        let left = text_x + (4 + k) as f32 * cell;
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
fn diagnostics_without_a_server_still_show() {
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
    let mut case =
        with_diagnostics(Case::served(CODE, "/w/main.rs"), items).select(Selection::single(16, 17));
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
        Case::served(CODE, "/w/main.rs"),
        vec![diagnostic(5, 6, Severity::Hint, "h")],
    );
    assert_eq!(
        StatusBar::texts(&hints.editor, hints.editor.focused(), false).1,
        "1:1  rust  UTF-8  LF"
    );
    let warnings = with_diagnostics(
        Case::served(CODE, "/w/main.rs"),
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
    assert_eq!(case.viewports().1, Some((0, None)));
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
    let mut case = Case::sized(CODE, None, (1000.0, 200.0));
    case.editor.set_picker_preview(false);
    let mut case = command_palette(case, MANY_KEYS, "search_sel");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn the_palette_previews_the_doc_and_keys() {
    let case = Case::sized(CODE, None, (1000.0, 300.0));
    let mut case = command_palette(case, MANY_KEYS, "search_selection_d");
    assert_snapshot!(case.layer(3));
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
fn jump_rows_show_the_place_and_the_line() {
    let case = Case::new(&numbered(30), Some("notes.txt")).keys("g e g g");
    let mut case = case.with_picker().keys("space j");
    assert_snapshot!(case.layer(3));
}

#[test]
fn a_wide_picker_previews_the_rust_document_beside_the_list() {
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
        ]),
        ..Theme::default()
    };
    let case = Case::themed(CODE, Some("/tmp/main.rs"), (1000.0, 300.0), theme).parsed();
    let mut case = case.keys("j").with_picker().keys("space b");
    assert_eq!(case.viewports().1, Some((8, Some(7))));
    assert_snapshot!(case.layer(3));
}

#[test]
fn a_narrow_box_leaves_the_preview_out() {
    let mut case = Case::new(CODE, Some("/tmp/main.rs"))
        .with_picker()
        .keys("space b");
    assert_eq!(case.viewports().1, Some((4, None)));
    let layer = case.layer(3);
    assert!(!layer.contains("main.rs:1"), "{layer}");
}

#[test]
fn hints_off_give_the_row_to_the_list() {
    let options = Options {
        picker_hints: false,
        ..TEXT_MARKS
    };
    let case = Case::new(CODE, Some("/tmp/main.rs")).options(options);
    let mut case = case.with_picker().keys("space b");
    assert_eq!(case.viewports().1, Some((5, None)));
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
    let case = Case::served("fn a() {}\n", "a.rs");
    let mut case = split(case, "C-w v C-w s");
    let viewports = case.viewports().0;
    let views = case.editor.layout().leaves();
    let sizes: Vec<_> = viewports
        .iter()
        .map(|viewport| (viewport.view, viewport.rows, viewport.columns))
        .collect();
    assert_eq!(
        sizes,
        [(views[0], 7, 15), (views[1], 3, 15), (views[2], 3, 15)]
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
    assert_eq!(case.caret().as_deref(), Some("305.40 24.00 8.40 20.00"));
    let mut case = split(case, "C-w h");
    assert_eq!(case.caret().as_deref(), Some("104.40 24.00 8.40 20.00"));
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
    breadcrumbs: querion_ui::BreadcrumbsMode::Off,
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
    assert_eq!(case.viewports().0[0].columns, 43);
    assert_snapshot!(case.snapshot(true));
}

fn hunk(current: std::ops::Range<usize>, kind: HunkKind, stage: Stage) -> Hunk {
    let base = match kind {
        HunkKind::Added => 0..0,
        HunkKind::Changed | HunkKind::Deleted => 0..1,
    };
    Hunk {
        base,
        current,
        kind,
        stage,
        words: None,
    }
}

#[test]
fn diff_marks_by_kind_and_stage_in_their_column() {
    let hunks = vec![
        hunk(0..0, HunkKind::Deleted, Stage::Staged),
        hunk(1..3, HunkKind::Added, Stage::Unstaged),
        hunk(4..5, HunkKind::Changed, Stage::Partly),
        hunk(6..6, HunkKind::Deleted, Stage::Unstaged),
        hunk(7..9, HunkKind::Changed, Stage::Staged),
        hunk(10..10, HunkKind::Deleted, Stage::Partly),
    ];
    let mut case = Case::sized(&numbered(10), Some("notes.txt"), (400.0, 300.0)).hunks(hunks);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn diff_marks_follow_the_sign_cell_with_numbers_off() {
    let options = Options {
        line_numbers: LineNumbers::Off,
        ..TEXT_MARKS
    };
    let hunks = vec![hunk(1..2, HunkKind::Added, Stage::Unstaged)];
    let mut case = Case::new(CODE, Some("main.rs"))
        .options(options)
        .hunks(hunks);
    assert_eq!(case.viewports().0[0].columns, 43);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn diff_marks_of_a_scrolled_view_are_cut_at_its_edges() {
    let hunks = vec![
        hunk(5..14, HunkKind::Changed, Stage::Staged),
        hunk(15..16, HunkKind::Added, Stage::Unstaged),
        hunk(18..40, HunkKind::Added, Stage::Unstaged),
    ];
    let mut case = long(40, 15, TEXT_MARKS).hunks(hunks);
    assert_eq!(case.editor.focused_view().top(), 12);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn marks_show_in_the_sign_cell_under_diagnostics() {
    let case = Case::new(CODE, Some("main.rs")).keys("M Z M b j M a j M c");
    let items = vec![diagnostic(12, 14, Severity::Warning, "w")];
    let mut case = with_diagnostics(case, items);
    assert_snapshot!(case.snapshot(false));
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
    let mut case = Case::dashboard((400.0, 200.0), &PROJECTS).line_height(28.0);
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

const PROJECTS: [&str; 3] = ["/home/u/code/querion", "/srv/www", "/home/u"];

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
fn dashboard_with_logo_menu_and_projects() {
    let Some(logo) = logo() else {
        println!("skipped: no GPU adapter");
        return;
    };
    let mut case = Case::dashboard((800.0, 640.0), &PROJECTS).logo(Some(logo));
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn dashboard_keeps_the_logo_space_until_the_image_is_there() {
    let mut case = Case::dashboard((800.0, 640.0), &PROJECTS);
    let scene = case.scene(true);
    assert_eq!(scene.layers[2].images, []);
    let version = scene.layers[2].text[0].origin.1;
    assert!(version >= 9.0 * 20.0, "{version}");
}

#[test]
fn dashboard_asks_for_the_logo_in_its_physical_pixels() {
    let mut case = Case::dashboard((800.0, 640.0), &PROJECTS).logo_source((1228, 1281));
    assert_eq!(case.logo_size(), Some((192, 200)));
    let mut case = Case::dashboard((800.0, 640.0), &PROJECTS)
        .scaled(1.5)
        .logo_source((1228, 1281));
    assert_eq!(case.logo_size(), Some((288, 300)));
    let mut case = Case::dashboard((400.0, 200.0), &PROJECTS).logo_source((1228, 1281));
    assert_eq!(case.logo_size(), None);
}

#[test]
fn dashboard_in_a_short_window_drops_the_logo_and_cuts_projects() {
    let mut case = Case::dashboard((400.0, 200.0), &PROJECTS);
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn dashboard_without_projects_has_no_heading() {
    let mut case = Case::dashboard((400.0, 300.0), &[]);
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn dashboard_in_a_narrow_window_cuts_long_paths() {
    let mut case = Case::dashboard(
        (200.0, 300.0),
        &["/srv/projects/a/very/long/path/to/a/project", "/tmp"],
    )
    .keys("j j j j j j");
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
    let mut case = with_diagnostics(Case::served(CODE, "/w/main.rs").icons(), items)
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

#[test]
fn dashboard_projects_after_the_folder_icon() {
    let mut case = Case::dashboard((400.0, 300.0), &PROJECTS).icons();
    assert_snapshot!(versionless(&mut case));
}

fn branch(name: &str) -> querion_editor::GitHead {
    querion_editor::GitHead::Branch(name.to_owned())
}

/// The text of the dashboard's project line, the one after the version.
fn project_line(case: &mut Case) -> String {
    let dump = versionless(case);
    let mut lines = dump
        .lines()
        .skip_while(|line| !line.contains("\"Querion <version>\""));
    lines.next();
    lines.nth(1).unwrap_or_default().trim().to_owned()
}

#[test]
fn dashboard_names_the_project_and_its_branch() {
    let mut case =
        Case::dashboard((400.0, 340.0), &PROJECTS).project("/w/querion", Some(branch("main")));
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn dashboard_project_after_the_folder_and_branch_icons() {
    let mut case = Case::dashboard((400.0, 340.0), &PROJECTS)
        .icons()
        .project("/home/u/code/x", Some(branch("main")));
    assert_snapshot!(versionless(&mut case));
}

#[test]
fn dashboard_project_line_sits_under_the_version() {
    let mut case =
        Case::dashboard((400.0, 300.0), &PROJECTS).project("/w/querion", Some(branch("main")));
    let scene = case.scene(true);
    let text = &scene.layers[2].text;
    let version = text[0].origin.1;
    assert_eq!(text[1].origin.1, version + 20.0);
    assert_eq!(text[2].origin.1, version + 60.0);
    assert_eq!(text[1].lines.len(), 1);
}

#[test]
fn dashboard_project_outside_a_repository_has_no_branch() {
    let mut case = Case::dashboard((400.0, 300.0), &PROJECTS).project("/w/plain", None);
    assert_eq!(project_line(&mut case), "1 \"/w/plain\"");
}

#[test]
fn dashboard_in_a_narrow_window_drops_the_branch_then_cuts_the_path() {
    let mut fits = Case::dashboard((200.0, 300.0), &PROJECTS)
        .project("/srv/projects/a", Some(branch("feature/x")));
    assert_eq!(project_line(&mut fits), "1 \"/srv/projects/a\"");
    let mut cut = Case::dashboard((200.0, 300.0), &PROJECTS)
        .project("/srv/projects/a/very/long/path", Some(branch("main")));
    assert_eq!(project_line(&mut cut), "1 \"…cts/a/very/long/path\"");
}

/// The explorer opened on `dir` as the project root, its listing
/// answered with `names` (a `/` after a directory's).
fn explorer(case: Case, dir: &str, names: &[&str]) -> Case {
    let mut case = case.with_picker();
    case.editor.set_home(Some("/home/u".into()));
    case.editor.set_directories(dir.into(), dir.into());
    case.editor
        .run(
            "file_explorer",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    list_dir(case, names)
}

/// The newest listing the explorer asked for answered with `names`.
fn list_dir(mut case: Case, names: &[&str]) -> Case {
    let asked = case
        .editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::ListDir {
                explorer,
                generation,
                ..
            } => Some((explorer, generation)),
            _ => None,
        })
        .next_back();
    let Some((id, generation)) = asked else {
        panic!("no ListDir");
    };
    let entries = names
        .iter()
        .map(|name| {
            let (name, kind) = match name.strip_suffix('/') {
                Some(name) => (name, querion_editor::EntryKind::Dir),
                None => (*name, querion_editor::EntryKind::File),
            };
            querion_editor::DirEntry {
                name: name.to_owned(),
                kind,
                link: (name == "link").then(|| "../target".to_owned()),
            }
        })
        .collect();
    assert!(case.editor.explorer_listed(id, generation, entries, true));
    case
}

const ENTRIES: [&str; 5] = ["crates/", "docs/", "Cargo.toml", "link", "README.md"];

#[test]
fn the_explorer_lists_directories_first_under_its_path_bar() {
    let mut case = explorer(Case::new(CODE, None), "/home/u/code/querion", &ENTRIES).keys("j");
    assert_snapshot!(case.layer(3));
    assert_eq!(
        case.hit((200.0, 75.0)),
        querion_ui::Hit::Explorer { row: Some(1) }
    );
    assert_eq!(
        case.hit((200.0, 35.0)),
        querion_ui::Hit::Explorer { row: None }
    );
}

#[test]
fn the_explorer_filter_row_shows_under_the_path_bar() {
    let case = explorer(Case::new(CODE, None), "/home/u/code/querion", &ENTRIES).keys("/");
    let mut case = rank_query(case, "rs");
    assert!(case.caret().is_some());
    assert_snapshot!(case.layer(3));
}

#[test]
fn the_explorer_deep_search_counts_every_file_below() {
    let mut case = explorer(Case::new(CODE, None), "/w", &ENTRIES).keys("tab");
    let picker = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::ListFiles { picker, .. } => Some(picker),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no ListFiles"));
    let labels = ["crates/a.rs", "docs/b.md"].map(str::to_owned).to_vec();
    assert!(case.editor.picker_items(picker, labels, true));
    let layer = case.layer(3);
    assert!(layer.contains("deep · 2/2"), "{layer}");
    assert_snapshot!(layer);
}

#[test]
fn the_explorer_previews_the_selected_directory() {
    let mut case = explorer(
        Case::sized(CODE, None, (1000.0, 300.0)),
        "/w",
        &["src/", "a.rs"],
    );
    case.scene(true);
    let asked = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::PreviewDir {
                picker,
                generation,
                path,
                ..
            } => Some((picker, generation, path)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no PreviewDir"));
    let listing = querion_editor::PreviewFile::Listing("lib.rs\nmain.rs\n".to_owned());
    assert!(
        case.editor
            .preview_result(asked.0, asked.1, asked.2, listing)
    );
    assert_snapshot!(case.layer(3));
}

#[test]
fn the_explorer_says_when_a_directory_is_empty_or_unreadable() {
    let mut case = explorer(Case::new(CODE, None), "/w", &[]);
    let layer = case.layer(3);
    assert!(layer.contains("empty"), "{layer}");
    let mut case = case.keys("_");
    let (id, generation) = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::ListDir {
                explorer,
                generation,
                ..
            } => Some((explorer, generation)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no ListDir"));
    assert!(
        case.editor
            .explorer_list_failed(id, generation, "Permission denied")
    );
    assert_snapshot!(case.layer(3));
}

#[test]
fn the_explorer_path_bar_is_cut_from_the_left() {
    let dir = "/home/u/projects/a-long-directory-name/with/many/nested/levels/inside";
    let mut case = explorer(Case::sized(CODE, None, (300.0, 200.0)), dir, &["x"]);
    let layer = case.layer(3);
    assert!(layer.contains("…"), "{layer}");
    assert!(layer.contains("inside"), "{layer}");
    assert_snapshot!(layer);
}

#[test]
fn the_explorer_lists_its_keys_on_question_mark() {
    let mut case = explorer(Case::new(CODE, None), "/w", &ENTRIES).keys("?");
    let layer = case.layer(3);
    assert!(layer.contains("next / previous row"), "{layer}");
    assert!(!layer.contains("Cargo.toml"), "{layer}");
}

#[test]
fn the_explorer_names_a_new_entry_in_a_row_under_the_selection() {
    let mut case = explorer(Case::new(CODE, None), "/w", &ENTRIES).keys("j a n e w");
    let caret = case.caret();
    assert!(caret.is_some());
    assert_snapshot!(case.layer(3));
}

#[test]
fn the_explorer_draws_a_name_in_use_in_the_error_color() {
    let mut case = explorer(Case::new(CODE, None), "/w", &ENTRIES).keys("j j R C-u d o c s");
    assert_eq!(case.editor.message(), Some("docs already exists"));
    let layer = case.layer(3);
    assert!(layer.contains("#f75464ff"), "{layer}");
    assert_snapshot!(layer);
}

#[test]
fn the_explorer_marks_rows_and_counts_what_is_taken() {
    let mut case = explorer(Case::new(CODE, None), "/w", &ENTRIES).keys("j space space y space");
    let layer = case.layer(3);
    assert!(layer.contains("2 to copy · 3 marked · "), "{layer}");
    assert_snapshot!(layer);
}

#[test]
fn the_explorer_asks_before_trashing_in_the_hint_row() {
    let mut case = explorer(Case::new(CODE, None), "/w", &ENTRIES).keys("j d");
    let layer = case.layer(3);
    assert!(layer.contains("y / n"), "{layer}");
    assert_snapshot!(layer);
}

fn problems(case: &mut Case) {
    let doc = case.editor.focused_view().document();
    let diagnostic = |start, end, severity, message: &str| Diagnostic {
        start,
        end,
        severity,
        message: message.to_owned(),
        source: Some("rustc".to_owned()),
        code: Some("E0425".to_owned()),
        docs: None,
        server: 0,
    };
    case.editor.set_inline_diagnostics_shown(false);
    case.editor
        .set_diagnostics(
            doc,
            vec![
                diagnostic(3, 7, Severity::Warning, "function `main` is never used"),
                diagnostic(
                    16,
                    20,
                    Severity::Error,
                    "cannot find function `body` in this scope",
                ),
            ],
        )
        .unwrap_or_else(|err| panic!("{err}"));
    case.editor.settle_panels();
}

fn left_problems() -> Case {
    let mut case = Case::sized(CODE, Some("main.rs"), (640.0, 240.0));
    case.editor
        .set_panel_settings(querion_editor::PanelSettings {
            problems: querion_editor::DockSide::Left,
            database: querion_editor::DockSide::Bottom,
            ..querion_editor::PanelSettings::default()
        });
    problems(&mut case);
    case.with_docks()
}

#[test]
fn a_left_dock_shows_problems_grouped_by_file() {
    let mut case = left_problems().keys("space [ j");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn an_unfocused_dock_draws_its_selection_as_the_current_line() {
    let mut case = left_problems().keys("space [ esc");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn the_bottom_dock_has_a_tab_per_panel() {
    let mut case = Case::sized(CODE, Some("main.rs"), (640.0, 360.0));
    problems(&mut case);
    let mut case = case.with_docks().keys("space -");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn the_filter_line_takes_the_header_with_a_caret() {
    let mut case = left_problems().keys("space [ / b o d");
    assert_snapshot!(case.snapshot(true));
    assert!(case.caret().is_some());
}

#[test]
fn long_labels_are_cut_and_positions_kept() {
    let mut case = Case::sized(CODE, Some("main.rs"), (420.0, 240.0));
    case.editor
        .set_panel_settings(querion_editor::PanelSettings {
            problems: querion_editor::DockSide::Left,
            database: querion_editor::DockSide::Bottom,
            left_size: 24,
            ..querion_editor::PanelSettings::default()
        });
    problems(&mut case);
    let mut case = case.with_docks().keys("space [");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_narrow_window_hides_the_docks() {
    let mut case = Case::sized(CODE, Some("main.rs"), (240.0, 200.0));
    case.editor
        .set_panel_settings(querion_editor::PanelSettings {
            problems: querion_editor::DockSide::Left,
            database: querion_editor::DockSide::Bottom,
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
            problems: side,
            ..PanelSettings::default()
        });
        problems(&mut case);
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

#[test]
fn a_view_scrolled_into_a_block_with_a_diff_mark_over_it() {
    let mut case = long(30, 0, TEXT_MARKS)
        .hunks(vec![hunk(3..5, HunkKind::Changed, Stage::Unstaged)])
        .blocks(vec![virtual_rows(4, &["x0", "x1", "x2", "x3"], None)]);
    let view = case.editor.focused();
    assert_eq!(case.editor.scroll_view_to(view, 6), Ok(true));
    assert_eq!(case.editor.focused_view().anchor().skip, 2);
    assert_snapshot!(case.snapshot(false));
}

const INLINE_HEAD: &str = "fn main() {\n    let a = one();\n    b();\n    old();\n    c();\n}\n";
const INLINE_TEXT: &str = "fn main() {\n    let a = two();\n    b();\n    c();\n    added();\n}\n";

/// `INLINE_TEXT` in a repository, parsed, with keywords and functions
/// colored.
fn in_git() -> Case {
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
        ]),
        ..Theme::default()
    };
    Case::git(INLINE_TEXT, "/main.rs", theme)
        .options(TEXT_MARKS)
        .parsed()
}

fn inline(index: &str) -> Case {
    in_git().inline(INLINE_HEAD, index)
}

#[test]
fn inline_changes_show_old_rows_new_lines_and_changed_words() {
    let mut case = inline(INLINE_HEAD).parsed();
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn inline_old_rows_are_plain_until_the_head_text_is_parsed() {
    let mut plain = inline(INLINE_HEAD);
    let before = plain.snapshot(false);
    let after = plain.parsed().snapshot(false);
    assert_ne!(before, after);
    assert_snapshot!(before);
}

#[test]
fn inline_changes_of_staged_hunks_are_half_strong() {
    let mut case = inline(INLINE_TEXT).parsed();
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn inline_changes_hidden_again_draw_as_without_them() {
    let mut case = inline(INLINE_HEAD).parsed();
    let hunks = case
        .editor
        .focused_document()
        .git_changes()
        .map_or_default(|changes| changes.hunks.clone());
    let view = case.editor.focused();
    assert_eq!(case.editor.toggle_changes(view), Ok(false));
    let mut never = in_git().hunks(hunks);
    assert_eq!(case.snapshot(false), never.snapshot(false));
}

/// `text` as `/w/a.txt`, opened as `git` cases are.
fn at_w(text: &str) -> Case {
    Case::git(text, "/w/a.txt", Theme::default())
}

/// `case`'s focused document `/w/a.txt` unmerged in the repository at
/// `/w` where `operation` stopped.
fn conflicted(mut case: Case, operation: Option<querion_editor::GitOperation>) -> Case {
    case.editor.take_requests();
    let doc = case.editor.focused_view().document();
    let path = std::path::PathBuf::from("/w/a.txt");
    let repo = querion_editor::Repo {
        root: "/w".into(),
        git_dir: "/w/.git".into(),
        common_dir: "/w/.git".into(),
    };
    assert!(case.editor.set_git_repo(doc, &path, Some(repo)));
    let head = querion_editor::GitHead::Branch("main".into());
    assert!(case.editor.set_git_head(doc, 1, Some(head)));
    let unmerged = Some(std::path::PathBuf::from("a.txt"));
    assert!(case.editor.set_git_merge(doc, 1, operation, unmerged));
    case.resize();
    case
}

const CONFLICT: &str = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature\nb\n";
const CONFLICT_DIFF3: &str =
    "<<<<<<< HEAD\nours\n||||||| base\nold\n=======\ntheirs\n>>>>>>> feature\n";

#[test]
fn a_conflict_shows_its_sides_with_badges_and_a_mark_over_the_hunk() {
    let case = conflicted(at_w(CONFLICT), Some(querion_editor::GitOperation::Merge));
    let mut case = case.hunks(vec![
        hunk(0..1, HunkKind::Added, Stage::Unstaged),
        hunk(1..7, HunkKind::Changed, Stage::Unstaged),
    ]);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_diff3_conflict_shows_its_base() {
    let case = at_w(CONFLICT_DIFF3);
    let mut case = conflicted(case, None);
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn status_bar_shows_the_operation_after_the_branch() {
    let rebase = querion_editor::GitOperation::Rebase { step: Some((2, 5)) };
    let case = conflicted(at_w("a\n"), Some(rebase));
    let id = case.editor.focused();
    assert_eq!(
        StatusBar::texts(&case.editor, id, false).0,
        "NOR  a.txt  main"
    );
    assert_eq!(
        StatusBar::operation(&case.editor, id).as_deref(),
        Some("REBASING 2/5")
    );
    let mut case = case;
    assert_snapshot!(case.snapshot(true));
}

/// `space /` with `query` searched and three matches answered, the last
/// answer `capped`.
fn grep_picker(case: Case, query: &str, capped: bool) -> Case {
    let mut case = case.with_picker().keys("space /");
    let now = Instant::now();
    case.editor
        .insert_text(query, now)
        .unwrap_or_else(|err| panic!("{err}"));
    case.editor.tick(now + std::time::Duration::from_secs(1));
    let (picker, search) = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::Grep { picker, search, .. } => Some((picker, search)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no Grep"));
    let found = |path: &str, line, text: &str, range| querion_editor::GrepMatch {
        path: std::path::PathBuf::from(path),
        line,
        text: text.to_owned(),
        range,
        start: None,
    };
    let matches = vec![
        found("/tmp/src/main.rs", 0, "fn main() { rank(1); }", 12..16),
        found(
            "/tmp/src/rank.rs",
            3,
            "    pub fn rank(x: u8) -> u8 {",
            11..15,
        ),
        found("/tmp/README.md", 9, "Ranks the rows.", 0..4),
    ];
    assert!(case.editor.grep_result(
        picker,
        search,
        querion_editor::GrepAnswer::Matches {
            matches,
            done: true,
            capped,
        }
    ));
    case
}

#[test]
fn grep_rows_mark_the_match_and_the_title_the_options() {
    let mut case = Case::sized(CODE, None, (900.0, 200.0));
    case.editor.set_directories("/tmp".into(), "/tmp".into());
    case.editor.set_picker_preview(false);
    let mut case = grep_picker(case, "rank", false).keys("A-w");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_frozen_grep_titles_its_search_and_a_capped_one_says_so() {
    let mut case = Case::sized(CODE, None, (900.0, 200.0));
    case.editor.set_directories("/tmp".into(), "/tmp".into());
    case.editor.set_picker_preview(false);
    let mut capped = grep_picker(case, "rank", true);
    let count = capped.snapshot(true);
    assert!(count.contains("3+ in 3 files"), "{count}");
    let mut frozen = capped.keys("A-f");
    assert_snapshot!(frozen.snapshot(true));
}

const NESTED: &str = "fn f(x: u8) {\n    if x > 1 {\n        g(|y| {\n            y\n        });\n    } else {\n        h();\n    }\n}\n";

fn block_colors(theme: &Theme) -> Vec<Rgba> {
    theme.code_blocks.to_vec()
}

#[test]
fn nested_rust_blocks_tint_by_depth_with_a_rule_on_the_cursors() {
    let mut case = Case::new(NESTED, Some("main.rs"))
        .code_blocks()
        .parsed()
        .select(Selection::single(70, 71));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn sibling_functions_part_on_the_background() {
    let mut case = Case::new(
        "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n",
        Some("main.rs"),
    )
    .code_blocks()
    .parsed();
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn block_tints_never_overlap_and_lie_between_the_current_line_and_the_selection() {
    let theme = Theme::default();
    let mut case = Case::new(NESTED, Some("main.rs"))
        .code_blocks()
        .parsed()
        .search("y")
        .select(Selection::single(40, 50));
    let scene = case.scene(true);
    let layer = &scene.layers[1];
    assert_eq!(layer.base.color, theme.background);
    let base = &layer.base.quads;
    let tints: Vec<usize> = (0..base.len())
        .filter(|&n| block_colors(&theme).contains(&base[n].color))
        .collect();
    assert_ne!(tints, [] as [usize; 0]);
    for (n, &a) in tints.iter().enumerate() {
        for &b in &tints[n + 1..] {
            let (a, b) = (base[a].rect, base[b].rect);
            let apart = a.x + a.width <= b.x
                || b.x + b.width <= a.x
                || a.y + a.height <= b.y
                || b.y + b.height <= a.y;
            assert!(apart, "{a:?} {b:?}");
        }
    }
    let current = base
        .iter()
        .position(|quad| quad.color == theme.current_line)
        .unwrap_or_else(|| panic!("no current line"));
    assert!(current < tints[0], "current line under the tints");
    assert!(
        !base
            .iter()
            .any(|quad| quad.color == theme.selection || quad.color == theme.search_hit),
        "selection or hit in the base"
    );
    let at = |color: Rgba| layer.under.iter().position(|quad| quad.color == color);
    let selection = at(theme.selection).unwrap_or_else(|| panic!("no selection"));
    let hit = at(theme.search_hit).unwrap_or_else(|| panic!("no hit"));
    assert!(hit < selection);
    let text_left = base[current].rect.x;
    assert!(tints.iter().all(|&n| base[n].rect.x >= text_left - 0.01));
}

#[test]
fn boxes_run_to_the_text_areas_right_edge_whatever_the_window_width() {
    let theme = Theme::default();
    let edges = |width: f32| {
        let mut case = Case::sized(NESTED, Some("main.rs"), (width, 200.0))
            .code_blocks()
            .parsed()
            .select(Selection::single(70, 71));
        let scene = case.scene(true);
        let area = case.text_area(case.editor.focused());
        let right = scene.layers[1]
            .base
            .quads
            .iter()
            .filter(|quad| block_colors(&theme).contains(&quad.color))
            .map(|quad| quad.rect.x + quad.rect.width)
            .fold(0.0, f32::max);
        (area.x + area.width, right)
    };
    for width in [common::SIZE.0, 2000.0, 3000.0] {
        let (area, right) = edges(width);
        assert!(
            right < area && right > area - 20.0,
            "{width}: {right} {area}"
        );
    }
}

#[test]
fn boxes_round_their_corners_onto_the_box_around_them() {
    let theme = Theme::default();
    let mut case = Case::sized(NESTED, Some("main.rs"), (common::SIZE.0, 400.0))
        .code_blocks()
        .parsed()
        .select(Selection::single(70, 71));
    let scene = case.scene(true);
    let corners: Vec<_> = scene.layers[1]
        .base
        .quads
        .iter()
        .filter_map(|quad| quad.corner.map(|corner| (quad.color, corner.outside)))
        .collect();
    assert_ne!(corners, [] as [(Rgba, Rgba); 0]);
    let [one, two, ..] = theme.code_blocks;
    assert!(corners.contains(&(one, Rgba::TRANSPARENT)), "{corners:?}");
    assert!(corners.contains(&(two, one)), "{corners:?}");
}

#[test]
fn boxes_ending_with_the_document_round_their_bottom_corners() {
    let mut case = Case::new(NESTED.trim_end(), Some("main.rs"))
        .code_blocks()
        .parsed()
        .keys("g e");
    let scene = case.scene(true);
    let bottom: Vec<_> = scene.layers[1]
        .base
        .quads
        .iter()
        .filter_map(|quad| quad.corner)
        .filter(|corner| corner.outside == Rgba::TRANSPARENT)
        .map(|corner| corner.at)
        .collect();
    assert!(
        bottom.contains(&querion_render::CornerAt::BottomLeft)
            && bottom.contains(&querion_render::CornerAt::BottomRight),
        "{bottom:?}"
    );
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_wrapped_line_in_a_box_keeps_its_corners() {
    let body = format!("    let x = \"{}\";", "abcdefghi ".repeat(6));
    let text = format!("fn f() {{\n{body}\n}}\n");
    let mut case = Case::new(&text, Some("main.rs"))
        .code_blocks()
        .parsed()
        .wrapped();
    assert_snapshot!(case.snapshot(true));
}

/// The tops of the rows `runs` draw from the runs in `color`.
fn run_rows(scene: &querion_render::Scene, color: Rgba) -> Vec<f32> {
    scene.layers[1]
        .text
        .iter()
        .filter(|run| run.color == color)
        .flat_map(|run| {
            let first = run.origin.1;
            run.lines.clone().scan(first, |y, _| {
                let at = *y;
                *y += 20.0;
                Some(at)
            })
        })
        .collect()
}

#[test]
fn with_gaps_numbers_and_highlights_stay_on_their_rows() {
    let theme = Theme::default();
    let mut case = Case::sized(NESTED, Some("main.rs"), (common::SIZE.0, 300.0))
        .code_blocks()
        .parsed()
        .select(Selection::single(30, 90));
    let scene = case.scene(true);
    let rows = run_rows(&scene, theme.foreground);
    let mut numbers = run_rows(&scene, theme.line_number);
    numbers.extend(run_rows(&scene, theme.line_number_current));
    numbers.sort_by(f32::total_cmp);
    assert_eq!(rows.len(), 10);
    assert_eq!(numbers, rows);
    let steps: Vec<f32> = rows.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(steps.iter().any(|&step| step > 20.0), "{steps:?}");
    let selected: Vec<querion_render::Rect> = scene.layers[1]
        .under
        .iter()
        .filter(|quad| quad.color == theme.selection)
        .map(|quad| quad.rect)
        .collect();
    assert!(selected.len() > 2);
    for rect in selected {
        assert!(
            rows.iter().any(|&y| (y - rect.y).abs() < 0.01) && rect.height <= 20.0,
            "{rect:?} {rows:?}"
        );
    }
}

#[test]
fn only_the_focused_view_rules_its_cursor_block() {
    let theme = Theme::default();
    let mut case = Case::new(NESTED, Some("main.rs"))
        .code_blocks()
        .parsed()
        .select(Selection::single(70, 71))
        .keys("C-w v");
    let scene = case.scene(true);
    let rules: Vec<f32> = scene.layers[1]
        .under
        .iter()
        .filter(|quad| quad.color == theme.code_block_scope)
        .map(|quad| quad.rect.x)
        .collect();
    assert_ne!(rules, [] as [f32; 0]);
    assert!(
        rules.iter().all(|&x| (x - rules[0]).abs() < 0.01),
        "{rules:?}"
    );
}

#[test]
fn a_top_level_blocks_rule_lies_in_the_gutter_left_of_the_text() {
    let theme = Theme::default();
    let mut case = Case::new(NESTED, Some("main.rs"))
        .code_blocks()
        .parsed()
        .select(Selection::single(3, 4));
    let scene = case.scene(true);
    let area = case.text_area(case.editor.focused());
    let rules: Vec<_> = scene.layers[1]
        .under
        .iter()
        .filter(|quad| quad.color == theme.code_block_scope)
        .map(|quad| quad.rect)
        .collect();
    assert_ne!(rules, []);
    assert!(
        rules
            .iter()
            .all(|r| r.x > 0.0 && r.x + r.width <= area.x - 1.0 + 0.01),
        "{rules:?} {area:?}"
    );
}

#[test]
fn nothing_is_tinted_with_code_blocks_off_or_on_the_dashboard() {
    let theme = Theme::default();
    let tinted = |case: &mut Case| {
        let scene = case.scene(true);
        scene
            .layers
            .iter()
            .flat_map(|layer| layer.base.quads.iter().chain(&layer.under))
            .any(|quad| {
                block_colors(&theme).contains(&quad.color) || quad.color == theme.code_block_scope
            })
    };
    let mut off = Case::new(NESTED, Some("main.rs"))
        .parsed()
        .select(Selection::single(70, 71));
    assert!(!tinted(&mut off));
    let mut on = Case::new(NESTED, Some("main.rs")).code_blocks().parsed();
    assert!(tinted(&mut on));
    let mut dashboard = Case::dashboard(common::SIZE, &["/w/a"]).code_blocks();
    assert!(!tinted(&mut dashboard));
}

fn jump_quads(scene: &querion_render::Scene, color: Rgba) -> Vec<querion_render::Rect> {
    scene.layers[1]
        .under
        .iter()
        .filter(|quad| quad.color == color)
        .map(|quad| quad.rect)
        .collect()
}

fn jump_runs(scene: &querion_render::Scene, color: Rgba) -> Vec<(f32, f32)> {
    scene.layers[1]
        .text
        .iter()
        .filter(|run| run.color == color && run.lines.len() == 1)
        .map(|run| run.origin)
        .collect()
}

#[test]
fn labels_sit_on_the_cell_after_their_pair() {
    let theme = Theme::default();
    let mut case = Case::new("x ab ab ab ab ab\n", None).keys("g w a b");
    let scene = case.scene(true);
    let targets = jump_quads(&scene, theme.jump_target);
    let cells = jump_quads(&scene, theme.jump_label_background);
    let runs = jump_runs(&scene, theme.jump_label);
    assert_eq!(targets.len(), 5);
    assert_eq!(cells.len(), 5);
    assert_eq!(runs.len(), 5);
    for ((target, cell), run) in targets.iter().zip(&cells).zip(&runs) {
        assert!(
            (target.x + target.width - cell.x).abs() < 0.01,
            "{target:?} {cell:?}"
        );
        assert!((cell.y - target.y).abs() < 0.01);
        assert!((run.0 - cell.x).abs() < 0.01 && (run.1 - cell.y).abs() < 0.01);
    }
    assert_eq!(jump_runs(&scene, theme.jump_label_preview), []);
}

#[test]
fn search_labels_sit_on_the_cell_after_their_match() {
    let theme = Theme::default();
    let mut case = Case::new("x ab ab ab\n", None);
    case.editor.set_search_labels(true);
    let mut case = case.keys("/ a");
    let scene = case.scene(true);
    let targets = jump_quads(&scene, theme.jump_target);
    let cells = jump_quads(&scene, theme.jump_label_background);
    let runs = jump_runs(&scene, theme.jump_label);
    assert_eq!(targets.len(), 2);
    assert_eq!(cells.len(), 2);
    assert_eq!(runs.len(), 2);
    for ((target, cell), run) in targets.iter().zip(&cells).zip(&runs) {
        assert!(
            (target.x + target.width - cell.x).abs() < 0.01,
            "{target:?} {cell:?}"
        );
        assert!((cell.y - target.y).abs() < 0.01);
        assert!((run.0 - cell.x).abs() < 0.01 && (run.1 - cell.y).abs() < 0.01);
    }
    let mut case = case.keys("esc");
    let scene = case.scene(true);
    assert_eq!(jump_quads(&scene, theme.jump_label_background), []);
}

#[test]
fn node_labels_sit_on_node_starts_and_after_shared_starts() {
    let theme = Theme::default();
    let mut case = Case::new("fn f() { g(a); }\n", Some("main.rs"))
        .parsed()
        .select(Selection::single(11, 12))
        .keys("m n");
    let scene = case.scene(true);
    let targets = jump_quads(&scene, theme.jump_target);
    assert_eq!(targets.len(), 1);
    let target = targets[0];
    let cell = target.width / 3.0;
    let cells = jump_quads(&scene, theme.jump_label_background);
    assert_eq!(jump_runs(&scene, theme.jump_label).len(), 6);
    let expected = [
        (false, 0.0),
        (false, 7.0),
        (false, 9.0),
        (false, 10.0),
        (false, 14.0),
        (true, 0.0),
    ];
    assert_eq!(cells.len(), expected.len());
    for (below, column) in expected {
        let x = target.x + (column - 10.0) * cell;
        assert!(
            cells
                .iter()
                .any(|quad| (quad.x - x).abs() < 0.01 && (quad.y > target.y + 0.01) == below),
            "{below} {column} {cells:?}"
        );
    }
}

#[test]
fn preview_labels_are_dimmed_without_a_cell() {
    let theme = Theme::default();
    let mut case = Case::new("x ab ab ab ab ab ac\n", None).keys("g w a");
    let scene = case.scene(true);
    assert_eq!(jump_quads(&scene, theme.jump_target).len(), 6);
    assert_eq!(jump_quads(&scene, theme.jump_label_background), []);
    assert_eq!(jump_runs(&scene, theme.jump_label_preview).len(), 5);
}

#[test]
fn views_without_targets_draw_no_labels() {
    let theme = Theme::default();
    let mut case = Case::new("x ab ab ab ab ab\n", None);
    let scene = case.scene(true);
    assert_eq!(jump_quads(&scene, theme.jump_target), []);
    assert_eq!(jump_runs(&scene, theme.jump_label), []);
    let mut case = case.keys("g w a b esc");
    let scene = case.scene(true);
    assert_eq!(jump_quads(&scene, theme.jump_target), []);
    assert_eq!(jump_quads(&scene, theme.jump_label_background), []);
}

fn hint(pos: usize, affinity: Affinity, text: &str) -> Inlay {
    Inlay {
        pos,
        affinity,
        content: InlayContent::Text {
            text: text.to_owned(),
            role: Role::Text,
        },
    }
}

fn swatch(pos: usize, color: Color) -> Inlay {
    Inlay {
        pos,
        affinity: Affinity::After,
        content: InlayContent::Swatch { color },
    }
}

fn inlaid() -> Case {
    inlaid_in(Case::new(CODE, Some("main.rs")))
}

/// `case` showing `CODE` with a type hint after `main`, a red swatch
/// before `body` and a clear one before `}`.
fn inlaid_in(case: Case) -> Case {
    case.inlays(vec![
        hint(7, Affinity::Before, ": fn"),
        swatch(16, Color::rgb(0xff, 0x00, 0x00)),
        swatch(24, Color::rgba(0, 0, 0, 0)),
    ])
}

#[test]
fn inlays_draw_inside_their_lines_with_the_block_after_them() {
    let mut case = inlaid().select(Selection::single(7, 8));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_selection_across_inlays_is_one_quad_per_row() {
    let mut case = inlaid().select(Selection::single(3, 22));
    assert_eq!(case.boxes(1, Theme::default().selection).len(), 3);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn insert_bars_at_inlays_go_by_affinity() {
    let ranges = vec![Range::point(7), Range::point(16)];
    let selection = Selection::new(ranges, 0).unwrap_or_else(|err| panic!("{err}"));
    let mut case = inlaid().mode(Mode::Insert).select(selection);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn syntax_colors_and_underlines_after_an_inlay_stay_on_their_chars() {
    let item = Diagnostic {
        start: 16,
        end: 20,
        severity: Severity::Warning,
        message: "unknown".to_owned(),
        source: None,
        code: None,
        docs: None,
        server: 0,
    };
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
    let case = Case::themed(CODE, Some("main.rs"), common::SIZE, theme).parsed();
    let mut case = with_diagnostics(inlaid_in(case), vec![item]).select(Selection::point(0));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_wrapped_line_keeps_a_hint_with_the_char_before_it() {
    let text = "let value = compute(first, second, third);\n";
    let mut case = Case::sized(text, None, (300.0, 120.0))
        .wrapped()
        .inlays(vec![hint(9, Affinity::Before, ": usize")])
        .select(Selection::point(0));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn an_inlay_inside_an_arabic_line_keeps_the_cursor_on_its_text() {
    let line = "مرحبا بالعالم";
    for pos in 0..=line.chars().count() {
        let mut case = Case::new(line, None)
            .inlays(vec![hint(5, Affinity::Before, ": x")])
            .select(Selection::point(pos));
        case.scene(true);
        assert!(case.caret().is_some(), "{pos}");
    }
}

#[test]
fn a_selection_from_the_row_above_covers_an_inlay_at_a_wrapped_row_start() {
    let text = "let value = compute(first, second, third);\n";
    let mut case = Case::sized(text, None, (300.0, 120.0))
        .wrapped()
        .inlays(vec![
            hint(9, Affinity::Before, ": usize"),
            swatch(12, Color::rgb(0, 0x80, 0)),
        ])
        .select(Selection::single(4, 20));
    let view = case.editor.focused();
    let rows = case.editor.view_rows(view).map(|rows| rows.span(0, 1));
    assert_eq!(rows, Ok((12, 35)));
    let selected = case.boxes(1, Theme::default().selection);
    let area = case.text_area(view);
    assert_eq!(selected.len(), 2, "{selected:?}");
    assert!((selected[1].x - area.x).abs() < 0.01, "{selected:?}");
}

#[test]
fn colors_show_swatches_before_them() {
    let text = "#1e66f5 oklch(.7 .15 30) red x-teal\n";
    let mut case = Case::new(text, Some("a.css"));
    let doc = case.editor.focused_view().document();
    case.editor
        .sync(doc, querion_core::position::Encoding::Utf16)
        .unwrap_or_else(|err| panic!("{err}"));
    case.editor
        .set_server_features(
            doc,
            querion_editor::ServerFeatures {
                document_colors: true,
                ..querion_editor::ServerFeatures::default()
            },
        )
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            querion_editor::Request::DocumentColors { seq, .. } => Some(seq),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no color request"));
    let served = text.find("x-teal").unwrap_or_default();
    case.editor
        .document_colors_result(doc, seq, vec![(served, Color::rgb(0x17, 0x92, 0x99))]);
    case.editor.take_requests();
    let swatches = case
        .editor
        .inlays(case.editor.focused(), 0..1)
        .iter()
        .map(|inlay| inlay.pos)
        .collect::<Vec<_>>();
    assert_eq!(swatches, [0, 8, 25, served]);
    assert_snapshot!(case.snapshot(false));
}

mod breadcrumbs {
    use std::path::PathBuf;

    use insta::assert_snapshot;
    use querion_core::Selection;
    use querion_editor::{Axis, BreadcrumbPart, ViewId};
    use querion_render::Rect;
    use querion_ui::{BreadcrumbsMode, Hit, Theme};

    use super::common::Case;

    const CODE: &str =
        "mod outer {\n    struct Point {\n        x: f32,\n    }\n    fn length() {}\n}\n";
    const PATH: &str = "/w/src/ui/shapes.rs";

    /// `CODE` at `PATH` under the project root `/w`, the cursor on `x`,
    /// drawn with breadcrumbs in `mode`.
    fn case(mode: BreadcrumbsMode, size: (f32, f32)) -> Case {
        let mut case = Case::sized(CODE, Some(PATH), size);
        case.editor
            .set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
        let x = CODE.find("x: f32").unwrap_or_else(|| panic!("no x"));
        let view = case.editor.focused();
        case.editor
            .set_selection(view, Selection::point(x))
            .unwrap_or_else(|err| panic!("{err}"));
        case.breadcrumbs(mode)
    }

    /// What a click at each x along the header row of `view` hits, each
    /// part once, left to right.
    fn parts(case: &mut Case, view: ViewId) -> Vec<BreadcrumbPart> {
        case.scene(true);
        let area = case.text_area(view);
        let y = area.y - 10.0;
        let mut found = Vec::new();
        let mut x = 0.0;
        while x < 640.0 {
            if let Hit::Breadcrumb { view: at, part } = case.hit((x, y))
                && at == view
                && found.last() != Some(&part)
            {
                found.push(part);
            }
            x += 1.0;
        }
        found
    }

    fn rows(case: &mut Case) -> usize {
        let (viewports, _) = case.viewports();
        viewports[0].rows
    }

    #[test]
    fn the_header_shows_directories_file_and_symbols() {
        let mut case = case(BreadcrumbsMode::Full, (480.0, 160.0));
        assert_snapshot!(case.snapshot(true));
    }

    #[test]
    fn every_mode_shows_its_parts() {
        use BreadcrumbPart::{Dir, File, Symbol};
        for (mode, expected) in [
            (
                BreadcrumbsMode::Full,
                vec![Dir(0), Dir(1), File, Symbol(0), Symbol(1), Symbol(2)],
            ),
            (
                BreadcrumbsMode::File,
                vec![File, Symbol(0), Symbol(1), Symbol(2)],
            ),
            (
                BreadcrumbsMode::Symbols,
                vec![Symbol(0), Symbol(1), Symbol(2)],
            ),
            (BreadcrumbsMode::Off, vec![]),
        ] {
            let mut case = case(mode, (640.0, 200.0));
            let view = case.editor.focused();
            assert_eq!(parts(&mut case, view), expected, "{mode:?}");
        }
    }

    #[test]
    fn the_header_takes_one_row_whatever_the_cursor_is_in() {
        let mut off = case(BreadcrumbsMode::Off, (640.0, 200.0));
        let mut full = case(BreadcrumbsMode::Full, (640.0, 200.0));
        assert_eq!(rows(&mut full) + 1, rows(&mut off));
        let view = full.editor.focused();
        full.editor
            .set_selection(view, Selection::point(CODE.len()))
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            full.editor.breadcrumbs(view).map(|b| b.symbols.len()),
            Some(0)
        );
        assert_eq!(rows(&mut full) + 1, rows(&mut off));
        full.scene(true);
        let area = full.text_area(view);
        full.editor
            .set_selection(view, Selection::point(CODE.find("x:").unwrap_or_default()))
            .unwrap_or_else(|err| panic!("{err}"));
        full.scene(true);
        assert_eq!(full.text_area(view), area);
    }

    #[test]
    fn a_short_pane_drops_the_header_before_the_status_line() {
        let mut short = case(BreadcrumbsMode::Full, (640.0, 60.0));
        let mut off = case(BreadcrumbsMode::Off, (640.0, 60.0));
        assert_eq!(rows(&mut short), rows(&mut off));
        let view = short.editor.focused();
        assert_eq!(parts(&mut short, view), []);
    }

    #[test]
    fn a_narrow_pane_hides_outer_parts_behind_their_innermost() {
        let mut case = case(BreadcrumbsMode::Full, (640.0, 200.0));
        for _ in 0..2 {
            case.editor
                .split_view(Axis::Vertical)
                .unwrap_or_else(|err| panic!("{err}"));
        }
        case.resize();
        let view = case.editor.focused();
        let shown = parts(&mut case, view);
        assert!(shown.contains(&BreadcrumbPart::Symbol(2)), "{shown:?}");
        assert!(!shown.contains(&BreadcrumbPart::Dir(0)), "{shown:?}");
        assert_eq!(shown.first(), Some(&BreadcrumbPart::Dir(1)), "{shown:?}");
    }

    #[test]
    fn every_view_shows_its_own_cursor_and_only_the_focused_is_bright() {
        let mut case = case(BreadcrumbsMode::Symbols, (640.0, 200.0));
        let first = case.editor.focused();
        case.editor
            .split_view(Axis::Vertical)
            .unwrap_or_else(|err| panic!("{err}"));
        let second = case.editor.focused();
        let length = CODE.find("length").unwrap_or_else(|| panic!("no fn"));
        case.editor
            .set_selection(second, Selection::point(length))
            .unwrap_or_else(|err| panic!("{err}"));
        case.resize();
        assert_eq!(parts(&mut case, first).len(), 3);
        assert_eq!(parts(&mut case, second).len(), 2);
        let scene = case.scene(true);
        let theme = Theme::default();
        let header = |view: ViewId| {
            let area = case.text_area(view);
            Rect::new(area.x - 80.0, area.y - 24.0, area.width + 80.0, 24.0)
        };
        let colors = |rect: Rect| {
            scene
                .layers
                .iter()
                .flat_map(|layer| &layer.text)
                .filter(|run| {
                    run.clip.y >= rect.y
                        && run.clip.y + run.clip.height <= rect.y + rect.height + 0.5
                })
                .filter(|run| run.clip.x >= rect.x.max(0.0) && run.clip.x < rect.x + rect.width)
                .map(|run| run.color)
                .collect::<Vec<_>>()
        };
        let unfocused = colors(header(first));
        assert_ne!(unfocused.len(), 0);
        assert!(
            unfocused
                .iter()
                .all(|&color| color == theme.status_inactive_foreground)
        );
        assert!(colors(header(second)).contains(&theme.foreground));
    }

    #[test]
    fn the_hovered_part_is_drawn_on_the_current_line_color() {
        let mut case = case(BreadcrumbsMode::Full, (640.0, 200.0));
        let view = case.editor.focused();
        let theme = Theme::default();
        let lit = |case: &mut Case| {
            let scene = case.scene(true);
            scene
                .layers
                .iter()
                .flat_map(|layer| &layer.under)
                .any(|quad| {
                    quad.color == theme.current_line && quad.rect.y < case.text_area(view).y
                })
        };
        assert!(!lit(&mut case));
        let file = Hit::Breadcrumb {
            view,
            part: BreadcrumbPart::File,
        };
        assert!(case.hover(file));
        assert!(!case.hover(file));
        assert!(lit(&mut case));
        assert!(case.hover(Hit::None));
        assert!(!lit(&mut case));
        assert!(!case.hover(Hit::None));
    }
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
fn the_loader_is_left_of_the_window_number() {
    let mut case = busy(Case::new(CODE, None), "saving a", 1);
    case.editor.new_window();
    let scene = case.scene(false);
    let text = &scene.layers[MINIBUFFER].text;
    let (number, loader) = (text[0].origin.0, text[1].origin.0);
    assert!(loader < number, "{loader} {number}");
    let color = Theme::default().status_foreground;
    let dots = dots(&mut case, MINIBUFFER, color);
    assert!(dots.iter().all(|dot| dot.x + dot.width < loader));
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
    let mut case = busy(Case::new(CODE, None), "git push", 4);
    assert!(
        case.editor
            .run("git_push", querion_editor::Invocation::new(Instant::now()))
            .is_ok()
    );
    let job = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitSync { job, .. } => Some(job),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no sync"));
    case.editor.git_sync_ask(job, 1, "Password: ".to_owned());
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
fn a_silent_host_is_named_in_the_warning_color() {
    let theme = Theme::default();
    let mut case = Case::new(CODE, None);
    let target = querion_remote::Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    case.editor.set_remote(Some(&target));
    case.editor
        .set_remote_status(querion_editor::remote::RemoteStatus::Connected);
    let view = case.editor.focused();
    assert_eq!(
        StatusBar::remote(&case.editor, view),
        Some(("box".to_owned(), HostState::Up))
    );
    let since = Instant::now();
    case.editor
        .activities_mut()
        .set_silent(Some(("box is not answering".to_owned(), since)));
    case.editor.tick_activities(since + Duration::from_secs(12));
    assert_eq!(
        StatusBar::remote(&case.editor, view),
        Some(("box is not answering  12s".to_owned(), HostState::Silent))
    );
    assert_eq!(dots(&mut case, MINIBUFFER, theme.warning).len(), 8);
    let layer = case.layer(MINIBUFFER);
    assert!(layer.contains("\"box is not ans…  12s\""), "{layer}");
}

#[test]
fn dashboard_shows_the_connection_until_the_project_is_known() {
    use querion_editor::remote::RemoteStatus;
    let target = querion_remote::Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    let mut case = Case::dashboard((640.0, 300.0), &PROJECTS);
    case.editor.set_remote(Some(&target));
    assert_eq!(project_line(&mut case), "1 \"connecting to box…\"");
    case.editor
        .set_remote_error("cannot connect to box: no route".to_owned());
    case.editor.set_remote_status(RemoteStatus::Down);
    let failed = "1 \"cannot connect to box: no route; :ssh_reconnect tries again\"";
    assert_eq!(project_line(&mut case), failed);
    let layer = case.layer(2);
    let color = Theme::default().error.0;
    let color = format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        color[0], color[1], color[2], color[3]
    );
    assert!(layer.contains(&color), "{layer}");
    case.editor.set_remote_status(RemoteStatus::Connected);
    case.editor
        .set_directories("/srv/app".into(), "/srv/app".into());
    case.editor.set_remote_placed();
    assert_eq!(project_line(&mut case), "1 \"/srv/app\"");
}

#[test]
fn a_narrow_dashboard_cuts_the_failure_at_the_right() {
    let target = querion_remote::Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    let mut case = Case::dashboard((200.0, 300.0), &PROJECTS);
    case.editor.set_remote(Some(&target));
    case.editor
        .set_remote_error("cannot connect to box: no route".to_owned());
    case.editor
        .set_remote_status(querion_editor::remote::RemoteStatus::Down);
    let line = project_line(&mut case);
    assert!(
        line.starts_with("1 \"cannot connect") && line.ends_with("…\""),
        "{line}"
    );
}

#[test]
fn a_picker_and_an_explorer_without_rows_say_they_load() {
    let start = Instant::now();
    for command in ["file_picker", "file_explorer"] {
        let mut case = Case::new(CODE, None).with_picker();
        case.editor.set_directories("/w".into(), "/w".into());
        assert!(
            case.editor
                .run(command, querion_editor::Invocation::new(start))
                .is_ok()
        );
        case.editor.tick_activities(start);
        assert!(!case.layer(3).contains("loading…"), "{command}: not yet");
        case.editor
            .tick_activities(start + Duration::from_millis(300));
        let layer = case.layer(3);
        assert!(layer.contains("\"loading…\""), "{command}: {layer}");
        let color = Theme::default().status_foreground;
        assert_eq!(dots(&mut case, 3, color).len(), 8, "{command}");
    }
}

#[test]
fn a_preview_says_it_loads_until_its_text_comes() {
    let start = Instant::now();
    let mut case = file_picker(
        Case::sized(CODE, None, (1000.0, 300.0)),
        &["a.rs"],
        true,
        "",
    );
    case.editor.set_picker_preview(true);
    case.scene(false);
    case.editor.tick_activities(start);
    assert!(!case.layer(3).contains("loading…"));
    case.editor
        .tick_activities(start + Duration::from_millis(300));
    let layer = case.layer(3);
    assert!(layer.contains("\"loading…\""), "{layer}");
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
        root: "/w".into(),
        windows: vec![SavedWindow {
            layout: SavedLayout::View(view),
            focused: 0,
            docks: SavedDocks::default(),
            focus_panel: None,
        }],
        active: 0,
        marks: BTreeMap::new(),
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

/// `case` with the focused file's server missing.
fn missing_server(mut case: Case) -> Case {
    let document = case.editor.focused_view().document();
    case.editor.set_server_states(
        document,
        vec![querion_editor::ServerStatus {
            command: "vls".to_owned(),
            name: "vls".to_owned(),
            root: "/w".into(),
            state: querion_editor::ServerState::Missing,
        }],
    );
    case
}

#[test]
fn a_server_in_trouble_is_marked_left_of_the_counts() {
    let items = vec![diagnostic(0, 2, Severity::Error, "bad")];
    let case = with_diagnostics(Case::served(CODE, "/w/main.rs"), items);
    let view = case.editor.focused();
    assert_eq!(StatusBar::server_mark(&case.editor, view, false), None);
    let mut case = missing_server(case);
    assert_eq!(
        StatusBar::server_mark(&case.editor, view, false),
        Some("LSP!")
    );
    assert_eq!(
        StatusBar::server_mark(&case.editor, view, true),
        Some("\u{ea87}")
    );
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_server_in_trouble_is_marked_with_an_icon_after_the_host() {
    let target = querion_remote::Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    let mut case = missing_server(Case::served(CODE, "/w/main.rs").icons());
    case.editor.set_remote(Some(&target));
    case.editor
        .set_remote_status(querion_editor::remote::RemoteStatus::Connected);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn an_unfocused_view_has_no_server_mark() {
    let case = missing_server(Case::served(CODE, "/w/main.rs"));
    let left = case.editor.focused();
    let case = split(case, "C-w v");
    let right = case.editor.focused();
    assert_ne!(left, right);
    assert_eq!(StatusBar::server_mark(&case.editor, left, false), None);
    assert_eq!(
        StatusBar::server_mark(&case.editor, right, false),
        Some("LSP!")
    );
}

/// `git_status` in the repository at `/w` with staged, changed and
/// untracked files.
fn git_status_picker(case: Case) -> Case {
    use querion_git::{EntryKind, Status, StatusEntry};
    let entry = |kind, index, worktree, path: &str| StatusEntry {
        kind,
        index,
        worktree,
        path: path.into(),
        old: None,
    };
    let status = Status {
        head: true,
        entries: vec![
            entry(EntryKind::Changed, Some('M'), None, "a.rs"),
            entry(EntryKind::Changed, Some('A'), None, "src/new.rs"),
            entry(EntryKind::Changed, None, Some('M'), "b.rs"),
            entry(EntryKind::Changed, None, Some('M'), "src/lib.rs"),
            entry(EntryKind::Changed, None, Some('D'), "src/old.rs"),
            entry(EntryKind::Untracked, None, Some('?'), "notes.md"),
        ],
    };
    let mut case = case.with_picker();
    case.editor
        .run(
            "git_status",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitStatus { seq, .. } => Some(seq),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no status asked for"));
    let repo = querion_editor::Repo {
        root: "/w".into(),
        git_dir: "/w/.git".into(),
        common_dir: "/w/.git".into(),
    };
    assert!(case.editor.git_status_result(seq, Ok(Some((repo, status)))));
    case.editor.set_picker_preview(false);
    case.resize();
    case
}

#[test]
fn git_status_groups_are_bars_with_icon_color_count_and_a_line_over() {
    let mut case = git_status_picker(Case::sized("", Some("/w/a.rs"), (800.0, 420.0)).icons());
    let theme = Theme::default();
    let lines = case.boxes(3, theme.separator);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_snapshot!(case.layer(3));
}

#[test]
fn the_group_scrolled_into_keeps_its_header_pinned_at_the_top() {
    let mut case = git_status_picker(Case::sized("", Some("/w/a.rs"), (800.0, 220.0)));
    case.scene(true);
    assert!(case.editor.scroll_picker(5));
    let picker = case.editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(picker.pinned_header(), Some(4));
    assert_snapshot!(case.layer(3));
}

/// The outline of a nested Rust file in the picker, the preview off.
fn outline_picker(case: Case) -> Case {
    let mut case = case.parsed().with_picker();
    case.editor
        .run(
            "symbol_picker",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    case.symbols();
    case.editor.set_picker_preview(false);
    case.resize();
    case
}

const OUTLINE: &str = "mod outer {\n    struct Point {\n        x: f32,\n        y: f32,\n    }\n    fn length() {}\n}\nfn main() {}\n";

#[test]
fn outline_tree_guides_are_lines_joined_across_rows() {
    let mut case = outline_picker(Case::sized(OUTLINE, Some("/w/a.rs"), (800.0, 300.0)));
    assert_snapshot!(case.layer(3));
}

#[test]
fn a_query_draws_the_context_rows_guides_fainter() {
    let case = outline_picker(Case::sized(OUTLINE, Some("/w/a.rs"), (800.0, 300.0)));
    let mut case = case.keys("y");
    assert!(
        case.editor
            .picker()
            .is_some_and(|picker| picker.is_context(0))
    );
    assert_snapshot!(case.layer(3));
}

#[test]
fn a_selected_group_header_hints_the_group_actions() {
    let mut case = git_status_picker(Case::new("", Some("/w/a.rs"))).keys("A-j");
    assert_eq!(
        case.editor
            .picker()
            .map(querion_editor::Picker::hints)
            .as_deref(),
        Some("ret fold  A-s stage all  A-j/A-k group  A-J/A-K file  A-p preview")
    );
    assert_snapshot!(case.layer(3));
}

mod grid {
    use insta::assert_snapshot;
    use querion_db_protocol::{Cell, Class, Column, Origin};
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
    fn the_header_names_the_columns_over_the_rows() {
        let mut case = case(3);
        assert_snapshot!(case.snapshot(true));
    }

    #[test]
    fn the_header_stays_as_the_rows_scroll_down_and_moves_sideways() {
        let mut case = case(40).keys("g e");
        let down = case.snapshot(true);
        assert!(
            down.contains("at 70.80 2.00 clip 70.80 0.00 42.00 24.00 #bcbec4ff\n    0 \"* id\""),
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
    use querion_db_protocol::{ColumnInfo, EntryKind, FromHelper, SchemaEntry};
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
            not_null: primary,
            default: None,
            generated: false,
            primary,
            foreign: false,
        }),
    };
    case.editor.database_message(FromHelper::Schema {
        run,
        entries: vec![column("id", "INTEGER", true), column("body", "TEXT", false)],
        more: 0,
    });
    assert_snapshot!(case.snapshot(true));
}

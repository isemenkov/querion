use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::common::keys;
use crate::picker::{editor, open, rankings, rows, type_text};
use querion_core::Rope;
use querion_editor::{
    Editor, GrepAnswer, GrepMatch, GrepOptions, Picker, PickerId, PickerKind, Place, PreviewBody,
    PreviewFile, Request, Target, TitlePart, Where,
};

/// A grep search asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    picker: PickerId,
    search: u64,
    pattern: String,
    options: GrepOptions,
    documents: Vec<PathBuf>,
}

fn greps(editor: &mut Editor) -> Vec<Asked> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Grep {
                picker,
                search,
                pattern,
                options,
                documents,
                ..
            } => Some(Asked {
                picker,
                search,
                pattern,
                options,
                documents: documents.into_iter().map(|(path, _)| path).collect(),
            }),
            _ => None,
        })
        .collect()
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(1)
}

/// Types `text` into the grep picker and lets the pause pass: the one
/// search asked.
fn search(editor: &mut Editor, text: &str) -> Asked {
    type_text(editor, text);
    editor.tick(later());
    let mut asked = greps(editor);
    assert_eq!(asked.len(), 1, "{asked:?}");
    asked.remove(0)
}

fn found(path: &str, line: usize, text: &str, range: std::ops::Range<usize>) -> GrepMatch {
    GrepMatch {
        path: PathBuf::from(path),
        line,
        text: text.to_owned(),
        range,
        start: None,
    }
}

fn answer(editor: &mut Editor, asked: &Asked, matches: Vec<GrepMatch>, done: bool) -> bool {
    editor.grep_result(
        asked.picker,
        asked.search,
        GrepAnswer::Matches {
            matches,
            done,
            capped: false,
        },
    )
}

fn picker(editor: &Editor) -> &Picker {
    editor.picker().unwrap_or_else(|| panic!("no picker"))
}

fn title(editor: &Editor) -> String {
    picker(editor)
        .title()
        .unwrap_or_default()
        .iter()
        .map(|part| match part.on {
            Some(true) => format!("[{}]", part.text),
            _ => part.text.clone(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn three() -> Vec<GrepMatch> {
    vec![
        found("/w/b.rs", 4, "fn rank() {}", 3..7),
        found("/w/a.rs", 9, "    let r = rank(x);", 12..16),
        found("/w/a.rs", 1, "rank", 0..4),
    ]
}

#[test]
fn space_slash_searches_once_typing_pauses() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    assert!(matches!(
        picker(&editor).kind(),
        PickerKind::Grep { frozen: None, .. }
    ));
    assert_eq!(greps(&mut editor), []);
    assert_eq!(title(&editor), "Grep .* Aa ab");
    type_text(&mut editor, "fn r");
    assert_eq!(greps(&mut editor), []);
    assert!(picker(&editor).is_stale());
    assert!(editor.deadline().is_some());
    editor.tick(Instant::now());
    assert_eq!(greps(&mut editor), []);
    editor.tick(later());
    let asked = greps(&mut editor);
    assert_eq!(
        asked.iter().map(|a| a.pattern.as_str()).collect::<Vec<_>>(),
        ["fn r"]
    );
    assert_eq!(asked[0].options, GrepOptions::default());
    editor.tick(later());
    assert_eq!(greps(&mut editor), []);
}

#[test]
fn rows_come_as_found_then_sorted_by_path_and_line() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    assert!(answer(&mut editor, &asked, three()[..2].to_vec(), false));
    assert_eq!(
        rows(&editor),
        ["b.rs  5:4  fn rank() {}", "a.rs  10:13  let r = rank(x);"]
    );
    assert!(picker(&editor).is_stale());
    assert_eq!(picker(&editor).note(), Some("2 in 2 files"));
    keys(&mut editor, "down");
    assert!(answer(&mut editor, &asked, three()[2..].to_vec(), true));
    assert_eq!(
        rows(&editor),
        [
            "a.rs  2:1  rank",
            "a.rs  10:13  let r = rank(x);",
            "b.rs  5:4  fn rank() {}"
        ]
    );
    assert_eq!(picker(&editor).selected(), Some(1));
    assert!(!picker(&editor).is_stale());
    assert_eq!(picker(&editor).note(), Some("3 in 2 files"));
    let (item, _) = picker(&editor).row(1).unwrap_or_else(|| panic!("no row"));
    assert_eq!(item.cells[3].hits.to_vec(), vec![8..12]);
}

#[test]
fn rows_stay_until_the_next_search_answers_and_older_answers_drop() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    let first = search(&mut editor, "ran");
    assert!(answer(&mut editor, &first, three(), true));
    let second = search(&mut editor, "k");
    assert_eq!(second.pattern, "rank");
    assert!(second.search > first.search);
    assert_eq!(rows(&editor).len(), 3);
    assert!(!answer(
        &mut editor,
        &first,
        vec![found("/w/c.rs", 0, "x", 0..1)],
        true
    ));
    assert!(answer(
        &mut editor,
        &second,
        vec![found("/w/c.rs", 0, "rank", 0..4)],
        false
    ));
    assert_eq!(rows(&editor), ["c.rs  1:1  rank"]);
    keys(&mut editor, "C-u");
    editor.tick(later());
    assert_eq!(greps(&mut editor), []);
    assert_eq!(rows(&editor), Vec::<String>::new());
    assert!(!answer(&mut editor, &second, three(), true));
}

#[test]
fn ret_goes_to_the_match_and_pushes_a_jump() {
    let mut editor = editor();
    let doc = open(&mut editor, "/w/a.rs", "one\nlet r = rank(x);\n");
    let jumps = editor.focused_view().jumps().entries().len();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    assert!(answer(
        &mut editor,
        &asked,
        vec![found("/w/a.rs", 1, "let r = rank(x);", 8..12)],
        true
    ));
    keys(&mut editor, "ret");
    assert!(editor.picker().is_none());
    assert_eq!(editor.focused_view().document(), doc);
    let primary = editor.focused_view().selection().primary();
    assert_eq!((primary.from(), primary.to()), (12, 16));
    assert_eq!(editor.focused_view().jumps().entries().len(), jumps + 1);
}

#[test]
fn marked_rows_open_their_files_and_c_v_splits() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    assert!(answer(&mut editor, &asked, three(), true));
    assert_eq!(picker(&editor).selected(), Some(2));
    keys(&mut editor, "up up tab down tab");
    assert_eq!(picker(&editor).selected(), Some(0));
    keys(&mut editor, "ret");
    let opened: Vec<(PathBuf, Place)> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Open { path, place } => Some((path, place)),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened,
        [
            (PathBuf::from("/w/a.rs"), Place::Focused),
            (PathBuf::from("/w/b.rs"), Place::Tab)
        ]
    );
    open(&mut editor, "/w/b.rs", "fn rank() {}\n");
    let views = editor.layout().leaves().len();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    assert!(answer(&mut editor, &asked, three()[..1].to_vec(), true));
    keys(&mut editor, "C-v");
    assert_eq!(editor.layout().leaves().len(), views + 1);
}

#[test]
fn a_closed_file_previews_the_match_marked() {
    let mut editor = editor();
    editor.set_picker_room(10, Some(9));
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    let mut closed = found("/w/c.rs", 1, "let rank", 4..8);
    closed.start = Some(8);
    assert!(answer(&mut editor, &asked, vec![closed], true));
    let preview = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::Preview {
                picker,
                generation,
                path,
                ..
            } => Some((picker, generation, path)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no preview asked"));
    assert!(editor.preview_result(
        preview.0,
        preview.1,
        preview.2,
        PreviewFile::Text {
            text: Rope::from_str("one\nlet rank\n"),
            syntax: None,
        }
    ));
    let pane = editor
        .picker_preview()
        .unwrap_or_else(|| panic!("no preview"));
    let PreviewBody::Text { line, range, .. } = pane.body else {
        panic!("{:?}", pane.body);
    };
    assert_eq!((line, range), (1, Some(8..12)));
}

#[test]
fn a_modified_document_is_searched_in_its_text() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "one\n");
    open(&mut editor, "/w/b.rs", "two\n");
    keys(&mut editor, "i X esc");
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "X");
    assert_eq!(asked.documents, [PathBuf::from("/w/b.rs")]);
}

#[test]
fn options_toggle_and_search_again() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "(");
    assert!(answer(&mut editor, &asked, three(), true));
    keys(&mut editor, "A-r");
    assert_eq!(title(&editor), "Grep [.*] Aa ab");
    let regex = greps(&mut editor);
    assert_eq!(regex.len(), 1);
    assert!(regex[0].options.regex);
    assert!(editor.grep_result(
        regex[0].picker,
        regex[0].search,
        GrepAnswer::Failed("unclosed group".to_owned())
    ));
    assert_eq!(picker(&editor).note(), Some("unclosed group"));
    assert_eq!(rows(&editor).len(), 3);
    assert!(!picker(&editor).is_stale());
    keys(&mut editor, "A-c A-w");
    assert_eq!(title(&editor), "Grep [.*] [Aa] [ab]");
    let both = greps(&mut editor);
    assert_eq!(
        both.last().map(|asked| asked.options),
        Some(GrepOptions {
            regex: true,
            case: true,
            word: true
        })
    );
    keys(&mut editor, "esc space /");
    assert_eq!(title(&editor), "Grep [.*] [Aa] [ab]");
}

#[test]
fn freezing_ranks_the_rows_and_unfreezing_searches_again() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    assert!(answer(&mut editor, &asked, three(), true));
    keys(&mut editor, "A-f");
    assert!(matches!(
        picker(&editor).kind(),
        PickerKind::Grep { frozen: Some(text), .. } if text == "rank"
    ));
    assert_eq!(picker(&editor).query(), "");
    assert_eq!(title(&editor), "Grep \"rank\"");
    assert_eq!(picker(&editor).note(), None);
    assert!(
        editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::CancelGrep { .. }))
    );
    type_text(&mut editor, "b.rs");
    for (picker, generation, _, ranked) in rankings(&mut editor) {
        editor.picker_ranked(picker, generation, ranked);
    }
    assert_eq!(rows(&editor), ["b.rs  5:4  fn rank() {}"]);
    type_text(&mut editor, " %text:let");
    for (picker, generation, _, ranked) in rankings(&mut editor) {
        editor.picker_ranked(picker, generation, ranked);
    }
    assert_eq!(rows(&editor), Vec::<String>::new());
    keys(&mut editor, "C-u");
    type_text(&mut editor, "%text:let");
    for (picker, generation, _, ranked) in rankings(&mut editor) {
        editor.picker_ranked(picker, generation, ranked);
    }
    assert_eq!(rows(&editor), ["a.rs  10:13  let r = rank(x);"]);
    keys(&mut editor, "A-f");
    assert_eq!(picker(&editor).query(), "rank");
    assert_eq!(title(&editor), "Grep .* Aa ab");
    let again = greps(&mut editor);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].pattern, "rank");
}

#[test]
fn resume_searches_again_and_history_is_kept_apart() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "rank\n");
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    assert!(answer(&mut editor, &asked, three()[2..].to_vec(), true));
    keys(&mut editor, "esc space .");
    let again = greps(&mut editor);
    assert_eq!(
        again.iter().map(|a| a.pattern.as_str()).collect::<Vec<_>>(),
        ["rank"]
    );
    assert_eq!(rows(&editor), Vec::<String>::new());
    assert!(answer(&mut editor, &again[0], three()[2..].to_vec(), true));
    assert_eq!(rows(&editor), ["a.rs  2:1  rank"]);
    keys(&mut editor, "ret space f");
    editor.take_requests();
    keys(&mut editor, "C-up");
    assert_eq!(picker(&editor).query(), "");
    keys(&mut editor, "esc space /");
    keys(&mut editor, "C-up");
    assert_eq!(picker(&editor).query(), "rank");
}

#[test]
fn colon_grep_opens_with_the_text_searched() {
    let mut editor = editor();
    type_text(&mut editor, ":");
    type_text(&mut editor, "grep fn main");
    keys(&mut editor, "ret");
    assert!(matches!(picker(&editor).kind(), PickerKind::Grep { .. }));
    assert_eq!(picker(&editor).query(), "fn main");
    let asked = greps(&mut editor);
    assert_eq!(
        asked.iter().map(|a| a.pattern.as_str()).collect::<Vec<_>>(),
        ["fn main"]
    );
}

#[test]
fn the_cap_shows_in_the_count() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "x");
    assert!(editor.grep_result(
        asked.picker,
        asked.search,
        GrepAnswer::Matches {
            matches: three(),
            done: true,
            capped: true
        }
    ));
    assert_eq!(picker(&editor).note(), Some("3+ in 2 files"));
}

#[test]
fn title_parts_mark_the_options_on() {
    let part = |text: &str, on| TitlePart {
        text: text.to_owned(),
        on,
    };
    let mut editor = editor();
    keys(&mut editor, "space / A-w");
    assert_eq!(
        picker(&editor).title(),
        Some(vec![
            part("Grep", None),
            part(".*", Some(false)),
            part("Aa", Some(false)),
            part("ab", Some(true)),
        ])
    );
}

fn spot_at(editor: &Editor, row: usize) -> Option<Where> {
    match &picker(editor).row(row)?.0.target {
        Target::Spot(spot) => Some(spot.at().clone()),
        _ => None,
    }
}

#[test]
fn shift_alt_j_and_k_go_to_the_first_match_of_the_next_and_previous_file() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    let mut matches = three();
    matches.push(found("/w/c.rs", 2, "rank", 0..4));
    assert!(answer(&mut editor, &asked, matches, true));
    assert_eq!(
        rows(&editor),
        [
            "a.rs  2:1  rank",
            "a.rs  10:13  let r = rank(x);",
            "b.rs  5:4  fn rank() {}",
            "c.rs  3:1  rank"
        ]
    );
    assert_eq!(picker(&editor).selected(), Some(2));
    keys(&mut editor, "up");
    assert_eq!(picker(&editor).selected(), Some(1));
    keys(&mut editor, "A-J");
    assert_eq!(picker(&editor).selected(), Some(2));
    keys(&mut editor, "A-J A-J");
    assert_eq!(picker(&editor).selected(), Some(0));
    keys(&mut editor, "down A-K");
    assert_eq!(picker(&editor).selected(), Some(3));
}

#[test]
fn a_file_opened_while_matches_come_is_one_file_with_its_closed_rows() {
    let mut editor = editor();
    keys(&mut editor, "space /");
    let asked = search(&mut editor, "rank");
    assert!(answer(
        &mut editor,
        &asked,
        vec![found("/w/a.rs", 1, "rank", 0..4)],
        false
    ));
    let doc = open(&mut editor, "/w/a.rs", "one\nrank\nrank\n");
    assert!(editor.picker().is_some());
    assert!(answer(
        &mut editor,
        &asked,
        vec![
            found("/w/a.rs", 2, "rank", 0..4),
            found("/w/b.rs", 4, "fn rank() {}", 3..7),
        ],
        true
    ));
    assert!(matches!(spot_at(&editor, 0), Some(Where::Closed { .. })));
    assert_eq!(spot_at(&editor, 1), Some(Where::Open(doc)));
    assert_eq!(picker(&editor).selected(), Some(0));
    keys(&mut editor, "A-J");
    assert_eq!(picker(&editor).selected(), Some(2));
    keys(&mut editor, "A-J");
    assert_eq!(picker(&editor).selected(), Some(0));
}

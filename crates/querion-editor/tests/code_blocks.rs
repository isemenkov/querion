use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Instant;

use proptest::prelude::*;
use querion_core::{ChangeSet, Edit, Rope, Selection, Transaction};
use querion_editor::{
    Block, BlockSource, CodeBlock, CodeBlocks, Editor, MAX_GAP, Measure, Mode, ROW_UNITS, Request,
    Top, VirtualRow, cursor_position,
};

use crate::common::{file_editor, parse_trees, run, setup};

const JSON: &str = "{\n    \"a\": [\n        {\n            \"y\": 1\n        }\n    ], \"b\": [\n        2\n    ]\n}\n";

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
fn json_blocks_nest_by_distinct_line_ranges() {
    let editor = file_editor(Mode::Normal, "#[|{]#\"a\": [1]}\n", "/p/a.json");
    assert!(blocks(&editor, 0..2).blocks.is_empty());
    let editor = json_editor();
    assert_eq!(
        shown(&blocks(&editor, 0..10)),
        [(0, 8, 1, 0), (1, 5, 2, 4), (2, 4, 3, 8), (5, 7, 2, 4)]
    );
}

#[test]
fn the_cursor_block_is_the_one_a_header_opens_and_its_closer_closes() {
    let mut editor = json_editor();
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
    let mut editor = json_editor();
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
    let mut editor = json_editor();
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
        querion_core::Rope::from_str(JSON),
        Some(std::path::PathBuf::from("/p/a.json")),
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
    let mut editor = json_editor();
    assert!(editor.code_blocks_on());
    run(&mut editor, "toggle_code_blocks", 1, Instant::now());
    assert!(!editor.code_blocks_on());
    assert_eq!(editor.message(), Some("code blocks off"));
    assert_eq!(blocks(&editor, 0..9), CodeBlocks::default());
    run(&mut editor, "toggle_code_blocks", 1, Instant::now());
    assert_eq!(editor.message(), Some("code blocks on"));
    assert_eq!(blocks(&editor, 0..9).blocks.len(), 4);
}

fn json_editor() -> Editor {
    let marked = format!("#[|{}]#{}", &JSON[..1], &JSON[1..]);
    file_editor(Mode::Normal, &marked, "/p/a.json")
}

fn gaps(editor: &Editor, lines: usize) -> Vec<(usize, usize, usize)> {
    let layout = editor
        .view_rows(editor.focused())
        .unwrap_or_else(|err| panic!("{err}"));
    (0..lines).map(|line| layout.gap(Top::line(line))).collect()
}

#[test]
fn gaps_open_where_blocks_start_and_end() {
    let editor = json_editor();
    assert_eq!(
        gaps(&editor, 10),
        [
            (0, 0, 1),
            (0, 0, 1),
            (0, 0, 1),
            (0, 0, 0),
            (0, 0, 0),
            (1, 1, 1),
            (0, 0, 0),
            (0, 0, 0),
            (1, 0, 0),
            (1, 0, 0)
        ],
        "the a array ends above the b array, a separator between them"
    );
}

#[test]
fn consecutive_siblings_get_a_separator_and_parents_and_children_none() {
    let source = "[
    1
]
[
    [
        2
    ]
]
";
    let editor = file_editor(
        Mode::Normal,
        &format!("#[|{}]#{}", &source[..1], &source[1..]),
        "/p/a.json",
    );
    assert_eq!(
        gaps(&editor, 9),
        [
            (0, 0, 1),
            (0, 0, 0),
            (0, 0, 0),
            (1, 1, 1),
            (0, 0, 1),
            (0, 0, 0),
            (0, 0, 0),
            (1, 0, 0),
            (1, 0, 0)
        ]
    );
}

#[test]
fn siblings_by_indentation_get_a_separator() {
    let editor = setup(
        Mode::Normal,
        "#[|a]#:
  b
c:
  d
  e:
    f
  g:
    h
",
    );
    assert_eq!(
        gaps(&editor, 9),
        [
            (0, 0, 1),
            (0, 0, 0),
            (1, 1, 1),
            (0, 0, 0),
            (0, 0, 1),
            (0, 0, 0),
            (1, 1, 1),
            (0, 0, 0),
            (2, 0, 0)
        ]
    );
}

#[test]
fn a_boundary_holds_two_units_at_most_and_one_of_each_kind() {
    let closed = "[\n    [\n        [\n            1\n        ]]]\n2\n";
    let editor = file_editor(
        Mode::Normal,
        &format!("#[|{}]#{}", &closed[..1], &closed[1..]),
        "/p/a.json",
    );
    assert_eq!(gaps(&editor, 6)[5], (MAX_GAP, 0, 0));
    let reopened = format!("{}[\n    3\n]\n", &closed[..closed.len() - 2]);
    let editor = file_editor(
        Mode::Normal,
        &format!("#[|{}]#{}", &reopened[..1], &reopened[1..]),
        "/p/a.json",
    );
    assert_eq!(gaps(&editor, 6)[5], (1, 1, 1));
}

#[test]
fn a_blocks_gap_lies_below_the_virtual_rows_above_its_first_line() {
    let mut editor = json_editor();
    let view = editor.focused();
    let block = Block {
        line: 1,
        rows: vec![VirtualRow::default(); 2],
    };
    assert_eq!(
        editor.set_blocks(view, BlockSource::Test, vec![block]),
        Ok(())
    );
    let layout = editor.view_rows(view).unwrap_or_else(|err| panic!("{err}"));
    let gap = |skip| layout.gap(Top { line: 1, skip });
    assert_eq!([gap(0), gap(1), gap(2)], [(0, 0, 0), (0, 0, 0), (0, 0, 1)]);
    let layout = editor.view_rows(view).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(layout.gap(Top { line: 5, skip: 0 }), (1, 1, 1));
}

#[test]
fn no_gap_inside_a_wrapped_line() {
    let long = format!("[\n    \"{}\"\n]\n", "a ".repeat(40));
    let mut editor = file_editor(
        Mode::Normal,
        &format!("#[|{}]#{}", &long[..1], &long[1..]),
        "/p/a.json",
    );
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 20, 20), Ok(()));
    assert_eq!(editor.set_view_width(view, 201.0), Ok(()));
    editor.set_measure(Measure::cells(10.0, 4));
    editor.set_soft_wrap(true);
    let layout = editor.view_rows(view).unwrap_or_else(|err| panic!("{err}"));
    assert!(layout.parts(1) > 2);
    let first = layout.line_row(0, 0);
    assert_eq!(layout.gap(first), (0, 0, 1));
    for part in 0..layout.parts(1) {
        assert_eq!(
            layout.gap(layout.line_row(1, part)),
            (0, 0, 0),
            "part {part}"
        );
    }
    assert_eq!(layout.gap(layout.line_row(2, 0)), (0, 0, 0));
    assert_eq!(layout.gap(layout.line_row(3, 0)), (1, 0, 0));
}

#[test]
fn code_blocks_off_leave_no_gaps() {
    let mut editor = json_editor();
    editor.set_code_blocks(false);
    assert!(gaps(&editor, 10).iter().all(|&gap| gap == (0, 0, 0)));
}

#[test]
fn unit_walks_count_the_gaps_but_the_first_rows() {
    let editor = json_editor();
    let layout = editor
        .view_rows(editor.focused())
        .unwrap_or_else(|err| panic!("{err}"));
    let row = |line| Top::line(line);
    assert_eq!(layout.units(row(3)), ROW_UNITS);
    assert_eq!(layout.units(row(5)), ROW_UNITS + 3);
    assert_eq!(layout.units_between(row(0), row(2)), 3 * ROW_UNITS + 2);
    assert_eq!(layout.units_between(row(1), row(0)), 0);
    assert_eq!(layout.forward_units(row(0), 3 * ROW_UNITS + 1), row(1));
    assert_eq!(layout.forward_units(row(0), 3 * ROW_UNITS + 2), row(2));
    assert_eq!(layout.forward_units(row(3), 3 * ROW_UNITS + 1), row(4));
    assert_eq!(layout.forward_units(row(3), 3 * ROW_UNITS + 2), row(4));
    assert_eq!(layout.forward_units(row(3), 3 * ROW_UNITS + 3), row(5));
    assert_eq!(layout.forward_units(row(3), 1), row(3));
    assert_eq!(layout.backward_units(row(6), 2 * ROW_UNITS - 1), row(6));
    assert_eq!(layout.backward_units(row(6), 2 * ROW_UNITS), row(5));
    assert_eq!(layout.backward_units(row(5), 2 * ROW_UNITS + 2), row(5));
    assert_eq!(layout.backward_units(row(5), 2 * ROW_UNITS + 3), row(4));
    assert_eq!(layout.backward_units(row(2), 99), row(0));
    assert_eq!(layout.fitting(row(0), 3), 2);
    assert_eq!(layout.fitting(row(6), 3), 2);
    assert_eq!(layout.fitting(row(6), 4), 3);
    assert_eq!(layout.fitting(row(6), 0), 0);
}

#[test]
fn the_cursor_stays_on_screen_with_the_gaps_above_it() {
    let mut editor = json_editor();
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 5, 80), Ok(()));
    let text = editor.focused_document().text().clone();
    for line in 0..9 {
        let pos = text.line_to_char(line);
        assert_eq!(editor.set_selection(view, Selection::point(pos)), Ok(()));
        let layout = editor.view_rows(view).unwrap_or_else(|err| panic!("{err}"));
        let top = layout.clamp(editor.focused_view().anchor());
        let row = layout.row_of_pos(pos);
        assert!(top <= row, "line {line}");
        assert!(
            layout.units_between(top, row) <= 5 * ROW_UNITS,
            "line {line}: top {top:?}"
        );
    }
}

#[test]
fn turning_code_blocks_off_keeps_the_cursor_on_screen() {
    let mut editor = json_editor();
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 4, 80), Ok(()));
    let pos = editor.focused_document().text().line_to_char(7);
    assert_eq!(editor.set_selection(view, Selection::point(pos)), Ok(()));
    editor.set_code_blocks(false);
    let layout = editor.view_rows(view).unwrap_or_else(|err| panic!("{err}"));
    let top = layout.clamp(editor.focused_view().anchor());
    assert!(layout.units_between(top, layout.row_of_pos(pos)) <= 4 * ROW_UNITS);
}

proptest! {
    #[test]
    fn the_cursor_and_its_scroll_off_fit_the_view_with_gaps(
        depths in prop::collection::vec(0..5_usize, 1..60),
        height in 1..20_usize,
        line in any::<usize>(),
    ) {
        let text: String = depths
            .iter()
            .flat_map(|&depth| ["    ".repeat(depth), "x\n".to_owned()])
            .collect();
        let mut editor = Editor::with_builtin_commands();
        let doc = editor.open_document(querion_core::Rope::from_str(&text), None);
        let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        prop_assert_eq!(editor.set_view_size(view, height, 80), Ok(()));
        let line = line % depths.len();
        let pos = editor.focused_document().text().line_to_char(line);
        prop_assert_eq!(editor.set_selection(view, Selection::point(pos)), Ok(()));
        let layout = editor.view_rows(view).unwrap_or_else(|err| panic!("{err}"));
        let text = layout.text();
        let row = layout.row_of_pos(cursor_position(text, editor.focused_view().selection().primary()));
        let top = layout.clamp(editor.focused_view().anchor());
        prop_assert!(top <= row);
        let units = height * ROW_UNITS;
        prop_assert!(layout.units_between(top, row) <= units);
        let off = 3.min(height.saturating_sub(1) / 2);
        if top != layout.first() {
            prop_assert!(layout.backward(row, off) >= top);
        }
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % (n.max(1) as u64)).unwrap_or(0)
    }
}

/// About `lines` lines of braces, brackets and colon blocks up to four
/// deep, with blank lines and `}, {` among them, often back at the top.
fn program(rng: &mut Rng, lines: usize) -> String {
    let mut out = String::new();
    let mut open: Vec<&str> = Vec::new();
    for _ in 0..lines {
        let pad = "    ".repeat(open.len());
        let roll = rng.below(20);
        if roll < 4 && open.len() < 4 {
            let (head, close) =
                [("{", "}"), ("[", "]"), ("block:", ""), ("\"a\": {", "}")][rng.below(4)];
            let _ = writeln!(out, "{pad}{head}");
            open.push(close);
        } else if roll < 9 && !open.is_empty() {
            let close = open.pop().unwrap_or_default();
            let pad = "    ".repeat(open.len());
            if close == "}" && rng.below(3) == 0 {
                let _ = writeln!(out, "{pad}}}, {{");
                open.push("}");
            } else if !close.is_empty() {
                let _ = writeln!(out, "{pad}{close}");
            }
        } else if roll < 10 {
            out.push('\n');
        } else {
            let _ = writeln!(out, "{pad}\"c\": [1, 2],");
        }
    }
    while let Some(close) = open.pop() {
        if !close.is_empty() {
            let _ = writeln!(out, "{}{close}", "    ".repeat(open.len()));
        }
    }
    out
}

fn paste(rng: &mut Rng) -> String {
    (0..10)
        .map(|_| {
            let pad = " ".repeat(rng.below(5) * 2);
            match rng.below(4) {
                0 => format!("{pad}\"b\": [\n"),
                1 => format!("{pad}]\n"),
                2 => "\n".to_owned(),
                _ => format!("{pad}3,\n"),
            }
        })
        .collect()
}

/// A char, a backspace, a line break, a paste, a whole line deleted,
/// an indent added or taken, a `}` line or ` {` on one line.
fn random_edit(rng: &mut Rng, text: &Rope, line: usize) -> Edit {
    let start = text.line_to_char(line);
    let body = text.line(line).chars().take_while(|&c| c != '\n').count();
    let end = start + body;
    let next = (end + 1).min(text.len_chars());
    match rng.below(10) {
        0 => Edit::insert(end, "x"),
        1 if body > 0 => Edit::delete(end - 1, end),
        2 => Edit::insert(end, "\n"),
        3 => Edit::insert(start, paste(rng)),
        4 if next > start => Edit::delete(start, next),
        5 => Edit::insert(start, "  "),
        6 if body > 0 && text.char(start) == ' ' => Edit::delete(start, start + 1),
        7 => Edit::insert(start, "}\n"),
        8 => Edit::insert(end, " {"),
        _ => Edit::insert(end, ";"),
    }
}

/// One edit at a random line, or one at each of two to four lines for
/// several cursors.
fn random_edits(rng: &mut Rng, text: &Rope) -> Vec<Edit> {
    let count = if rng.below(4) == 0 {
        2 + rng.below(3)
    } else {
        1
    };
    let mut lines: Vec<usize> = (0..count).map(|_| rng.below(text.len_lines())).collect();
    lines.sort_unstable();
    lines.dedup();
    lines
        .into_iter()
        .map(|line| random_edit(rng, text, line))
        .collect()
}

fn walk_editor(text: &str, path: &str) -> Editor {
    let mut editor = file_editor(Mode::Normal, "#[|]#", "/p/scratch.txt");
    let scratch = editor.focused_view().document();
    let document = editor.open_document(Rope::from_str(text), Some(path.into()));
    editor
        .open_view(document)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .close_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    parse_trees(&mut editor);
    editor
}

fn apply(editor: &mut Editor, edits: &[Edit]) {
    let view = editor.focused();
    let len = editor.focused_document().text().len_chars();
    let changes =
        ChangeSet::from_edits(len, edits.iter().cloned()).unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
}

/// Gives the editor the tree of the last parse it asked for.
fn parse_last(editor: &mut Editor) {
    let asked = editor
        .take_requests()
        .into_iter()
        .rev()
        .find_map(|request| match request {
            Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } => Some((document, version, grammar, text, old)),
            _ => None,
        });
    let Some((document, version, grammar, text, old)) = asked else {
        return;
    };
    let tree =
        querion_syntax::parse(grammar, &text, old.as_ref()).unwrap_or_else(|| panic!("no tree"));
    let changed = old
        .as_ref()
        .map(|old| querion_syntax::changed_bytes(old, &tree));
    assert!(
        editor
            .parse_result(document, version, tree, changed)
            .is_ok()
    );
}

type Answers = (Vec<(usize, usize, usize)>, Vec<CodeBlocks>);

/// Every line's gap and the blocks of windows over the document.
fn answers(editor: &Editor) -> Answers {
    let lines = editor.focused_document().text().len_lines();
    let windows = (0..lines)
        .step_by(29)
        .map(|start| editor.code_blocks(editor.focused(), start..start + 50))
        .collect();
    (gaps(editor, lines), windows)
}

/// What the screen around `line` and a screen far from it read.
fn touch(editor: &Editor, line: usize, far: usize) {
    let layout = editor
        .view_rows(editor.focused())
        .unwrap_or_else(|err| panic!("{err}"));
    let len = editor.focused_document().text().len_lines();
    for at in (line.saturating_sub(50)..line + 50).chain(far..far + 50) {
        let _ = layout.gap(Top::line(at.min(len - 1)));
    }
    let _ = editor.code_blocks(editor.focused(), line.saturating_sub(50)..line + 50);
}

/// The editor's answers equal those of an editor given the same edits
/// and trees with its kept edges dropped before each look.
fn assert_fresh(kept: &Editor, fresh: &mut Editor, at: &str) {
    fresh.set_code_blocks(false);
    fresh.set_code_blocks(true);
    let (gaps, windows) = answers(kept);
    let (fresh_gaps, fresh_windows) = answers(fresh);
    for (line, (got, want)) in gaps.iter().zip(&fresh_gaps).enumerate() {
        assert_eq!(got, want, "gap of line {line}, {at}");
    }
    for (n, (got, want)) in windows.iter().zip(&fresh_windows).enumerate() {
        assert_eq!(got, want, "window {n}, {at}");
    }
}

fn edge_walk(path: &str, seed: u64) {
    let mut rng = Rng(seed);
    let text = program(&mut rng, 300);
    let mut kept = walk_editor(&text, path);
    let mut fresh = walk_editor(&text, path);
    touch(&kept, 150, 0);
    let mut pending = 0;
    for step in 0..100 {
        let edits = random_edits(&mut rng, kept.focused_document().text());
        apply(&mut kept, &edits);
        apply(&mut fresh, &edits);
        let len = kept.focused_document().text().len_lines();
        let line = kept.focused_document().text().char_to_line(
            edits[0]
                .from
                .min(kept.focused_document().text().len_chars()),
        );
        touch(&kept, line, rng.below(len));
        assert_fresh(
            &kept,
            &mut fresh,
            &format!("{path} seed {seed} after edit {step} {edits:?}"),
        );
        pending += 1;
        if pending >= 3 || rng.below(2) == 0 {
            pending = 0;
            parse_last(&mut kept);
            parse_last(&mut fresh);
            assert_fresh(&kept, &mut fresh, &format!("{path} after parse {step}"));
        } else {
            let _ = kept.take_requests();
            let _ = fresh.take_requests();
        }
    }
}

#[test]
fn kept_edges_match_fresh_ones_with_a_tree() {
    for seed in 1u64..=3 {
        edge_walk("/p/a.json", seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
    }
}

#[test]
fn kept_edges_match_fresh_ones_by_indentation() {
    for seed in 1u64..=3 {
        edge_walk("/p/a.txt", seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
    }
}

#[test]
fn a_reload_maps_the_edges_through_its_changes() {
    let mut rng = Rng(7);
    let text = program(&mut rng, 300);
    for path in ["/p/a.json", "/p/a.txt"] {
        let mut kept = walk_editor(&text, path);
        let mut fresh = walk_editor(&text, path);
        touch(&kept, 150, 0);
        let other = program(&mut rng, 280);
        for editor in [&mut kept, &mut fresh] {
            let document = editor.focused_view().document();
            let doc = editor.focused_document();
            let (len, version) = (doc.text().len_chars(), doc.version());
            let half = other.len() / 2;
            let changes = ChangeSet::from_edits(len, [Edit::replace(len / 2, len, &other[half..])])
                .unwrap_or_else(|err| panic!("{err}"));
            let mut new = doc.text().clone();
            changes
                .apply(&mut new)
                .unwrap_or_else(|err| panic!("{err}"));
            let file = querion_editor::FileText::new(new);
            assert_eq!(editor.reload(document, version, &changes, &file), Ok(true));
            parse_last(editor);
        }
        assert_fresh(&kept, &mut fresh, &format!("{path} reloaded"));
    }
}

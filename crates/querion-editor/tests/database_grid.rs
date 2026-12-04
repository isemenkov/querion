use std::path::{Path, PathBuf};
use std::time::Instant;

use proptest::prelude::*;
use querion_config::{Key, KeyCode, Modifiers, keymap};
use querion_core::{Range, Selection};
use querion_db_protocol::{Cell, Class, Column, FromHelper, Origin, RunId};
use querion_editor::database_grid::{
    BYTE_CAP, CopyFormat, Grid, MAX_WIDTH, MIN_WIDTH, ROW_CAP, SEPARATOR, copy, shown, width_of,
};
use querion_editor::{DocumentId, Editor, Invocation, KeyPress, Keymap, Request};

const RUN: RunId = RunId(1);

fn column(name: &str, class: Class) -> Column {
    Column::new(name, "", class, None)
}

fn text(value: &str) -> Cell {
    Cell::text(value.as_bytes())
}

fn grid(columns: Vec<Column>, rows: Vec<Vec<Cell>>) -> (Grid, String) {
    let (grid, text, _) = Grid::new(columns, rows, "select *\nfrom t");
    (grid, text)
}

#[test]
fn an_empty_result_has_columns_and_no_text() {
    let (grid, text) = grid(vec![column("id", Class::Number)], Vec::new());
    assert_eq!(text, "");
    assert_eq!((grid.len(), grid.widths()), (0, &[3][..]));
    assert_eq!(grid.statement(), "select *");
    let (grid, text) = grid_without_columns();
    assert_eq!(text, "\n");
    assert_eq!(grid.column_at(0, 0), None);
    assert_eq!(grid.nulls(0), Vec::<std::ops::Range<usize>>::new());
}

fn grid_without_columns() -> (Grid, String) {
    grid(Vec::new(), vec![Vec::new(), Vec::new()])
}

#[test]
fn null_is_drawn_apart_from_the_text_null() {
    let (grid, text) = grid(
        vec![column("a", Class::Text), column("n", Class::Number)],
        vec![
            vec![Cell::Null, text("NULL")],
            vec![text("NULL"), Cell::Null],
        ],
    );
    assert_eq!(text, "NULL │ NULL\nNULL │ NULL");
    assert_eq!(grid.nulls(0), vec![0..4]);
    assert_eq!(grid.nulls(1), vec![7..11]);
}

#[test]
fn numbers_align_right_and_widths_keep_their_bounds() {
    let long = "x".repeat(60);
    let (grid, text) = grid(
        vec![
            column("n", Class::Number),
            column("t", Class::Text),
            column("a_long_name", Class::Text),
        ],
        vec![vec![text("7"), text(&long), text("")]],
    );
    assert_eq!(grid.widths(), [MIN_WIDTH, MAX_WIDTH, 11]);
    let cut = format!("{}…", "x".repeat(MAX_WIDTH - 1));
    assert_eq!(text, format!("  7 │ {cut} │            "));
    assert_eq!(grid.header(2).as_deref(), Some("a_long_name"));
}

#[test]
fn control_chars_show_on_their_line() {
    let (_, text) = grid(
        vec![column("a", Class::Text)],
        vec![vec![text("a\nb\r\nc\td\u{1}")]],
    );
    assert_eq!(text, "a⏎b⏎c→d·");
}

#[test]
fn wide_text_pads_by_its_cells_and_keeps_its_offsets() {
    let rows = vec![
        vec![text("日本"), text("x")],
        vec![text("e\u{301}"), text("y")],
        vec![text("🦀"), text("z")],
        vec![text("ab"), text("w")],
    ];
    let (grid, text) = grid(
        vec![column("a", Class::Text), column("b", Class::Text)],
        rows,
    );
    let lines: Vec<&str> = text.lines().collect();
    for line in &lines {
        let (cell, rest) = line.split_once(SEPARATOR).unwrap_or_default();
        assert_eq!(width_of(cell), 4, "{line:?}");
        assert_eq!(rest.trim_end().chars().count(), 1);
    }
    for (row, line) in lines.iter().enumerate() {
        let span = grid.cell_span(row, 1).unwrap_or_default();
        let chars: String = line.chars().skip(span.start).take(span.len()).collect();
        assert_eq!(chars.trim_end().len(), 1, "{line:?}");
    }
    assert_eq!(grid.column_at(0, 3), Some(0));
    assert_eq!(grid.column_at(0, 5), Some(1));
}

#[test]
fn binary_cells_show_their_head_and_size() {
    assert_eq!(shown(&Cell::bytes(&[0, 255])), "0x00ff");
    assert_eq!(
        shown(&Cell::Bytes {
            head: vec![2; 16],
            full: Some(5000),
        }),
        "0x02020202020202020202020202020202… (5000 bytes)"
    );
}

#[test]
fn rows_stop_at_the_cap() {
    let (mut grid, _) = grid(vec![column("a", Class::Text)], Vec::new());
    let (_, capped) = grid.append(vec![vec![Cell::Null]; ROW_CAP - 1]);
    assert!(!capped);
    let (text, capped) = grid.append(vec![vec![Cell::Null]; 3]);
    assert!(capped);
    assert_eq!(grid.len(), ROW_CAP);
    assert_eq!(text, "\nNU…");
    let (mut grid, _) = self::grid(vec![column("a", Class::Text)], Vec::new());
    let (_, capped) = grid.append(vec![vec![half_cap()], vec![half_cap()], vec![half_cap()]]);
    assert!(capped);
    assert_eq!(grid.len(), 2);
}

/// A cell weighing half `BYTE_CAP`: its zeroed bytes are never touched,
/// as a cell shows only their first few, so it costs no time to build.
fn half_cap() -> Cell {
    Cell::Bytes {
        head: vec![0; BYTE_CAP / 2],
        full: None,
    }
}

fn shown_cell() -> impl Strategy<Value = Cell> {
    prop_oneof![
        Just(Cell::Null),
        "[a-z日é\u{301}🦀\t\n ]{0,50}".prop_map(|text| Cell::Text { text, full: None }),
        prop::collection::vec(any::<u8>(), 0..30).prop_map(|head| Cell::Bytes { head, full: None }),
    ]
}

proptest! {
    #[test]
    fn cells_hold_their_shown_text_and_tile_the_line(
        rows in prop::collection::vec(prop::collection::vec(shown_cell(), 3), 1..6),
        number in any::<bool>(),
    ) {
        let class = if number { Class::Number } else { Class::Text };
        let columns = vec![column("a", class), column("b", Class::Text), column("c", class)];
        let (grid, text) = grid(columns, rows.clone());
        for (row, line) in text.split('\n').enumerate() {
            let chars: Vec<char> = line.chars().collect();
            let mut covered = 0;
            for (column, cell_value) in rows[row].iter().enumerate() {
                let span = grid.cell_span(row, column).unwrap_or_default();
                prop_assert_eq!(span.start, covered + if column > 0 { 3 } else { 0 });
                let cell: String = chars[span.clone()].iter().collect();
                prop_assert_eq!(width_of(&cell), grid.widths()[column]);
                let value = shown(cell_value);
                if width_of(&value) <= grid.widths()[column] {
                    prop_assert_eq!(cell.trim_matches(' '), value.trim_matches(' '));
                } else {
                    prop_assert!(cell.trim_end().ends_with('…'));
                }
                for at in span.clone() {
                    prop_assert_eq!(grid.column_at(row, at), Some(column));
                }
                covered = span.end;
            }
            prop_assert_eq!(covered, chars.len());
        }
    }
}

#[test]
fn copies_quote_what_needs_it() {
    let (grid, _) = grid(
        vec![column("a,b", Class::Text), column("c", Class::Text)],
        vec![
            vec![text("x\ty"), text("say \"hi\"")],
            vec![Cell::Null, text("1,2\n3")],
        ],
    );
    let all = |_, _| true;
    assert_eq!(
        copy(&grid, &[0, 1], &[0, 1], all, CopyFormat::Tsv, true).as_deref(),
        Ok("a,b\tc\n\"x\ty\"\t\"say \"\"hi\"\"\"\n\t\"1,2\n3\"")
    );
    assert_eq!(
        copy(&grid, &[0, 1], &[0, 1], all, CopyFormat::Csv, true).as_deref(),
        Ok("\"a,b\",c\r\nx\ty,\"say \"\"hi\"\"\"\r\n,\"1,2\n3\"")
    );
    let corner = |row, column| (row, column) == (1, 1);
    assert_eq!(
        copy(&grid, &[0, 1], &[0, 1], corner, CopyFormat::Tsv, false).as_deref(),
        Ok("\t\n\t\"1,2\n3\"")
    );
}

#[test]
fn a_value_the_helper_cut_is_not_copied() {
    let (grid, _) = grid(
        vec![column("body", Class::Text), column("raw", Class::Binary)],
        vec![vec![
            Cell::Text {
                text: "a".to_owned(),
                full: Some(3 << 20),
            },
            Cell::Bytes {
                head: vec![1],
                full: Some(9000),
            },
        ]],
    );
    let all = |_, _| true;
    assert_eq!(
        copy(&grid, &[0], &[0], all, CopyFormat::Tsv, false),
        Err("body is longer than 64 KiB; export it".to_owned())
    );
    assert_eq!(
        copy(&grid, &[0], &[1], all, CopyFormat::Tsv, false),
        Err("raw is longer than 4 KiB; export it".to_owned())
    );
}

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let user = keymap::parse("", Path::new("keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
    editor.take_requests();
    editor
}

fn run(editor: &mut Editor, name: &str) {
    editor
        .run(name, Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{name}: {err}"));
}

fn run_n(editor: &mut Editor, name: &str, count: usize) {
    let mut invocation = Invocation::new(Instant::now());
    invocation.count = std::num::NonZeroUsize::new(count);
    editor
        .run(name, invocation)
        .unwrap_or_else(|err| panic!("{name}: {err}"));
}

fn key(editor: &mut Editor, text: &str) {
    for part in text.split(' ') {
        let key = Key::parse(part).unwrap_or_else(|err| panic!("{err}"));
        editor
            .key(&KeyPress::new(key), Instant::now())
            .unwrap_or_else(|err| panic!("{text}: {err}"));
    }
}

fn type_text(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let press = KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        };
        editor
            .key(&press, Instant::now())
            .unwrap_or_else(|err| panic!("{c}: {err}"));
    }
}

/// A result of `columns` with `rows` shown, `more` waiting or not.
fn shown_result(columns: Vec<Column>, rows: Vec<Vec<Cell>>, more: bool) -> (Editor, DocumentId) {
    let mut editor = editor();
    run(&mut editor, "database_open");
    type_text(&mut editor, "shop.db");
    key(&mut editor, "ret");
    run(&mut editor, "database_statement");
    type_text(&mut editor, "select * from t");
    key(&mut editor, "ret");
    editor.take_requests();
    editor.database_message(FromHelper::Columns { run: RUN, columns });
    editor.database_message(FromHelper::Rows {
        run: RUN,
        rows,
        more,
    });
    let document = editor.focused_view().document();
    (editor, document)
}

fn people() -> (Editor, DocumentId) {
    let key = Origin {
        schema: "main".to_owned(),
        table: "t".to_owned(),
        column: "id".to_owned(),
        key: true,
    };
    shown_result(
        vec![
            Column::new("id", "", Class::Number, Some(key)),
            column("name", Class::Text),
            column("note", Class::Text),
        ],
        vec![
            vec![text("1"), text("ann"), Cell::Null],
            vec![text("2"), text("bob"), text("a, b")],
            vec![text("3"), text("cy"), text("{\"k\": [1]}")],
        ],
        false,
    )
}

fn selected(editor: &Editor) -> Vec<String> {
    let text = editor.focused_document().text().slice(..);
    editor
        .focused_view()
        .selection()
        .ranges()
        .iter()
        .map(|range| text.slice(range.from()..range.to()).to_string())
        .collect()
}

fn clipboard(editor: &Editor) -> String {
    editor
        .registers()
        .get('+')
        .unwrap_or_default()
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn select(editor: &mut Editor, ranges: Vec<Range>) {
    let view = editor.focused();
    let selection = Selection::new(ranges, 0).unwrap_or_else(|err| panic!("{err:?}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
}

#[test]
fn the_grid_breadcrumbs_name_the_connection_and_the_statement() {
    let (editor, _) = people();
    let crumbs = editor.breadcrumbs(editor.focused());
    assert_eq!(crumbs.as_ref().map(|c| c.file.as_str()), Some("shop.db"));
    assert_eq!(
        crumbs.map(|c| c.symbols.iter().map(|s| s.name.clone()).collect::<Vec<_>>()),
        Some(vec!["select * from t".to_owned()])
    );
}

#[test]
fn the_grid_breadcrumbs_say_read_only_and_their_statement_opens_nothing() {
    let (mut editor, _) = people();
    let view = editor.focused();
    let crumbs = editor.breadcrumbs(view);
    assert_eq!(crumbs.map(|c| c.read_only), Some(true));
    assert_eq!(
        editor.click_breadcrumb(
            view,
            querion_editor::BreadcrumbPart::Symbol(0),
            Instant::now()
        ),
        Ok(true)
    );
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), None);
}

#[test]
fn cell_keys_select_whole_cells() {
    let (mut editor, _) = people();
    key(&mut editor, "tab");
    assert_eq!(selected(&editor), ["ann "]);
    key(&mut editor, "J");
    assert_eq!(selected(&editor), ["bob "]);
    run_n(&mut editor, "database_cell_next", 2);
    assert_eq!(selected(&editor), ["   3"]);
    key(&mut editor, "S-tab");
    assert_eq!(selected(&editor), ["a, b      "]);
    run_n(&mut editor, "database_cell_up", 5);
    assert_eq!(selected(&editor), ["NULL      "]);
    assert_eq!(editor.grid_column(editor.focused()), Some(2));
}

#[test]
fn rows_and_columns_are_selected_whole() {
    let (mut editor, document) = people();
    key(&mut editor, "J x");
    assert_eq!(selected(&editor), ["   2 │ bob  │ a, b      "]);
    select(&mut editor, vec![Range::new(18, 19), Range::new(30, 31)]);
    key(&mut editor, "x");
    assert_eq!(selected(&editor).len(), 2);
    select(&mut editor, vec![Range::new(26, 27)]);
    key(&mut editor, "X");
    assert_eq!(selected(&editor), ["   1", "   2", "   3"]);
    assert_eq!(editor.focused_view().selection().primary_index(), 1);
    assert!(editor.database_grid(document).is_some());
}

#[test]
fn copies_take_the_cells_the_selections_touch() {
    let (mut editor, _) = people();
    key(&mut editor, "tab");
    select(&mut editor, vec![Range::new(7, 9)]);
    key(&mut editor, "y");
    assert_eq!(clipboard(&editor), "ann");
    assert_eq!(editor.message(), Some("copied 1 cell"));
    key(&mut editor, "J J x");
    key(&mut editor, "A-Y");
    assert_eq!(
        clipboard(&editor),
        "id,name,note\r\n3,cy,\"{\"\"k\"\": [1]}\""
    );
    select(&mut editor, vec![Range::new(0, 1)]);
    key(&mut editor, "X");
    key(&mut editor, "Y");
    assert_eq!(clipboard(&editor), "1\r\n2\r\n3");
    assert_eq!(editor.message(), Some("copied 3 cells"));
    let text = editor.focused_document().text().slice(..);
    let (a, b) = (text.line_to_char(0), text.line_to_char(1));
    select(
        &mut editor,
        vec![Range::new(a + 14, a + 16), Range::new(b, b + 1)],
    );
    key(&mut editor, "A-y");
    assert_eq!(clipboard(&editor), "id\tnote\n\t\n2\t");
}

fn popup_rows(editor: &Editor) -> Vec<String> {
    editor.popups().hover().map_or_else(Vec::new, |hover| {
        hover
            .markup()
            .rows(40)
            .iter()
            .map(|row| row.text.clone())
            .collect()
    })
}

#[test]
fn a_cell_shows_whole_in_the_popup() {
    let (mut editor, _) = people();
    key(&mut editor, "J J tab tab ret");
    let rows: Vec<String> = popup_rows(&editor);
    assert_eq!(rows, ["{", "  \"k\": [", "    1", "  ]", "}"]);
    let (mut editor, _) = shown_result(
        vec![column("body", Class::Text)],
        vec![vec![Cell::Text {
            text: "abc".to_owned(),
            full: Some(3 << 20),
        }]],
        false,
    );
    key(&mut editor, "ret");
    let rows: Vec<String> = popup_rows(&editor);
    assert_eq!(rows, ["first 3 bytes of 3 MiB", "", "abc"]);
    key(&mut editor, "esc y");
    assert_eq!(
        editor.message(),
        Some("body is longer than 64 KiB; export it")
    );
}

#[test]
fn widths_change_with_the_cursor_kept_on_its_cell() {
    let (mut editor, document) = people();
    key(&mut editor, "J tab");
    let widths = |editor: &Editor| {
        editor
            .database_grid(document)
            .map_or_else(Vec::new, |grid| grid.widths().to_vec())
    };
    assert_eq!(widths(&editor), [4, 4, 10]);
    key(&mut editor, ">");
    assert_eq!(widths(&editor), [4, 8, 10]);
    assert_eq!(selected(&editor), ["bob     "]);
    run_n(&mut editor, "database_column_narrow", 9);
    assert_eq!(widths(&editor), [4, 3, 10]);
    assert_eq!(selected(&editor), ["bob"]);
    assert_eq!(editor.message(), Some("3 cells wide"));
    key(&mut editor, "=");
    assert_eq!(widths(&editor), [4, 4, 10]);
    assert_eq!(selected(&editor), ["bob "]);
    let line = editor.focused_document().text().line(1).to_string();
    assert_eq!(line, "   2 │ bob  │ a, b      \n");
}

/// `count` rows of one number column, `more` waiting.
fn numbers(count: usize, more: bool) -> (Editor, DocumentId) {
    let rows = (0..count).map(|n| vec![text(&n.to_string())]).collect();
    shown_result(vec![column("n", Class::Number)], rows, more)
}

fn more(editor: &mut Editor, count: usize, more: bool) {
    let rows = (0..count).map(|n| vec![text(&n.to_string())]).collect();
    editor.database_message(FromHelper::Rows {
        run: RUN,
        rows,
        more,
    });
}

#[test]
fn the_last_row_reads_on_to_the_end_until_esc() {
    let (mut editor, document) = numbers(500, true);
    assert_eq!(editor.take_requests(), []);
    assert_eq!(
        editor.grid_rows_label(document).as_deref(),
        Some("500+ rows")
    );
    key(&mut editor, "g e");
    assert_eq!(editor.take_requests(), [Request::DatabaseMore { run: RUN }]);
    assert_eq!(editor.message(), Some("reading to the end; esc stops"));
    more(&mut editor, 300, true);
    assert_eq!(editor.take_requests(), [Request::DatabaseMore { run: RUN }]);
    let text = editor.focused_document().text().slice(..);
    let line = text.char_to_line(editor.focused_view().selection().primary().head);
    assert_eq!(line, 799, "the cursor follows the end");
    key(&mut editor, "esc");
    assert_eq!(editor.message(), Some("stopped reading"));
    more(&mut editor, 100, true);
    let line = text_line(&editor);
    assert_eq!(line, 799);
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseMore { run: RUN }],
        "near the end"
    );
    more(&mut editor, 10, false);
    editor.database_message(FromHelper::Done {
        run: RUN,
        affected: None,
        elapsed_us: 1,
    });
    assert_eq!(editor.take_requests(), []);
    assert_eq!(
        editor.grid_rows_label(document).as_deref(),
        Some("910 rows")
    );
}

fn text_line(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    text.char_to_line(editor.focused_view().selection().primary().head)
}

#[test]
fn nothing_is_asked_after_the_run_closed_or_the_helper_was_lost() {
    let (mut editor, document) = numbers(10, true);
    editor.database_ended("the database helper stopped; connections closed");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(
        editor.grid_rows_label(document).as_deref(),
        Some("10 rows; more rows were not read")
    );
    let (mut editor, _) = numbers(10, true);
    editor.database_message(FromHelper::RunClosed {
        run: RUN,
        reason: "gone".to_owned(),
    });
    assert_eq!(editor.take_requests(), []);
    key(&mut editor, "g e");
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn the_cap_closes_the_run() {
    let (mut editor, document) = numbers(ROW_CAP - 5, true);
    editor.take_requests();
    key(&mut editor, "g e");
    editor.take_requests();
    more(&mut editor, 10, true);
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseCloseRun { run: RUN }]
    );
    assert_eq!(
        editor.message(),
        Some("stopped at 200 000 rows; export reads them all")
    );
    assert_eq!(
        editor.grid_rows_label(document).as_deref(),
        Some("200 000 rows; more rows were not read")
    );
}

#[test]
fn a_last_page_past_the_cap_closes_the_run_too() {
    let (mut editor, document) = numbers(ROW_CAP - 1, true);
    editor.take_requests();
    key(&mut editor, "g e");
    editor.take_requests();
    more(&mut editor, 2, false);
    editor.database_message(FromHelper::Done {
        run: RUN,
        affected: None,
        elapsed_us: 1,
    });
    assert_eq!(
        editor.message(),
        Some("stopped at 200 000 rows; export reads them all")
    );
    assert_eq!(
        editor.grid_rows_label(document).as_deref(),
        Some("200 000 rows; more rows were not read")
    );
}

#![allow(clippy::expect_used)]

use std::hint::black_box;

use divan::Bencher;
use divan::counter::BytesCount;
use querion_core::{ChangeSet, Edit, Rope};
use querion_syntax::{Grammar, HIGHLIGHT_LINE_LIMIT, Syntax, Tree, highlights, input_edits, parse};

const VISIBLE_LINES: usize = 200;

fn main() {
    divan::main();
}

fn edit_then_highlight(
    bencher: Bencher,
    grammar: Grammar,
    rope: &Rope,
    tree: &Tree,
    changes: &ChangeSet,
) {
    let edits = input_edits(changes, rope, Some(tree));
    let mut after = rope.clone();
    changes.apply(&mut after).expect("applies");
    let line = after.byte_to_line(edits[0].start_byte);
    let top = line.saturating_sub(VISIBLE_LINES / 2);
    let bottom = (top + VISIBLE_LINES).min(after.len_lines());
    let bytes = after.line_to_byte(top)..after.line_to_byte(bottom);
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(grammar);
            syntax.set_tree(tree.clone());
            syntax
        })
        .bench_refs(|syntax| {
            syntax.edit(black_box(&edits));
            highlights(syntax, &after, black_box(bytes.clone()))
        });
}

const SQL_INPUTS: [&str; 3] = ["sql_dump_1m", "sql_insert_line_1m", "sql_gaps_1m"];

const SQL_TABLE: &str = "
CREATE TABLE IF NOT EXISTS orders (
    id bigint PRIMARY KEY,
    customer varchar(80) NOT NULL,
    total numeric(10, 2) DEFAULT 0,
    created timestamp
);
";

const SQL_ROW: &str = "INSERT INTO orders (id, customer, total, created) VALUES (42, 'O''Brien', 19.95, '2026-11-27 10:00:00');\n";

const SQL_GAPS: &str = "
CREATE PROCEDURE close_orders(IN cutoff int)
BEGIN
    DELETE FROM orders WHERE total < cutoff;
END;

CREATE TRIGGER notes_touch AFTER UPDATE ON notes
BEGIN
    UPDATE notes SET done = TRUE WHERE id = 1;
END;
";

/// A dump (a table, then one `INSERT` per row), one `INSERT` of every
/// row on a single line, or statements the grammar does not parse, to
/// 1 MiB.
fn sql_rope_of(name: &str) -> Rope {
    let mut source = String::new();
    match name {
        "sql_dump_1m" => {
            while source.len() < 1 << 20 {
                source.push_str(SQL_TABLE);
                for _ in 0..200 {
                    source.push_str(SQL_ROW);
                }
            }
        }
        "sql_insert_line_1m" => {
            source.push_str(SQL_TABLE);
            source.push_str("INSERT INTO orders (id, customer, total, created) VALUES ");
            while source.len() < 1 << 20 {
                source.push_str("(42, 'O''Brien', 19.95, '2026-11-27 10:00:00'), ");
            }
            source.push_str("(43, 'last', 1, NULL);\n");
        }
        "sql_gaps_1m" => {
            while source.len() < 1 << 20 {
                source.push_str(SQL_GAPS);
            }
        }
        _ => panic!("unknown input {name}"),
    }
    Rope::from_str(&source)
}

fn sql_parsed(name: &str) -> (Rope, Tree) {
    let rope = sql_rope_of(name);
    let tree = parse(Grammar::Sql, &rope, None).expect("a tree");
    assert_eq!(tree.has_error(), name == "sql_gaps_1m", "{name}");
    (rope, tree)
}

/// One `x` typed into the middle `customer` name of a dump or a gap
/// file, or into the middle row of the long `INSERT` line.
fn sql_one_char(name: &str, rope: &Rope) -> ChangeSet {
    let at = if name == "sql_insert_line_1m" {
        let line = rope.len_lines() - 2;
        let text = rope.line(line).to_string();
        let middle = text.len() / 2;
        let found = middle + text[middle..].find("'O''Brien'").expect("a row") + 1;
        rope.line_to_char(line) + found
    } else {
        let needle = if name == "sql_gaps_1m" {
            "DELETE FROM "
        } else {
            "INSERT INTO "
        };
        let middle = rope.len_lines() / 2;
        let line = (middle..rope.len_lines())
            .find(|&line| rope.line(line).to_string().contains(needle))
            .expect("a line");
        rope.line_to_char(line)
            + rope.line(line).to_string().find(needle).expect("needle")
            + needle.len()
    };
    ChangeSet::from_edits(rope.len_chars(), [Edit::insert(at, "x")]).expect("an edit")
}

#[divan::bench(args = SQL_INPUTS, sample_count = 5, sample_size = 1)]
fn sql_first_parse(bencher: Bencher, input: &str) {
    let rope = sql_rope_of(input);
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| parse(Grammar::Sql, black_box(&rope), None));
}

#[divan::bench(args = SQL_INPUTS, sample_count = 20, sample_size = 1)]
fn sql_reparse_after_one_char(bencher: Bencher, input: &str) {
    let (rope, tree) = sql_parsed(input);
    let changes = sql_one_char(input, &rope);
    let mut after = rope.clone();
    changes.apply(&mut after).expect("applies");
    let edits = input_edits(&changes, &rope, Some(&tree));
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(Grammar::Sql);
            syntax.set_tree(tree.clone());
            syntax.edit(&edits);
            syntax
        })
        .bench_values(|syntax| parse(Grammar::Sql, black_box(&after), syntax.tree()));
}

/// Moving the tree with a typed char, on the UI thread; on the long
/// `INSERT` line this is the frame's whole syntax cost, as the editor
/// does not highlight lines over `HIGHLIGHT_LINE_LIMIT`.
#[divan::bench(args = SQL_INPUTS, sample_count = 20, sample_size = 1)]
fn sql_edit_one_char(bencher: Bencher, input: &str) {
    let (rope, tree) = sql_parsed(input);
    let edits = input_edits(&sql_one_char(input, &rope), &rope, Some(&tree));
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(Grammar::Sql);
            syntax.set_tree(tree.clone());
            syntax
        })
        .bench_refs(|syntax| syntax.edit(black_box(&edits)));
}

/// A typed char, then the highlights of the 200 lines around it, as the
/// key's frame draws them.
#[divan::bench(args = ["sql_dump_1m", "sql_gaps_1m"], sample_count = 20, sample_size = 1)]
fn sql_edit_then_highlight(bencher: Bencher, input: &str) {
    let (rope, tree) = sql_parsed(input);
    let changes = sql_one_char(input, &rope);
    edit_then_highlight(bencher, Grammar::Sql, &rope, &tree, &changes);
}

#[divan::bench(args = SQL_INPUTS, sample_count = 20, sample_size = 1)]
fn sql_input_edits_one_char(bencher: Bencher, input: &str) {
    let (rope, tree) = sql_parsed(input);
    let changes = sql_one_char(input, &rope);
    bencher.bench(|| input_edits(black_box(&changes), &rope, Some(&tree)));
}

#[divan::bench(args = ["sql_dump_1m", "sql_gaps_1m"])]
fn sql_highlight_visible_lines(bencher: Bencher, input: &str) {
    let (rope, tree) = sql_parsed(input);
    let mut syntax = Syntax::new(Grammar::Sql);
    syntax.set_tree(tree);
    let top = rope.len_lines() / 2;
    let bytes = rope.line_to_byte(top)..rope.line_to_byte(top + VISIBLE_LINES);
    bencher
        .counter(BytesCount::new(bytes.len()))
        .bench(|| highlights(&syntax, &rope, black_box(bytes.clone())));
}

#[divan::bench(args = [1024, 4096, HIGHLIGHT_LINE_LIMIT, 65536])]
fn sql_highlight_one_long_line(bencher: Bencher, bytes: usize) {
    const ROW: &str = "(1, 'a', 2.5), ";
    let rows = ROW.repeat(bytes / ROW.len() + 1)[..bytes].to_owned();
    let source = format!("INSERT INTO t (a, b, c) VALUES {rows}(0, 'z', 0);\n");
    let rope = Rope::from_str(&source);
    let mut syntax = Syntax::new(Grammar::Sql);
    syntax.set_tree(parse(Grammar::Sql, &rope, None).expect("a tree"));
    bencher
        .counter(BytesCount::new(source.len()))
        .bench(|| highlights(&syntax, &rope, 0..source.len()));
}

#![allow(clippy::expect_used)]

use std::hint::black_box;
use std::sync::{Arc, Mutex, PoisonError};

use divan::Bencher;
use divan::counter::BytesCount;
use querion_core::{ChangeSet, Edit, Rope};
use querion_syntax::{Grammar, HIGHLIGHT_LINE_LIMIT, Syntax, Tree, highlights, input_edits, parse};

/// Rust source repeated to the input sizes; every copy is valid Rust.
const SOURCE: &str = include_str!("../../querion-editor/src/editor.rs");
const INPUTS: [&str; 2] = ["rust_1m", "rust_100m"];
const VISIBLE_LINES: usize = 200;

fn main() {
    divan::main();
}

fn target_bytes(name: &str) -> usize {
    match name {
        "rust_1m" => 1_000_000,
        "rust_100m" => 100_000_000,
        _ => panic!("unknown input {name}"),
    }
}

type Parsed = (String, Arc<Rope>, Arc<Tree>);

static SLOT: Mutex<Option<Parsed>> = Mutex::new(None);

/// The input's text and its first parse, kept for the next bench on it.
fn parsed(name: &str) -> (Arc<Rope>, Arc<Tree>) {
    let mut slot = SLOT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((held, rope, tree)) = slot.as_ref()
        && held == name
    {
        return (Arc::clone(rope), Arc::clone(tree));
    }
    *slot = None;
    let rope = Arc::new(rope_of(name));
    let tree = parse(Grammar::Rust, &rope, None).expect("a tree");
    assert!(!tree.has_error(), "{name}: parse errors");
    let tree = Arc::new(tree);
    *slot = Some((name.to_owned(), Arc::clone(&rope), Arc::clone(&tree)));
    (rope, tree)
}

fn rope_of(name: &str) -> Rope {
    let target = target_bytes(name);
    let mut rope = Rope::new();
    while rope.len_bytes() < target {
        rope.insert(rope.len_chars(), SOURCE);
    }
    rope
}

/// One `x` typed into the identifier on the middle line.
fn one_char(rope: &Rope) -> ChangeSet {
    let middle = rope.len_lines() / 2;
    let line = (middle..rope.len_lines())
        .find(|&line| rope.line(line).to_string().contains("let "))
        .expect("a let line");
    let at = rope.line_to_char(line) + rope.line(line).to_string().find("let ").expect("let") + 4;
    ChangeSet::from_edits(rope.len_chars(), [Edit::insert(at, "x")]).expect("an edit")
}

#[divan::bench(args = INPUTS, sample_count = 5, sample_size = 1)]
fn first_parse(bencher: Bencher, input: &str) {
    let rope = rope_of(input);
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| parse(Grammar::Rust, black_box(&rope), None));
}

#[divan::bench(args = INPUTS, sample_count = 20, sample_size = 1)]
fn reparse_after_one_char(bencher: Bencher, input: &str) {
    let (rope, tree) = parsed(input);
    let changes = one_char(&rope);
    let mut after = (*rope).clone();
    changes.apply(&mut after).expect("applies");
    let edits = input_edits(&changes, &rope, Some(&*tree));
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(Grammar::Rust);
            syntax.set_tree((*tree).clone());
            syntax.edit(&edits);
            syntax
        })
        .bench_values(|syntax| parse(Grammar::Rust, black_box(&after), syntax.tree()));
}

#[divan::bench(args = INPUTS, sample_count = 20, sample_size = 1)]
fn input_edits_one_char(bencher: Bencher, input: &str) {
    let (rope, tree) = parsed(input);
    let changes = one_char(&rope);
    bencher.bench(|| input_edits(black_box(&changes), &rope, Some(&*tree)));
}

#[divan::bench(args = INPUTS)]
fn highlight_visible_lines(bencher: Bencher, input: &str) {
    let (rope, tree) = parsed(input);
    let mut syntax = Syntax::new(Grammar::Rust);
    syntax.set_tree((*tree).clone());
    let top = rope.len_lines() / 2;
    let bytes = rope.line_to_byte(top)..rope.line_to_byte(top + VISIBLE_LINES);
    bencher
        .counter(BytesCount::new(bytes.len()))
        .bench(|| highlights(&syntax, &rope, black_box(bytes.clone())));
}

#[divan::bench(args = [1024, 4096, HIGHLIGHT_LINE_LIMIT, 65536])]
fn highlight_one_long_line(bencher: Bencher, bytes: usize) {
    let line: String = "let a = f(b, \"c\", 1);".repeat(bytes / 21 + 1)[..bytes].to_owned();
    let source = format!("fn main() {{ {line} }}\n");
    let rope = Rope::from_str(&source);
    let mut syntax = Syntax::new(Grammar::Rust);
    syntax.set_tree(parse(Grammar::Rust, &rope, None).expect("a tree"));
    bencher
        .counter(BytesCount::new(source.len()))
        .bench(|| highlights(&syntax, &rope, 0..source.len()));
}

const PHP_INPUTS: [&str; 2] = ["php_1m", "php_html_1m"];

/// A template piece: markup with PHP output tags, a loop, a style and a
/// script, then a PHP function.
const PHP_PAGE: &str = r#"<div class="row">
  <h2><?= $title ?></h2>
  <ul>
<?php foreach ($items as $item): ?>
    <li class="item"><a href="<?= $item->url ?>"><?= $item->name ?></a></li>
    <li class="item"><span title="<?= $item->hint ?>">more</span></li>
<?php endforeach; ?>
  </ul>
  <table>
    <tr><td>One</td><td><?= $one ?></td></tr>
    <tr><td>Two</td><td><?= $two ?></td></tr>
    <tr><td>Three</td><td><?= $three ?></td></tr>
  </table>
  <style>
    .row { margin: 0 auto; color: #333; }
  </style>
  <script>
    function toggle(id) {
      const el = document.getElementById(id);
      el.hidden = !el.hidden;
    }
  </script>
</div>
<?php
function helper($x) { return $x * 2; }
?>
"#;

/// PHP code alone, or PHP templates with HTML, scripts and styles, to
/// the input size.
fn php_rope_of(name: &str) -> Rope {
    let (head, piece) = match name {
        "php_1m" => ("<?php\n", PHP_CODE),
        "php_html_1m" => ("", PHP_PAGE),
        _ => panic!("unknown input {name}"),
    };
    let mut rope = Rope::from_str(head);
    while rope.len_bytes() < 1_000_000 {
        rope.insert(rope.len_chars(), piece);
    }
    rope
}

const PHP_CODE: &str = r#"
class Point
{
    const LIMIT = 10;
    private int $x = 0;

    public function area(): float
    {
        $f = fn($a) => $a * 2;
        return $f($this->x) + 1.5;
    }
}

function make(int $x): Point
{
    echo "made";
    return new Point($x);
}
"#;

fn php_parsed(name: &str) -> (Rope, Tree) {
    let rope = php_rope_of(name);
    let tree = parse(Grammar::Php, &rope, None).expect("a tree");
    assert!(!tree.has_error(), "{name}: parse errors");
    (rope, tree)
}

/// One `x` typed into the name on the middle `$a` (PHP) or `el` (in a
/// script) line.
fn php_one_char(name: &str, rope: &Rope) -> ChangeSet {
    let needle = if name == "php_1m" {
        "$f = fn("
    } else {
        "const el"
    };
    let middle = rope.len_lines() / 2;
    let line = (middle..rope.len_lines())
        .find(|&line| rope.line(line).to_string().contains(needle))
        .expect("a line");
    let at = rope.line_to_char(line)
        + rope.line(line).to_string().find(needle).expect("needle")
        + needle.len();
    ChangeSet::from_edits(rope.len_chars(), [Edit::insert(at, "x")]).expect("an edit")
}

#[divan::bench(args = PHP_INPUTS, sample_count = 5, sample_size = 1)]
fn php_first_parse(bencher: Bencher, input: &str) {
    let rope = php_rope_of(input);
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| parse(Grammar::Php, black_box(&rope), None));
}

#[divan::bench(args = PHP_INPUTS, sample_count = 20, sample_size = 1)]
fn php_reparse_after_one_char(bencher: Bencher, input: &str) {
    let (rope, tree) = php_parsed(input);
    let changes = php_one_char(input, &rope);
    let mut after = rope.clone();
    changes.apply(&mut after).expect("applies");
    let edits = input_edits(&changes, &rope, Some(&tree));
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(Grammar::Php);
            syntax.set_tree(tree.clone());
            syntax.edit(&edits);
            syntax
        })
        .bench_values(|syntax| parse(Grammar::Php, black_box(&after), syntax.tree()));
}

/// Moving the trees with a typed char, on the UI thread.
#[divan::bench(args = PHP_INPUTS, sample_count = 20, sample_size = 1)]
fn php_edit_one_char(bencher: Bencher, input: &str) {
    let (rope, tree) = php_parsed(input);
    let edits = input_edits(&php_one_char(input, &rope), &rope, Some(&tree));
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(Grammar::Php);
            syntax.set_tree(tree.clone());
            syntax
        })
        .bench_refs(|syntax| syntax.edit(black_box(&edits)));
}

/// A typed char, then the highlights of the 200 lines around it, as the
/// key's frame draws them.
#[divan::bench(args = PHP_INPUTS, sample_count = 20, sample_size = 1)]
fn php_edit_then_highlight(bencher: Bencher, input: &str) {
    let (rope, tree) = php_parsed(input);
    let changes = php_one_char(input, &rope);
    edit_then_highlight(bencher, Grammar::Php, &rope, &tree, &changes);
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

#[divan::bench(args = PHP_INPUTS)]
fn php_highlight_visible_lines(bencher: Bencher, input: &str) {
    let (rope, tree) = php_parsed(input);
    let mut syntax = Syntax::new(Grammar::Php);
    syntax.set_tree(tree);
    let top = rope.len_lines() / 2;
    let bytes = rope.line_to_byte(top)..rope.line_to_byte(top + VISIBLE_LINES);
    bencher
        .counter(BytesCount::new(bytes.len()))
        .bench(|| highlights(&syntax, &rope, black_box(bytes.clone())));
}

/// `CHANGELOG.md` (headings, lists, code spans, links) with a piece of
/// fenced code in two languages and a table after each copy.
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

const MARKDOWN_FENCES: &str = r#"
## Example

```rust
fn main() {
    let total: u32 = (1..10).sum();
    println!("{total}");
}
```

```typescript
const answer: number = 42;
export function twice(x: number): number {
  return x * 2;
}
```

| Key | Value |
|-----|-------|
| a   | *one* |

"#;

fn markdown_rope() -> Rope {
    let mut rope = Rope::new();
    while rope.len_bytes() < 1_000_000 {
        rope.insert(rope.len_chars(), CHANGELOG);
        rope.insert(rope.len_chars(), MARKDOWN_FENCES);
    }
    rope
}

fn markdown_parsed() -> (Rope, Tree) {
    let rope = markdown_rope();
    let tree = parse(Grammar::Markdown, &rope, None).expect("a tree");
    (rope, tree)
}

/// One `x` typed into the first word of the middle line of a list item.
fn markdown_one_char(rope: &Rope) -> ChangeSet {
    let middle = rope.len_lines() / 2;
    let line = (middle..rope.len_lines())
        .find(|&line| rope.line(line).to_string().starts_with("- "))
        .expect("a list item");
    let at = rope.line_to_char(line) + 3;
    ChangeSet::from_edits(rope.len_chars(), [Edit::insert(at, "x")]).expect("an edit")
}

#[divan::bench(sample_count = 5, sample_size = 1)]
fn markdown_first_parse(bencher: Bencher) {
    let rope = markdown_rope();
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| parse(Grammar::Markdown, black_box(&rope), None));
}

#[divan::bench(sample_count = 20, sample_size = 1)]
fn markdown_reparse_after_one_char(bencher: Bencher) {
    let (rope, tree) = markdown_parsed();
    let changes = markdown_one_char(&rope);
    let mut after = rope.clone();
    changes.apply(&mut after).expect("applies");
    let edits = input_edits(&changes, &rope, Some(&tree));
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(Grammar::Markdown);
            syntax.set_tree(tree.clone());
            syntax.edit(&edits);
            syntax
        })
        .bench_values(|syntax| parse(Grammar::Markdown, black_box(&after), syntax.tree()));
}

/// Moving the trees with a typed char, on the UI thread.
#[divan::bench(sample_count = 20, sample_size = 1)]
fn markdown_edit_one_char(bencher: Bencher) {
    let (rope, tree) = markdown_parsed();
    let edits = input_edits(&markdown_one_char(&rope), &rope, Some(&tree));
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(Grammar::Markdown);
            syntax.set_tree(tree.clone());
            syntax
        })
        .bench_refs(|syntax| syntax.edit(black_box(&edits)));
}

/// A typed char, then the highlights of the 200 lines around it.
#[divan::bench(sample_count = 20, sample_size = 1)]
fn markdown_edit_then_highlight(bencher: Bencher) {
    let (rope, tree) = markdown_parsed();
    let changes = markdown_one_char(&rope);
    edit_then_highlight(bencher, Grammar::Markdown, &rope, &tree, &changes);
}

#[divan::bench]
fn markdown_highlight_visible_lines(bencher: Bencher) {
    let (rope, tree) = markdown_parsed();
    let mut syntax = Syntax::new(Grammar::Markdown);
    syntax.set_tree(tree);
    let top = rope.len_lines() / 2;
    let bytes = rope.line_to_byte(top)..rope.line_to_byte(top + VISIBLE_LINES);
    bencher
        .counter(BytesCount::new(bytes.len()))
        .bench(|| highlights(&syntax, &rope, black_box(bytes.clone())));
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

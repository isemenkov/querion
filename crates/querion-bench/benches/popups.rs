//! The completion refilter on a large answer and the layout of long
//! markdown docs, both on the UI thread; the word index of a large file
//! on a worker, and the word candidates and visible-line scan at menu
//! open on the UI thread; the database's items at menu open and the
//! schema cache taking a read, on the UI thread.

use std::fmt::Write;

use divan::{Bencher, black_box};
use querion_config::Languages;
use querion_core::Rope;
use querion_db_protocol::{Catalog, CatalogColumn, CatalogTable, Names};
use querion_editor::completion::{CompletionItem, rank};
use querion_editor::markup::Markup;
use querion_editor::schema_complete::{Catalogs, DATABASE_ITEMS};
use querion_editor::words::{self, WORD_CAP, WORD_ITEMS, WordSource};

fn main() {
    divan::main();
}

/// Many similar labels.
fn items(count: usize) -> Vec<CompletionItem> {
    let stems = ["iter", "into", "len", "push", "map", "filter", "get", "set"];
    (0..count)
        .map(|n| CompletionItem {
            label: format!(
                "{}_{}_{n}",
                stems[n % stems.len()],
                stems[(n / 8) % stems.len()]
            ),
            ..CompletionItem::default()
        })
        .collect()
}

#[divan::bench(args = ["i", "it", "iter_ma"])]
fn refilter_5000(bencher: Bencher, query: &str) {
    let items = items(5000);
    bencher.bench(|| rank(black_box(&items), black_box(query)));
}

fn markdown(lines: usize) -> String {
    let mut text = String::from("```sql\nselect example(value) from items\n```\n\n");
    for n in 0..lines {
        match n % 10 {
            0 => text.push_str("# A heading\n\n"),
            1..=3 => text.push_str(
                "Some *prose* with `code` and a [link](https://example.com) that wraps at the width.\n",
            ),
            4 => text.push_str("\n- a list item\n  - nested item\n"),
            5 => text.push_str("\n```sql\nselect coalesce(example('a'), 0);\n```\n"),
            _ => text.push_str("More text on its own line of the paragraph.\n"),
        }
    }
    text
}

#[divan::bench]
fn markdown_layout_200_lines_no_fences(bencher: Bencher) {
    let text: String = markdown(200)
        .split("```")
        .enumerate()
        .filter(|(n, _)| n % 2 == 0)
        .map(|(_, part)| part)
        .collect();
    let languages = Languages::builtin();
    bencher.bench(|| {
        let markup = Markup::markdown(black_box(&text), &languages);
        markup.rows(black_box(80)).len()
    });
}

#[divan::bench]
fn markdown_layout_200_lines(bencher: Bencher) {
    let text = markdown(200);
    let languages = Languages::builtin();
    bencher.bench(|| {
        let markup = Markup::markdown(black_box(&text), &languages);
        markup.rows(black_box(80)).len()
    });
}

/// Source-like lines: `lines` of them, the identifiers drawn from
/// `distinct` names.
fn source(lines: usize, distinct: usize) -> String {
    let stems = ["value", "index", "buffer", "parse", "render", "handle"];
    let mut text = String::new();
    for n in 0..lines {
        let a = n % distinct;
        let b = (n * 7 + 3) % distinct;
        let stem = stems[n % stems.len()];
        writeln!(
            text,
            "    let {stem}_{a} = self.{stem}_{b}(&mut ctx, 42, \"text {a}\")?; // note {b}"
        )
        .unwrap_or_else(|err| panic!("{err}"));
    }
    text
}

#[divan::bench]
fn word_index_100000_lines(bencher: Bencher) {
    let rope = Rope::from_str(&source(100_000, 20_000));
    bencher.bench(|| words::scan(black_box(rope.slice(..))).len());
}

#[divan::bench(args = ["ix", "re", "zq"])]
fn word_candidates_50000(bencher: Bencher, query: &str) {
    let set = words::scan(Rope::from_str(&source(120_000, 60_000)).slice(..));
    assert!(set.len() >= WORD_CAP);
    let sources = [WordSource {
        words: &set,
        detail: None,
    }];
    bencher.bench(|| words::candidates(&sources, black_box(query), &|_| false, WORD_ITEMS).len());
}

/// A 4K pane of small text, 160 rows: of source lines as they come, and
/// every row filled to 400 columns.
#[divan::bench(args = [false, true])]
fn word_scan_visible_4k_pane(bencher: Bencher, dense: bool) {
    let text = if dense {
        let line: String = source(40, 40).lines().collect::<Vec<_>>().concat();
        let wide: String = line.chars().take(400).collect();
        format!("{wide}\n").repeat(1000)
    } else {
        source(1000, 500)
    };
    let rope = Rope::from_str(&text);
    bencher.bench(|| words::scan_lines(black_box(rope.slice(..)), 400..560).len());
}

/// A schema of 1000 tables of 50 columns: the most one read holds.
fn schema() -> Catalog {
    let tables = (0..1000)
        .map(|n| CatalogTable {
            name: format!("table_{n:04}"),
            view: false,
            comment: None,
            columns: (0..50)
                .map(|c| CatalogColumn {
                    name: format!("column_{c:02}_{n}"),
                    type_name: "integer".to_owned(),
                    primary: c == 0,
                    comment: None,
                })
                .collect(),
            foreign: Vec::new(),
        })
        .collect();
    querion_db_protocol::catalog(tables)
}

fn catalogs() -> Catalogs {
    let mut catalogs = Catalogs::new(querion_sql::Dialect::Postgres);
    catalogs.set_names(Names {
        search_path: vec!["public".to_owned()],
        schemas: vec!["public".to_owned()],
        ..Names::default()
    });
    catalogs.put(Some("public"), None, schema());
    catalogs
}

#[divan::bench]
fn schema_cache_takes_50000_columns(bencher: Bencher) {
    bencher
        .with_inputs(|| (Catalogs::new(querion_sql::Dialect::Postgres), schema()))
        .bench_values(|(mut catalogs, schema)| {
            catalogs.put(Some("public"), None, schema);
            catalogs
        });
}

/// The menu's database items: a table after FROM, a column of the
/// statement's tables, and an alias's columns.
#[divan::bench(args = [
    "select * from table_0",
    "select col from table_0001 a join table_0002 b on true where col",
    "select a.co from table_0001 a",
])]
fn database_menu_50000_columns(bencher: Bencher, sql: &str) {
    let catalogs = catalogs();
    let start = sql.rfind([' ', '.']).map_or(0, |at| at + 1);
    let query = &sql[start..];
    bencher.bench(|| {
        let (pool, _) = catalogs.pool(black_box(sql), sql.len());
        pool.pick(query, DATABASE_ITEMS)
    });
}

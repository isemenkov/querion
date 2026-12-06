//! The completion refilter on a large answer, the database's items at
//! menu open and the schema cache taking a read, all on the UI thread.

use divan::{Bencher, black_box};
use querion_db_protocol::{Catalog, CatalogColumn, CatalogTable, Names};
use querion_editor::completion::{CompletionItem, rank};
use querion_editor::schema_complete::{Catalogs, DATABASE_ITEMS};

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

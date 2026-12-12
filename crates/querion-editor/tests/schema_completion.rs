use std::path::PathBuf;
use std::time::Instant;

use querion_config::Key;
use querion_core::{Range, Rope, Selection};
use querion_db_protocol::{
    Catalog, CatalogColumn, CatalogTable, FromHelper, Function, Keyword, Names, RunId, SchemaRead,
    SessionId,
};
use querion_editor::{DocumentId, Editor, FileText, Invocation, KeyPress, Mode, Place, Request};

const CONNECTIONS: &str = "[connections.shop]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n";

fn key(editor: &mut Editor, text: &str) {
    let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
    editor
        .key(&KeyPress::new(key), Instant::now())
        .unwrap_or_else(|err| panic!("{text}: {err}"));
}

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor.set_working_dir(PathBuf::from("/w"));
    let databases = querion_config::Databases::parse(CONNECTIONS, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    editor.set_consoles_dir(PathBuf::from("/state/consoles"));
    editor.take_requests();
    editor
}

/// The schema reads the requests make, with their runs.
fn reads(requests: &[Request]) -> Vec<(RunId, SchemaRead)> {
    requests
        .iter()
        .filter_map(|request| match request {
            Request::DatabaseSchema { run, read, .. } => Some((*run, read.clone())),
            _ => None,
        })
        .collect()
}

fn column(name: &str, type_name: &str) -> CatalogColumn {
    CatalogColumn {
        name: name.to_owned(),
        type_name: type_name.to_owned(),
        primary: name == "id",
        comment: None,
    }
}

fn table(name: &str, columns: &[(&str, &str)], foreign: &[(&str, &str)]) -> CatalogTable {
    CatalogTable {
        name: name.to_owned(),
        view: false,
        comment: Some(format!("the {name}")),
        columns: columns
            .iter()
            .map(|(name, type_name)| column(name, type_name))
            .collect(),
        foreign: foreign
            .iter()
            .map(|(column, target)| querion_db_protocol::ForeignKey {
                columns: vec![(*column).to_owned()],
                schema: Some("public".to_owned()),
                table: (*target).to_owned(),
                references: vec!["id".to_owned()],
            })
            .collect(),
    }
}

fn names() -> Names {
    Names {
        search_path: vec!["public".to_owned()],
        schemas: vec!["public".to_owned(), "audit".to_owned()],
        functions: vec![Function {
            name: "count".to_owned(),
            arguments: "any".to_owned(),
            result: "bigint".to_owned(),
            comment: None,
        }],
        keywords: ["select", "from", "where", "order"]
            .iter()
            .map(|word| Keyword {
                word: (*word).to_owned(),
                reserved: true,
            })
            .collect(),
    }
}

fn shop_catalog() -> Catalog {
    Catalog {
        tables: vec![
            table(
                "customers",
                &[("id", "integer"), ("name", "text"), ("email", "text")],
                &[],
            ),
            table(
                "orders",
                &[
                    ("id", "integer"),
                    ("customer_id", "integer"),
                    ("total", "numeric"),
                ],
                &[("customer_id", "customers")],
            ),
            table(
                "transfers",
                &[
                    ("id", "integer"),
                    ("from_id", "integer"),
                    ("to_id", "integer"),
                ],
                &[("from_id", "customers"), ("to_id", "customers")],
            ),
        ],
        truncated: false,
    }
}

/// The console of `shop` holding `text`, with what completion asked
/// for at once: the session and run of its first read.
fn console(text: &str) -> (Editor, DocumentId, SessionId, RunId) {
    let mut editor = editor();
    editor
        .run("database_console", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    key(&mut editor, "ret");
    let path = PathBuf::from("/state/consoles/shop.sql");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseConsole { path: path.clone() }]
    );
    let document = editor.open_file(path, FileText::new(Rope::from_str(text)), Place::Focused);
    let requests = editor.take_requests();
    let session = requests
        .iter()
        .find_map(|request| match request {
            Request::DatabaseSchema {
                session,
                read: SchemaRead::Names,
                ..
            } => Some(*session),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no names read in {requests:?}"));
    let asked = reads(&requests);
    assert_eq!(asked.len(), 1, "names first: {asked:?}");
    (editor, document, session, asked[0].0)
}

/// Answers the names read `run`; the catalog it asks for next comes back.
fn answer_names(editor: &mut Editor, run: RunId) -> RunId {
    editor.database_message(FromHelper::Names {
        run,
        names: names(),
    });
    let asked = reads(&editor.take_requests());
    assert_eq!(
        asked
            .iter()
            .map(|(_, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Catalog {
            schema: Some("public".to_owned()),
            table: None,
        }],
        "one read per schema of the search path"
    );
    asked[0].0
}

/// The console of `shop` holding `text` with its schema read.
fn loaded(text: &str) -> (Editor, DocumentId) {
    let (mut editor, document, _, run) = console(text);
    let run = answer_names(&mut editor, run);
    editor.database_message(FromHelper::Catalog {
        run,
        catalog: shop_catalog(),
    });
    assert_eq!(reads(&editor.take_requests()), []);
    (editor, document)
}

/// Opens the menu with the cursor at `at`.
fn menu_at(editor: &mut Editor, at: usize) {
    editor
        .set_selection(editor.focused(), Selection::point(at))
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(Mode::Insert);
    editor
        .run("completion", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
}

fn labels(editor: &Editor) -> Vec<String> {
    editor.popups().menu().map_or_else(Vec::new, |menu| {
        (0..menu.len())
            .filter_map(|n| menu.item(n).map(|item| item.label.clone()))
            .collect()
    })
}

fn end_of(text: &str, part: &str) -> usize {
    let at = text.find(part).unwrap_or_else(|| panic!("{part}"));
    text[..at + part.len()].chars().count()
}

#[test]
fn an_alias_offers_its_table_s_columns() {
    let sql = "select o. from orders o";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, end_of(sql, "o."));
    assert_eq!(labels(&editor), ["id", "customer_id", "total"]);
    let menu = editor.popups().menu().unwrap_or_else(|| panic!("no menu"));
    let first = menu.item(0).unwrap_or_else(|| panic!("no item"));
    assert_eq!(
        first.detail.as_deref(),
        Some("integer"),
        "the column's type"
    );
}

#[test]
fn after_from_the_tables_and_schemas_come() {
    let sql = "select * from ";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, sql.len());
    let labels = labels(&editor);
    for name in ["customers", "orders", "transfers", "audit"] {
        assert!(labels.contains(&name.to_owned()), "{name} in {labels:?}");
    }
    assert!(
        !labels.contains(&"count".to_owned()),
        "no functions where a table goes"
    );
}

#[test]
fn an_expression_offers_columns_then_functions_then_keywords() {
    let sql = "select  from customers";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, "select ".len());
    let labels = labels(&editor);
    let at = |name: &str| {
        labels
            .iter()
            .position(|label| label == name)
            .unwrap_or_else(|| panic!("{name} in {labels:?}"))
    };
    assert!(at("email") < at("count"));
    assert!(at("count") < at("SELECT"));
}

#[test]
fn a_column_of_two_tables_is_qualified() {
    let sql = "select  from orders o join customers c on true";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, "select ".len());
    let labels = labels(&editor);
    assert!(labels.contains(&"o.id".to_owned()), "{labels:?}");
    assert!(labels.contains(&"c.id".to_owned()), "{labels:?}");
    assert!(
        labels.contains(&"email".to_owned()),
        "only in one: {labels:?}"
    );
}

#[test]
fn insert_offers_the_columns_not_listed_yet() {
    let sql = "insert into customers (name, ";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, sql.len());
    assert_eq!(labels(&editor), ["id", "email"]);
}

#[test]
fn a_join_offers_its_one_foreign_key() {
    let sql = "select * from orders o join customers c on ";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, sql.len());
    assert_eq!(
        labels(&editor).first().map(String::as_str),
        Some("o.customer_id = c.id"),
        "first and chosen"
    );
}

#[test]
fn two_fitting_keys_offer_no_join_condition() {
    let sql = "select * from transfers t join customers c on ";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, sql.len());
    assert!(
        labels(&editor).iter().all(|label| !label.contains(" = ")),
        "{:?}",
        labels(&editor)
    );
}

#[test]
fn accepting_a_column_inserts_it() {
    let sql = "select o.cu from orders o";
    let (mut editor, document) = loaded(sql);
    menu_at(&mut editor, end_of(sql, "o.cu"));
    assert_eq!(labels(&editor), ["customer_id"]);
    key(&mut editor, "tab");
    assert_eq!(
        editor
            .document(document)
            .ok()
            .map(|doc| doc.text().to_string())
            .as_deref(),
        Some("select o.customer_id from orders o")
    );
}

#[test]
fn a_whole_schema_read_asks_for_no_missing_table() {
    let sql = "select n. from notes n";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, end_of(sql, "n."));
    assert_eq!(reads(&editor.take_requests()), []);
}

#[test]
fn a_document_bound_to_nothing_reads_no_schema() {
    let mut editor = editor();
    let scratch = editor.open_document(Rope::from_str("select * from "), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    menu_at(&mut editor, "select * from ".len());
    assert_eq!(reads(&editor.take_requests()), []);
    assert!(editor.popups().menu().is_none());
}

#[test]
fn a_menu_waiting_for_the_schema_opens_when_it_comes() {
    let sql = "select * from ord";
    let (mut editor, _, _, run) = console(sql);
    let run = answer_names(&mut editor, run);
    menu_at(&mut editor, sql.len());
    assert!(editor.popups().menu().is_none(), "nothing yet");
    editor.database_message(FromHelper::Catalog {
        run,
        catalog: shop_catalog(),
    });
    assert_eq!(labels(&editor), ["orders"]);
}

#[test]
fn an_open_menu_takes_the_schema_when_it_comes() {
    let sql = "select  from orders";
    let (mut editor, _, _, run) = console(sql);
    let run = answer_names(&mut editor, run);
    menu_at(&mut editor, "select ".len());
    assert!(labels(&editor).contains(&"count".to_owned()));
    assert!(!labels(&editor).contains(&"total".to_owned()));
    editor.database_message(FromHelper::Catalog {
        run,
        catalog: shop_catalog(),
    });
    assert_eq!(labels(&editor).first().map(String::as_str), Some("id"));
    assert!(labels(&editor).contains(&"total".to_owned()));
}

#[test]
fn reconnecting_reads_again_and_drops_the_old_answer() {
    let sql = "select * from ";
    let (mut editor, _, session, run) = console(sql);
    let old = answer_names(&mut editor, run);
    editor.database_message(FromHelper::Connecting { session });
    editor.database_message(FromHelper::Opened {
        session,
        server: "PostgreSQL 17".to_owned(),
    });
    let requests = editor.take_requests();
    assert!(
        requests
            .iter()
            .any(|request| *request == Request::DatabaseCancel { run: old }),
        "{requests:?}"
    );
    let again = reads(&requests);
    assert_eq!(
        again
            .iter()
            .map(|(_, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Names]
    );
    editor.database_message(FromHelper::Catalog {
        run: old,
        catalog: shop_catalog(),
    });
    menu_at(&mut editor, sql.len());
    assert!(
        !labels(&editor).contains(&"orders".to_owned()),
        "{:?}",
        labels(&editor)
    );
    let new = answer_names(&mut editor, again[0].0);
    editor.database_message(FromHelper::Catalog {
        run: new,
        catalog: shop_catalog(),
    });
    assert!(labels(&editor).contains(&"orders".to_owned()));
}

#[test]
fn a_table_missing_from_the_cache_is_asked_for_once() {
    let sql = "select n. from notes n";
    let (mut editor, _, _, run) = console(sql);
    let run = answer_names(&mut editor, run);
    editor.database_message(FromHelper::Catalog {
        run,
        catalog: Catalog {
            truncated: true,
            ..shop_catalog()
        },
    });
    assert_eq!(reads(&editor.take_requests()), []);
    menu_at(&mut editor, end_of(sql, "n."));
    let asked = reads(&editor.take_requests());
    assert_eq!(
        asked
            .iter()
            .map(|(_, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Catalog {
            schema: Some("public".to_owned()),
            table: Some("notes".to_owned()),
        }],
        "the schema was read only in part"
    );
    key(&mut editor, "esc");
    menu_at(&mut editor, end_of(sql, "n."));
    assert_eq!(reads(&editor.take_requests()), [], "asked once");
    editor.database_message(FromHelper::Catalog {
        run: asked[0].0,
        catalog: Catalog {
            tables: vec![table("notes", &[("id", "integer"), ("body", "text")], &[])],
            truncated: false,
        },
    });
    assert_eq!(labels(&editor), ["id", "body"]);
}

#[test]
fn the_primary_cursor_s_statement_decides() {
    let sql = "select o. from orders o;\nselect c. from customers c;\n";
    let (mut editor, _) = loaded(sql);
    let (first, second) = (end_of(sql, "o."), end_of(sql, "c."));
    let selection = Selection::new(vec![Range::point(first), Range::point(second)], 1)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(editor.focused(), selection)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(Mode::Insert);
    editor
        .run("completion", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(labels(&editor), ["id", "name", "email"]);
}

#[test]
fn a_schema_name_offers_its_tables_read_when_first_asked() {
    let sql = "select * from audit.";
    let (mut editor, document) = loaded(sql);
    menu_at(&mut editor, sql.len());
    let asked = reads(&editor.take_requests());
    assert_eq!(
        asked
            .iter()
            .map(|(_, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Catalog {
            schema: Some("audit".to_owned()),
            table: None,
        }]
    );
    let recent = CatalogTable {
        view: true,
        ..table("recent", &[("id", "integer")], &[])
    };
    editor.database_message(FromHelper::Catalog {
        run: asked[0].0,
        catalog: Catalog {
            tables: vec![table("entries", &[("id", "integer")], &[]), recent],
            truncated: false,
        },
    });
    assert_eq!(labels(&editor), ["entries", "recent"]);
    let menu = editor.popups().menu().unwrap_or_else(|| panic!("no menu"));
    let details = (0..menu.len())
        .map(|n| menu.item(n).and_then(|item| item.detail.clone()))
        .collect::<Vec<_>>();
    assert_eq!(details, [None, Some("view".to_owned())]);
    key(&mut editor, "tab");
    assert_eq!(
        editor
            .document(document)
            .ok()
            .map(|doc| doc.text().to_string())
            .as_deref(),
        Some("select * from audit.entries"),
        "the table without its schema"
    );
}

#[test]
fn distinct_on_keeps_offering_columns_after_a_comma() {
    let sql = "select distinct on (id) name,  from customers";
    let (mut editor, _) = loaded(sql);
    menu_at(&mut editor, end_of(sql, "name, "));
    let labels = labels(&editor);
    assert!(labels.contains(&"email".to_owned()), "{labels:?}");
    assert!(!labels.contains(&"orders".to_owned()), "{labels:?}");
}

use std::path::PathBuf;
use std::time::{Duration, Instant};

use querion_config::Key;
use querion_config::keymap::{self, KeymapFile};
use querion_core::Rope;
use querion_db_protocol::{
    Definable, EntryKind, Error, FromHelper, KeyKind, Objects, Of, Part, Reference, RunId,
    SchemaEntry, SchemaRead, SessionId,
};
use querion_editor::{Editor, FileText, Invocation, KeyPress, Keymap, PanelKind, Place, Request};

const CONNECTIONS: &str = "[connections.shop]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     [connections.notes]\n\
     engine = \"sqlite\"\n\
     path = \"/data/notes.db\"\n";

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_working_dir(PathBuf::from("/w"));
    let databases = querion_config::Databases::parse(CONNECTIONS, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    editor.set_consoles_dir(PathBuf::from("/state/consoles"));
    editor.take_requests();
    editor
}

fn run(editor: &mut Editor, name: &str) {
    editor
        .run(name, Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{name}: {err}"));
}

fn key(editor: &mut Editor, text: &str) {
    let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
    editor
        .key(&KeyPress::new(key), Instant::now())
        .unwrap_or_else(|err| panic!("{text}: {err}"));
}

fn rows(editor: &Editor) -> Vec<String> {
    editor
        .panel_of(PanelKind::Database)
        .map_or_default(|panel| {
            panel
                .list()
                .rows()
                .iter()
                .map(|row| {
                    let mut text = format!("{}{}", "  ".repeat(usize::from(row.depth)), row.label);
                    if !row.right.is_empty() {
                        text.push_str(" | ");
                        text.push_str(&row.right);
                    }
                    text
                })
                .collect()
        })
}

/// The schema reads asked for, with their sessions.
fn reads(requests: &[Request]) -> Vec<(SessionId, RunId, SchemaRead)> {
    requests
        .iter()
        .filter_map(|request| match request {
            Request::DatabaseSchema { session, run, read } => Some((*session, *run, read.clone())),
            _ => None,
        })
        .collect()
}

fn connects(requests: &[Request]) -> Vec<String> {
    requests
        .iter()
        .filter_map(|request| match request {
            Request::DatabaseConnect { connection, .. } => Some(connection.name.clone()),
            _ => None,
        })
        .collect()
}

fn entry(name: &str, kind: EntryKind) -> SchemaEntry {
    SchemaEntry {
        name: name.to_owned(),
        kind,
    }
}

fn table(name: &str) -> SchemaEntry {
    entry(
        name,
        EntryKind::Table {
            detail: String::new(),
        },
    )
}

fn answer(editor: &mut Editor, run: RunId, entries: Vec<SchemaEntry>, more: u64) {
    editor.database_message(FromHelper::Schema { run, entries, more });
}

/// The tree shown, `shop` expanded and its schemas asked for.
fn expanded() -> (Editor, SessionId, RunId) {
    let mut editor = editor();
    run(&mut editor, "database_tree");
    assert_eq!(editor.take_requests(), []);
    key(&mut editor, "l");
    let requests = editor.take_requests();
    assert_eq!(connects(&requests), ["shop"]);
    let asked = reads(&requests);
    assert_eq!(asked.len(), 1);
    let (session, run, read) = asked[0].clone();
    assert_eq!(read, SchemaRead::Schemas { system: false });
    (editor, session, run)
}

#[test]
fn the_panel_lists_the_connections_folded() {
    let mut editor = editor();
    run(&mut editor, "database_tree");
    assert_eq!(rows(&editor), ["shop", "notes"]);
}

#[test]
fn a_level_is_read_when_its_node_opens() {
    let (mut editor, _, run) = expanded();
    assert_eq!(rows(&editor), ["shop", "  loading…", "notes"]);
    answer(
        &mut editor,
        run,
        vec![entry("public", EntryKind::Schema)],
        0,
    );
    assert_eq!(rows(&editor), ["shop", "  public", "notes"]);
    key(&mut editor, "j");
    key(&mut editor, "l");
    assert_eq!(
        rows(&editor),
        [
            "shop",
            "  public",
            "    tables",
            "    views",
            "    routines",
            "notes"
        ]
    );
    key(&mut editor, "j");
    key(&mut editor, "l");
    let asked = reads(&editor.take_requests());
    assert_eq!(
        asked
            .iter()
            .map(|(_, _, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Objects {
            schema: Some("public".to_owned()),
            objects: Objects::Tables,
            system: false,
        }]
    );
    answer(
        &mut editor,
        asked[0].1,
        vec![table("users"), table("Odd")],
        0,
    );
    assert_eq!(rows(&editor)[2], "    tables | 2");
    assert_eq!(rows(&editor)[3], "      users");
}

#[test]
fn sqlite_has_its_folders_at_the_top_and_no_routines() {
    let mut editor = editor();
    run(&mut editor, "database_tree");
    key(&mut editor, "j");
    key(&mut editor, "l");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(rows(&editor), ["shop", "notes", "  tables", "  views"]);
}

#[test]
fn an_answer_no_node_waits_for_is_dropped() {
    let (mut editor, _, run) = expanded();
    key(&mut editor, "h");
    assert_eq!(rows(&editor), ["shop", "notes"]);
    answer(
        &mut editor,
        run,
        vec![entry("public", EntryKind::Schema)],
        0,
    );
    key(&mut editor, "l");
    assert_eq!(reads(&editor.take_requests()).len(), 1, "read again");
    assert_eq!(rows(&editor), ["shop", "  loading…", "notes"]);
}

#[test]
fn a_failed_read_is_a_row_and_refresh_reads_again() {
    let (mut editor, _, run) = expanded();
    editor.database_message(FromHelper::Failed {
        of: Of::Run(run),
        error: Error::new("permission denied"),
    });
    assert_eq!(rows(&editor), ["shop", "  permission denied", "notes"]);
    key(&mut editor, "r");
    let asked = reads(&editor.take_requests());
    assert_eq!(asked.len(), 1);
    assert_eq!(rows(&editor), ["shop", "  loading…", "notes"]);
}

#[test]
fn a_long_level_says_how_many_more() {
    let (mut editor, _, run) = expanded();
    let entries = (0..5000)
        .map(|n| entry(&format!("s{n}"), EntryKind::Schema))
        .collect();
    answer(&mut editor, run, entries, 7);
    let shown = rows(&editor);
    assert_eq!(shown.len(), 5003);
    assert_eq!(shown[5001], "  and 7 more");
}

#[test]
fn the_selection_stays_on_its_node_as_levels_arrive() {
    let (mut editor, _, run) = expanded();
    key(&mut editor, "j");
    key(&mut editor, "j");
    let selected = |editor: &Editor| {
        editor
            .panel_of(PanelKind::Database)
            .and_then(|panel| panel.list().selected_key().map(str::to_owned))
    };
    let before = selected(&editor);
    answer(
        &mut editor,
        run,
        vec![entry("a", EntryKind::Schema), entry("b", EntryKind::Schema)],
        0,
    );
    assert_eq!(selected(&editor), before);
    assert_eq!(rows(&editor), ["shop", "  a", "  b", "notes"]);
}

#[test]
fn the_filter_keeps_the_parents_of_a_match() {
    let (mut editor, _, run) = expanded();
    answer(
        &mut editor,
        run,
        vec![
            entry("public", EntryKind::Schema),
            entry("audit", EntryKind::Schema),
        ],
        0,
    );
    crate::common::keys(&mut editor, "/ a u d");
    let shown: Vec<String> = editor
        .panel_of(PanelKind::Database)
        .map_or_default(|panel| {
            panel
                .list()
                .rows()
                .into_iter()
                .map(|row| row.label)
                .collect()
        });
    assert_eq!(shown, ["shop", "audit"]);
}

#[test]
fn copy_name_quotes_it_for_the_database() {
    let (mut editor, _, run) = expanded();
    answer(
        &mut editor,
        run,
        vec![entry("Odd One", EntryKind::Schema)],
        0,
    );
    key(&mut editor, "j");
    key(&mut editor, "y");
    assert_eq!(editor.message(), Some("copied \"Odd One\""));
}

#[test]
fn the_tree_session_is_read_only_and_closes_when_idle() {
    let mut editor = editor();
    run(&mut editor, "database_tree");
    let started = Instant::now();
    key(&mut editor, "l");
    let requests = editor.take_requests();
    let read_only = requests.iter().any(|request| {
        matches!(request, Request::DatabaseConnect { connection, .. } if connection.name == "shop" && connection.read_only)
    });
    assert!(read_only);
    let (session, run, _) = reads(&requests)[0].clone();
    let closes = |requests: Vec<Request>| {
        requests
            .iter()
            .filter(
                |request| matches!(request, Request::DatabaseClose { session: s } if *s == session),
            )
            .count()
    };
    editor.tick_activities(started + Duration::from_secs(700));
    assert_eq!(closes(editor.take_requests()), 0, "a read is waited for");
    answer(
        &mut editor,
        run,
        vec![entry("public", EntryKind::Schema)],
        0,
    );
    editor.tick_activities(started + Duration::from_secs(60));
    assert_eq!(closes(editor.take_requests()), 0);
    editor.tick_activities(Instant::now() + Duration::from_secs(601));
    assert_eq!(closes(editor.take_requests()), 1);
    assert_eq!(
        rows(&editor),
        ["shop", "  public", "notes"],
        "the cache stays"
    );
}

#[test]
fn ddl_from_a_console_reads_the_shown_levels_again() {
    let (mut editor, _, run) = expanded();
    answer(
        &mut editor,
        run,
        vec![entry("public", EntryKind::Schema)],
        0,
    );
    run_statement(&mut editor, "create schema audit");
    let requests = editor.take_requests();
    let asked = reads(&requests);
    assert_eq!(
        asked
            .iter()
            .map(|(_, _, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Names, SchemaRead::Schemas { system: false }],
        "completion reads again too"
    );
    assert!(
        requests
            .iter()
            .any(|request| matches!(request, Request::DatabaseCancel { .. })),
        "its first read is cancelled"
    );
    assert_eq!(
        rows(&editor),
        ["shop", "  public", "notes"],
        "kept until read"
    );
}

/// Runs `sql` in the console of `shop`, to its end.
fn run_statement(editor: &mut Editor, sql: &str) {
    key(editor, "c");
    let path = PathBuf::from("/state/consoles/shop.sql");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseConsole { path: path.clone() }]
    );
    editor.open_file(path, FileText::new(Rope::from_str(sql)), Place::Focused);
    let session = editor
        .take_requests()
        .iter()
        .find_map(|request| match request {
            Request::DatabaseConnect { session, .. } => Some(*session),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no console session"));
    editor.database_message(FromHelper::Opened {
        session,
        server: "PostgreSQL 17".to_owned(),
    });
    run(editor, "database_run");
    let requests = editor.take_requests();
    let ran = requests
        .iter()
        .find_map(|request| match request {
            Request::DatabaseRun { run, .. } => Some(*run),
            _ => None,
        })
        .unwrap_or_else(|| panic!("not run: {requests:?}"));
    editor.database_message(FromHelper::Done {
        run: ran,
        affected: None,
        elapsed_us: 1,
    });
    run(editor, "database_tree");
}

/// `shop`'s `public` tables listed, `users` and `orders`, with `users`
/// selected.
fn tables() -> Editor {
    let (mut editor, _, run) = expanded();
    answer(
        &mut editor,
        run,
        vec![entry("public", EntryKind::Schema)],
        0,
    );
    key(&mut editor, "j");
    key(&mut editor, "l");
    key(&mut editor, "j");
    key(&mut editor, "l");
    let asked = reads(&editor.take_requests());
    answer(
        &mut editor,
        asked[0].1,
        vec![table("users"), table("orders")],
        0,
    );
    key(&mut editor, "j");
    editor
}

#[test]
fn a_foreign_key_row_names_the_table_it_points_to() {
    let mut editor = tables();
    key(&mut editor, "j");
    key(&mut editor, "l");
    for _ in 0..3 {
        key(&mut editor, "j");
    }
    key(&mut editor, "l");
    let asked = reads(&editor.take_requests());
    assert_eq!(
        asked
            .iter()
            .map(|(_, _, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Parts {
            schema: Some("public".to_owned()),
            table: "orders".to_owned(),
            part: Part::Keys,
        }]
    );
    let key_entry = |name: &str, schema: Option<&str>| {
        entry(
            name,
            EntryKind::Key {
                key: KeyKind::Foreign,
                columns: "user_id".to_owned(),
                references: Some(Reference {
                    schema: schema.map(str::to_owned),
                    table: "users".to_owned(),
                    columns: "id".to_owned(),
                }),
            },
        )
    };
    answer(
        &mut editor,
        asked[0].1,
        vec![key_entry("near", None), key_entry("far", Some("auth"))],
        0,
    );
    let details = editor
        .panel_of(PanelKind::Database)
        .map_or_default(|panel| {
            panel
                .list()
                .rows()
                .into_iter()
                .filter(|row| row.label == "near" || row.label == "far")
                .map(|row| row.detail)
                .collect::<Vec<_>>()
        });
    assert_eq!(
        details,
        [
            "foreign key (user_id) → users (id)",
            "foreign key (user_id) → auth.users (id)"
        ]
    );
}

#[test]
fn a_definition_opens_as_read_only_sql() {
    let mut editor = tables();
    run(&mut editor, "database_tree_ddl");
    let asked = reads(&editor.take_requests());
    assert_eq!(
        asked
            .iter()
            .map(|(_, _, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Definition {
            schema: Some("public".to_owned()),
            object: Definable::Table("users".to_owned()),
        }]
    );
    let sql = "CREATE TABLE users (id integer);";
    editor.database_message(FromHelper::Definition {
        run: asked[0].1,
        sql: sql.to_owned(),
    });
    let doc = editor.focused_document();
    assert_eq!(doc.name(), "definition: shop: users");
    assert_eq!(doc.text().to_string(), sql);
    assert_eq!(doc.read_only(), Some(querion_editor::ReadOnly::Generated));
    assert_eq!(doc.language(), Some("sql"));
}

#[test]
fn showing_the_system_schemas_reads_the_shown_schemas_and_objects_again() {
    let mut editor = tables();
    run(&mut editor, "database_tree_system");
    assert_eq!(editor.message(), Some("system schemas shown"));
    let asked = reads(&editor.take_requests());
    assert_eq!(
        asked
            .iter()
            .map(|(_, _, read)| read.clone())
            .collect::<Vec<_>>(),
        [SchemaRead::Schemas { system: true }]
    );
    answer(
        &mut editor,
        asked[0].1,
        vec![
            entry("pg_catalog", EntryKind::Schema),
            entry("public", EntryKind::Schema),
        ],
        0,
    );
    assert_eq!(
        reads(&editor.take_requests())
            .into_iter()
            .map(|(_, _, read)| read)
            .collect::<Vec<_>>(),
        [SchemaRead::Objects {
            schema: Some("public".to_owned()),
            objects: Objects::Tables,
            system: true,
        }],
        "the open tables folder, once its schema is listed again"
    );
}

fn colored(color: Option<&str>) -> querion_config::Databases {
    let line = color.map_or_default(|color| format!("color = \"{color}\"\n"));
    let source = CONNECTIONS.replacen("user = \"me\"\n", &format!("user = \"me\"\n{line}"), 1);
    querion_config::Databases::parse(&source, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"))
}

fn tint(color: &str) -> Option<querion_config::Color> {
    querion_config::ConnectionColor::parse(color)
        .ok()
        .map(|color| color.tint)
}

/// Each row's label with its tint and label color.
fn row_colors(
    editor: &Editor,
) -> Vec<(
    String,
    Option<querion_config::Color>,
    Option<querion_config::Color>,
)> {
    editor
        .panel_of(PanelKind::Database)
        .map_or_default(|panel| {
            panel
                .list()
                .rows()
                .into_iter()
                .map(|row| (row.label, row.tint, row.label_color))
                .collect()
        })
}

#[test]
fn a_colored_connection_tints_its_rows_and_draws_its_name_in_the_color() {
    let (mut editor, _, run) = expanded();
    editor.set_databases(colored(Some("#ff0000")));
    let red = tint("#ff0000");
    let name = Some(querion_config::Color::rgb(0xff, 0, 0));
    assert_eq!(
        row_colors(&editor),
        [
            ("shop".to_owned(), red, name),
            ("loading…".to_owned(), red, None),
            ("notes".to_owned(), None, None),
        ]
    );
    answer(
        &mut editor,
        run,
        vec![
            entry("public", EntryKind::Schema),
            entry("audit", EntryKind::Schema),
        ],
        0,
    );
    assert_eq!(
        row_colors(&editor),
        [
            ("shop".to_owned(), red, name),
            ("public".to_owned(), red, None),
            ("audit".to_owned(), red, None),
            ("notes".to_owned(), None, None),
        ]
    );
    crate::common::keys(&mut editor, "/ a u d");
    assert_eq!(
        row_colors(&editor),
        [
            ("shop".to_owned(), red, name),
            ("audit".to_owned(), red, None),
        ]
    );
    editor.set_databases(colored(Some("#00ff0080")));
    assert_eq!(row_colors(&editor)[1].1, tint("#00ff0080"));
    editor.set_databases(colored(None));
    assert_eq!(
        row_colors(&editor),
        [
            ("shop".to_owned(), None, None),
            ("audit".to_owned(), None, None)
        ]
    );
}

/// Answers the focused run's columns and one row, the grid shown.
fn answer_rows(editor: &mut Editor, requests: &[Request]) {
    let run = requests
        .iter()
        .find_map(|request| match request {
            Request::DatabaseRun { run, .. } => Some(*run),
            _ => None,
        })
        .unwrap_or_else(|| panic!("not run: {requests:?}"));
    editor.database_message(FromHelper::Columns {
        run,
        columns: vec![querion_db_protocol::Column::new(
            "id",
            "",
            querion_db_protocol::Class::Number,
            None,
        )],
    });
    editor.database_message(FromHelper::Rows {
        run,
        rows: vec![vec![querion_db_protocol::Cell::text(b"1")]],
        more: false,
    });
}

#[test]
fn a_table_s_rows_are_tinted_as_its_connection_is_now() {
    let mut editor = tables();
    editor.set_databases(colored(Some("#ff0000")));
    run(&mut editor, "database_tree_rows");
    let mut requests = editor.take_requests();
    assert_eq!(connects(&requests), ["shop"]);
    let session = requests
        .iter()
        .find_map(|request| match request {
            Request::DatabaseConnect { session, .. } => Some(*session),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no rows session"));
    editor.database_message(FromHelper::Opened {
        session,
        server: "PostgreSQL 17".to_owned(),
    });
    requests.extend(editor.take_requests());
    answer_rows(&mut editor, &requests);
    let view = editor.focused();
    assert!(editor.grid_of_view(view).is_some());
    assert_eq!(editor.grid_tint(view), tint("#ff0000"));
    editor.set_databases(colored(Some("#0000ff20")));
    assert_eq!(editor.grid_tint(view), tint("#0000ff20"));
    editor.set_databases(colored(None));
    assert_eq!(editor.grid_tint(view), None);
    editor.set_databases(colored(Some("#00ff00")));
    assert_eq!(editor.grid_tint(view), tint("#00ff00"));
    let without_shop = querion_config::Databases::parse(
        "[connections.notes]\nengine = \"sqlite\"\npath = \"/data/notes.db\"\n",
        std::path::Path::new("/c"),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(without_shop);
    assert_eq!(editor.grid_tint(view), None);
}

#[test]
fn a_console_s_result_is_tinted_with_its_connection() {
    let mut editor = editor();
    editor.set_databases(colored(Some("#ffff00")));
    run(&mut editor, "database_tree");
    key(&mut editor, "c");
    let path = PathBuf::from("/state/consoles/shop.sql");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseConsole { path: path.clone() }]
    );
    editor.open_file(
        path,
        FileText::new(Rope::from_str("select 1")),
        Place::Focused,
    );
    let session = editor
        .take_requests()
        .iter()
        .find_map(|request| match request {
            Request::DatabaseConnect { session, .. } => Some(*session),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no console session"));
    editor.database_message(FromHelper::Opened {
        session,
        server: "PostgreSQL 17".to_owned(),
    });
    run(&mut editor, "database_run");
    let requests = editor.take_requests();
    answer_rows(&mut editor, &requests);
    let grid = editor
        .views()
        .map(|(id, _)| id)
        .find(|view| editor.grid_of_view(*view).is_some())
        .unwrap_or_else(|| panic!("no grid"));
    assert_eq!(editor.grid_tint(grid), tint("#ffff00"));
}

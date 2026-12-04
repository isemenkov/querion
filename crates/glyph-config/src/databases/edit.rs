use std::fmt::{self, Write as _};
use std::path::Path;

use toml_edit::{Array, Decor, DocumentMut, InlineTable, Item, Key, Table, TableLike, Value};

use super::{
    CommitMode, Connection, Databases, Engine, MYSQL_PORT, POSTGRES_PORT, PROJECTS_MAX, Place,
    TLS_MODES,
};
use crate::docker::Container;
use crate::error::ConfigError;

/// A change to `databases.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatabaseEdit {
    /// A new connection, appended.
    Add(Connection),
    /// Connection `name` written as `connection`, renamed in its place
    /// when the names differ.
    Change {
        name: String,
        connection: Connection,
    },
    Remove {
        name: String,
    },
    /// `entry` appended to the `projects` of `name`; a connection without
    /// `projects` gets `[entry]`, so it is no longer shared.
    Bind {
        name: String,
        entry: String,
    },
    /// `entries` taken from the `projects` of `name`; an emptied list
    /// stays as `[]`.
    Unbind {
        name: String,
        entries: Vec<String>,
    },
}

impl DatabaseEdit {
    /// The connection it is about.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Add(connection) => &connection.name,
            Self::Change { name, .. }
            | Self::Remove { name }
            | Self::Bind { name, .. }
            | Self::Unbind { name, .. } => name,
        }
    }
}

/// Why `databases.toml` is not changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// The file does not parse; it is never touched then.
    Errors(Vec<ConfigError>),
    Missing(String),
    Taken(String),
    TooManyProjects(String),
    /// The text written did not read back as wanted.
    NotKept(String),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Errors(errors) => {
                f.write_str("databases.toml has errors; fix them first")?;
                match errors.first() {
                    Some(first) => write!(f, ": {first}"),
                    None => Ok(()),
                }
            }
            Self::Missing(name) => write!(f, "databases.toml has no connection {name}"),
            Self::Taken(name) => write!(f, "databases.toml has a connection {name} already"),
            Self::TooManyProjects(name) => {
                write!(f, "{name} is in {PROJECTS_MAX} projects already")
            }
            Self::NotKept(name) => write!(
                f,
                "cannot change {name} in databases.toml as it is written; the file is unchanged"
            ),
        }
    }
}

/// A key's value as written.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Written {
    Text(String),
    Number(u16),
    Flag(bool),
    List(Vec<String>),
}

impl Written {
    fn value(&self) -> Value {
        match self {
            Self::Text(text) => Value::from(text.as_str()),
            Self::Number(number) => Value::from(i64::from(*number)),
            Self::Flag(flag) => Value::from(*flag),
            Self::List(list) => Value::Array(list.iter().map(String::as_str).collect()),
        }
    }
}

type Keys = Vec<(&'static str, Written)>;

/// The keys `connection` is written with, in the order a new table has
/// them; keys at their default are left out.
fn keys(connection: &Connection) -> Keys {
    let text = |value: &str| Written::Text(value.to_owned());
    let mut keys = vec![("engine", text(connection.place.engine()))];
    match &connection.place {
        Place::Sqlite { path } => keys.push(("path", text(path))),
        Place::Server(server) => {
            let socket = server.engine == Engine::Mysql && server.host.starts_with('/');
            match server.docker.as_ref().map(|docker| &docker.container) {
                Some(Container::Name(name)) => keys.push(("docker", text(name))),
                Some(compose @ Container::Compose { .. }) => {
                    keys.push(("compose", text(&compose.to_string())));
                }
                None => keys.push((if socket { "socket" } else { "host" }, text(&server.host))),
            }
            let default_port = match server.engine {
                Engine::Postgres => POSTGRES_PORT,
                Engine::Mysql => MYSQL_PORT,
            };
            if !socket && server.port != default_port {
                keys.push(("port", Written::Number(server.port)));
            }
            if let Some(docker) = &server.docker {
                if let Some(context) = &docker.context {
                    keys.push(("docker-context", text(context)));
                }
                if !docker.password {
                    keys.push(("docker-password", Written::Flag(false)));
                }
            }
            if let Some(ssh) = &server.ssh {
                keys.push(("ssh", text(ssh)));
            }
            keys.push(("user", text(&server.user)));
            if let Some(database) = &server.database {
                keys.push(("database", text(database)));
            }
            if let Some(name) = server
                .tls
                .and_then(|tls| TLS_MODES.iter().find(|(_, mode)| *mode == tls))
                .map(|(name, _)| *name)
            {
                keys.push(("tls", text(name)));
            }
            if let Some(ca) = &server.ca {
                keys.push(("ca", text(ca)));
            }
            if let Some(client) = &server.client {
                keys.push(("client-cert", text(&client.cert)));
                keys.push(("client-key", text(&client.key)));
            }
            if server.keyring {
                keys.push(("keyring", Written::Flag(true)));
            }
        }
    }
    if connection.read_only {
        keys.push(("read-only", Written::Flag(true)));
    }
    if connection.commit == CommitMode::Auto {
        keys.push(("commit", text("auto")));
    }
    if let Some(projects) = &connection.projects {
        let written = projects.iter().map(|entry| entry.written.clone()).collect();
        keys.push(("projects", Written::List(written)));
    }
    keys
}

fn get<'a>(keys: &'a Keys, key: &str) -> Option<&'a Written> {
    keys.iter()
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value)
}

/// Every connection's name and keys, in file order.
fn listed(databases: &Databases) -> Vec<(String, Keys)> {
    databases
        .iter()
        .map(|connection| (connection.name.clone(), keys(connection)))
        .collect()
}

impl Databases {
    /// The text of `databases.toml` after `edit`; `source` is `None`
    /// without a file. Only what the edit is about changes: comments,
    /// order and formatting of everything else stay. `file` only labels
    /// errors.
    ///
    /// # Errors
    ///
    /// A file with errors, a connection missing or already there, too
    /// many projects, or a result that does not read back as wanted.
    pub fn edit(
        source: Option<&str>,
        file: &Path,
        edit: &DatabaseEdit,
    ) -> Result<String, EditError> {
        let before = match source {
            Some(source) => Self::parse(source, file).map_err(EditError::Errors)?,
            None => Self::default(),
        };
        let name = edit.name();
        let found = before.get(name);
        let mut wanted = listed(&before);
        match edit {
            DatabaseEdit::Add(connection) => {
                if found.is_some() {
                    return Err(EditError::Taken(name.to_owned()));
                }
                wanted.push((connection.name.clone(), keys(connection)));
            }
            DatabaseEdit::Change { connection, .. } => {
                if found.is_none() {
                    return Err(EditError::Missing(name.to_owned()));
                }
                if connection.name != name && before.get(&connection.name).is_some() {
                    return Err(EditError::Taken(connection.name.clone()));
                }
                for (listed, keys_of) in &mut wanted {
                    if listed == name {
                        listed.clone_from(&connection.name);
                        *keys_of = keys(connection);
                    }
                }
            }
            DatabaseEdit::Remove { .. } => {
                if found.is_none() {
                    return Err(EditError::Missing(name.to_owned()));
                }
                wanted.retain(|(listed, _)| listed != name);
            }
            DatabaseEdit::Bind { entry, .. } => {
                let Some(found) = found else {
                    return Err(EditError::Missing(name.to_owned()));
                };
                let mut projects = written_projects(found);
                if !projects.contains(entry) {
                    if projects.len() >= PROJECTS_MAX {
                        return Err(EditError::TooManyProjects(name.to_owned()));
                    }
                    projects.push(entry.clone());
                }
                set_projects(&mut wanted, name, projects);
            }
            DatabaseEdit::Unbind { entries, .. } => {
                let Some(found) = found else {
                    return Err(EditError::Missing(name.to_owned()));
                };
                let Some(mut projects) = found.projects.as_ref().map(|_| written_projects(found))
                else {
                    return Ok(source.unwrap_or_default().to_owned());
                };
                projects.retain(|entry| !entries.contains(entry));
                set_projects(&mut wanted, name, projects);
            }
        }
        let text = match source {
            None => match edit {
                DatabaseEdit::Add(connection) => appended("", connection),
                _ => return Err(EditError::Missing(name.to_owned())),
            },
            Some(source) => {
                edited(source, found, edit).ok_or_else(|| EditError::NotKept(name.to_owned()))?
            }
        };
        let kept = Self::parse(&text, file).is_ok_and(|after| listed(&after) == wanted);
        if kept {
            Ok(text)
        } else {
            Err(EditError::NotKept(name.to_owned()))
        }
    }
}

fn written_projects(connection: &Connection) -> Vec<String> {
    connection
        .projects
        .iter()
        .flatten()
        .map(|entry| entry.written.clone())
        .collect()
}

fn set_projects(wanted: &mut [(String, Keys)], name: &str, projects: Vec<String>) {
    let Some((_, keys_of)) = wanted.iter_mut().find(|(listed, _)| listed == name) else {
        return;
    };
    let list = Written::List(projects);
    match keys_of.iter_mut().find(|(key, _)| *key == "projects") {
        Some((_, value)) => *value = list,
        None => keys_of.push(("projects", list)),
    }
}

/// `source` after `edit`, its line breaks kept; `None` when the file is no
/// TOML document or has no place for the edit.
fn edited(source: &str, found: Option<&Connection>, edit: &DatabaseEdit) -> Option<String> {
    let crlf = source.contains("\r\n") && !source.replace("\r\n", "").contains('\n');
    if crlf {
        let changed = edited_lf(&source.replace("\r\n", "\n"), found, edit)?;
        Some(changed.replace('\n', "\r\n"))
    } else {
        edited_lf(source, found, edit)
    }
}

fn edited_lf(source: &str, found: Option<&Connection>, edit: &DatabaseEdit) -> Option<String> {
    let mut document: DocumentMut = source.parse().ok()?;
    if let DatabaseEdit::Add(connection) = edit {
        if let Some(Item::Value(Value::InlineTable(connections))) = document.get_mut("connections")
        {
            let mut table = InlineTable::new();
            for (key, value) in keys(connection) {
                table.insert(key, value.value());
            }
            connections.insert(&connection.name, Value::InlineTable(table));
            return Some(document.to_string());
        }
        return Some(appended(source, connection));
    }
    let name = edit.name();
    if let DatabaseEdit::Remove { .. } = edit {
        remove(&mut document, name)?;
        return Some(document.to_string());
    }
    let found = found?;
    let old = keys(found);
    let new = match edit {
        DatabaseEdit::Change { connection, .. } => keys(connection),
        DatabaseEdit::Bind { entry, .. } => {
            let mut projects = written_projects(found);
            if !projects.contains(entry) {
                projects.push(entry.clone());
            }
            with_projects(&old, projects)
        }
        DatabaseEdit::Unbind { entries, .. } => {
            let mut projects = written_projects(found);
            projects.retain(|entry| !entries.contains(entry));
            with_projects(&old, projects)
        }
        DatabaseEdit::Add(_) | DatabaseEdit::Remove { .. } => return None,
    };
    let connections = document.get_mut("connections")?.as_table_like_mut()?;
    let table = connections.get_mut(name)?.as_table_like_mut()?;
    write_keys(table, &old, &new);
    if let DatabaseEdit::Change { connection, .. } = edit
        && connection.name != name
    {
        rename(document.get_mut("connections")?, name, &connection.name)?;
    }
    Some(document.to_string())
}

fn with_projects(old: &Keys, projects: Vec<String>) -> Keys {
    let mut new = old.clone();
    match new.iter_mut().find(|(key, _)| *key == "projects") {
        Some((_, value)) => *value = Written::List(projects),
        None => new.push(("projects", Written::List(projects))),
    }
    new
}

/// `source` with the table of `connection` appended after a blank line.
fn appended(source: &str, connection: &Connection) -> String {
    let mut text = source.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.trim().is_empty() && !text.ends_with("\n\n") {
        text.push('\n');
    }
    let name = Key::new(connection.name.as_str());
    let _ = writeln!(text, "[connections.{}]", name.display_repr());
    for (key, value) in keys(connection) {
        let _ = writeln!(text, "{key} = {}", value.value());
    }
    text
}

/// Sets the keys that differ between `old` and `new`, each value keeping
/// the spaces and comment around it; others stay as written.
fn write_keys(table: &mut dyn TableLike, old: &Keys, new: &Keys) {
    let engine_changed = get(old, "engine") != get(new, "engine");
    let socket = get(new, "socket").is_some();
    let present: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
    for key in present {
        let meaning_changes = engine_changed || (socket && key == "port");
        if meaning_changes && get(new, &key).is_none() {
            table.remove(&key);
        }
    }
    let mut names: Vec<&'static str> = old.iter().map(|(key, _)| *key).collect();
    for (key, _) in new {
        if !names.contains(key) {
            names.push(key);
        }
    }
    for key in names {
        let (before, after) = (get(old, key), get(new, key));
        if before == after {
            continue;
        }
        let Some(after) = after else {
            table.remove(key);
            continue;
        };
        let existing = table.get_mut(key).and_then(Item::as_value_mut);
        match (existing, after) {
            (Some(Value::Array(array)), Written::List(list)) => set_list(array, list),
            (Some(value), after) => {
                let decor = value.decor().clone();
                *value = after.value();
                *value.decor_mut() = decor;
            }
            (None, after) => {
                table.insert(key, Item::Value(after.value()));
            }
        }
    }
}

/// `array` holding `wanted`: entries gone are taken out and new ones
/// appended in the style of the last; rewritten when the order differs.
fn set_list(array: &mut Array, wanted: &[String]) {
    let wanted_has = |value: &Value| {
        value
            .as_str()
            .is_some_and(|text| wanted.iter().any(|w| w == text))
    };
    let first = array
        .get(0)
        .filter(|value| !wanted_has(value))
        .and_then(|value| value.decor().prefix().cloned());
    array.retain(|value| wanted_has(value));
    if let (Some(prefix), Some(value)) = (first, array.get_mut(0)) {
        value.decor_mut().set_prefix(prefix);
    }
    let kept: Vec<String> = array
        .iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect();
    let added: Vec<&String> = wanted
        .iter()
        .filter(|entry| !kept.contains(entry))
        .collect();
    if kept.iter().chain(added.iter().copied()).ne(wanted.iter()) {
        let decor = array.decor().clone();
        *array = wanted.iter().map(String::as_str).collect();
        *array.decor_mut() = decor;
        return;
    }
    let style = array.iter().last().map(|value| {
        let prefix = value
            .decor()
            .prefix()
            .and_then(|prefix| prefix.as_str())
            .unwrap_or_default();
        match prefix.rfind('\n') {
            Some(at) => format!("\n{}", &prefix[at + 1..]),
            None => " ".to_owned(),
        }
    });
    for entry in added {
        match &style {
            Some(prefix) => {
                let mut value = Value::from(entry.as_str());
                *value.decor_mut() = Decor::new(prefix.as_str(), "");
                array.push_formatted(value);
            }
            None => array.push(entry.as_str()),
        }
    }
}

/// Renames `old` among `connections` to `new`, keeping its place.
fn rename(connections: &mut Item, old: &str, new: &str) -> Option<()> {
    let renamed = |key: &Key| {
        Key::new(new)
            .with_leaf_decor(key.leaf_decor().clone())
            .with_dotted_decor(key.dotted_decor().clone())
    };
    match connections {
        Item::Table(table) => {
            let names: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
            let at = names.iter().position(|name| name == old)?;
            let moved: Vec<(Key, Item)> = names[at..]
                .iter()
                .filter_map(|name| table.remove_entry(name))
                .collect();
            for (index, (key, item)) in moved.into_iter().enumerate() {
                let key = if index == 0 { renamed(&key) } else { key };
                table.insert_formatted(&key, item);
            }
        }
        Item::Value(Value::InlineTable(table)) => {
            let names: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
            let at = names.iter().position(|name| name == old)?;
            let moved: Vec<(Key, Value)> = names[at..]
                .iter()
                .filter_map(|name| table.remove_entry(name))
                .collect();
            for (index, (key, value)) in moved.into_iter().enumerate() {
                let key = if index == 0 { renamed(&key) } else { key };
                table.insert_formatted(&key, value);
            }
        }
        _ => return None,
    }
    Some(())
}

/// Drops connection `name` with the comment lines directly above it.
fn remove(document: &mut DocumentMut, name: &str) -> Option<()> {
    let connections = document.get_mut("connections")?;
    let removed = connections.as_table_like_mut()?.remove(name)?;
    let Item::Table(table) = removed else {
        return Some(());
    };
    let Some(position) = table.position().filter(|_| !table.is_dotted()) else {
        return Some(());
    };
    let prefix = table
        .decor()
        .prefix()
        .and_then(|prefix| prefix.as_str())
        .unwrap_or_default();
    let kept = above_comments(prefix);
    if kept.trim().is_empty() {
        return Some(());
    }
    let kept = trim_blank_lines(kept);
    if let Some(next) = next_table(document, position) {
        let own = next
            .decor()
            .prefix()
            .and_then(|prefix| prefix.as_str())
            .unwrap_or_default()
            .to_owned();
        next.decor_mut().set_prefix(format!("{kept}{own}"));
    } else {
        let trailing = document.trailing().as_str().unwrap_or_default().to_owned();
        document.set_trailing(format!("{kept}{trailing}"));
    }
    Some(())
}

/// `prefix` without the comment lines it ends with.
fn above_comments(prefix: &str) -> &str {
    let mut end = prefix.len();
    loop {
        let body = &prefix[..end];
        let start = body
            .strip_suffix('\n')
            .unwrap_or(body)
            .rfind('\n')
            .map_or(0, |at| at + 1);
        if start == end || !prefix[start..end].trim_start().starts_with('#') {
            return &prefix[..end];
        }
        end = start;
    }
}

/// `text` without the blank lines it ends with, its last line break kept.
fn trim_blank_lines(text: &str) -> &str {
    let mut text = text;
    while let Some(rest) = text.strip_suffix('\n') {
        if rest.is_empty() || rest.ends_with('\n') {
            text = rest;
        } else {
            break;
        }
    }
    text
}

/// The header table that comes first after `position`: one at the top or
/// one level below.
fn next_table(document: &mut DocumentMut, position: isize) -> Option<&mut Table> {
    let mut best: Option<(isize, String, Option<String>)> = None;
    let mut consider = |table: &Table, outer: &str, inner: Option<&str>| {
        if let Some(at) = table.position().filter(|at| *at > position)
            && best.as_ref().is_none_or(|(best, ..)| at < *best)
        {
            best = Some((at, outer.to_owned(), inner.map(str::to_owned)));
        }
    };
    for (outer, item) in document.iter() {
        if let Item::Table(table) = item {
            consider(table, outer, None);
            for (inner, item) in table {
                if let Item::Table(table) = item {
                    consider(table, outer, Some(inner));
                }
            }
        }
    }
    let (_, outer, inner) = best?;
    let table = document.get_mut(&outer)?.as_table_mut()?;
    match inner {
        Some(inner) => table.get_mut(&inner)?.as_table_mut(),
        None => Some(table),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::databases::{ClientCertificate, ProjectEntry, Server, TlsMode};

    const FILE: &str = "/c/databases.toml";

    fn edit(source: Option<&str>, edit: &DatabaseEdit) -> String {
        Databases::edit(source, Path::new(FILE), edit).unwrap_or_else(|err| panic!("{err}"))
    }

    fn refused(source: Option<&str>, edit: &DatabaseEdit) -> String {
        match Databases::edit(source, Path::new(FILE), edit) {
            Ok(text) => panic!("{text}"),
            Err(err) => err.to_string(),
        }
    }

    fn parsed(source: &str, name: &str) -> Connection {
        Databases::parse(source, Path::new(FILE))
            .unwrap_or_else(|errors| panic!("{errors:?}"))
            .get(name)
            .cloned()
            .unwrap_or_else(|| panic!("no {name}"))
    }

    fn sqlite(name: &str, path: &str) -> Connection {
        Connection {
            name: name.to_owned(),
            place: Place::Sqlite {
                path: path.to_owned(),
            },
            read_only: false,
            commit: CommitMode::Manual,
            projects: None,
        }
    }

    fn server(name: &str, engine: Engine, host: &str) -> Connection {
        Connection {
            name: name.to_owned(),
            place: Place::Server(Server {
                engine,
                host: host.to_owned(),
                port: match engine {
                    Engine::Postgres => POSTGRES_PORT,
                    Engine::Mysql => MYSQL_PORT,
                },
                user: "me".to_owned(),
                database: None,
                tls: None,
                ca: None,
                client: None,
                keyring: false,
                ssh: None,
                docker: None,
            }),
            read_only: false,
            commit: CommitMode::Manual,
            projects: None,
        }
    }

    fn with_server(mut connection: Connection, change: impl FnOnce(&mut Server)) -> Connection {
        if let Place::Server(server) = &mut connection.place {
            change(server);
        }
        connection
    }

    fn change(name: &str, connection: Connection) -> DatabaseEdit {
        DatabaseEdit::Change {
            name: name.to_owned(),
            connection,
        }
    }

    fn remove(name: &str) -> DatabaseEdit {
        DatabaseEdit::Remove {
            name: name.to_owned(),
        }
    }

    fn bind(name: &str, entry: &str) -> DatabaseEdit {
        DatabaseEdit::Bind {
            name: name.to_owned(),
            entry: entry.to_owned(),
        }
    }

    fn unbind(name: &str, entries: &[&str]) -> DatabaseEdit {
        DatabaseEdit::Unbind {
            name: name.to_owned(),
            entries: entries.iter().map(|entry| (*entry).to_owned()).collect(),
        }
    }

    const THREE: &str = "# Connections.\n\
        \n\
        [connections.a]\n\
        engine = \"sqlite\"\n\
        path = \"/a.db\" # first\n\
        \n\
        # about b\n\
        # more about b\n\
        [connections.b]\n\
        engine = \"postgres\"\n\
        host = \"db\"   # the server\n\
        # the user\n\
        user = \"me\"\n\
        port = 5432\n\
        \n\
        [connections.c]\n\
        engine = \"sqlite\"\n\
        path = \"/c.db\"\n";

    #[test]
    fn a_new_file_holds_the_table_alone() {
        assert_eq!(
            edit(None, &DatabaseEdit::Add(sqlite("shop", "~/shop.db"))),
            "[connections.shop]\nengine = \"sqlite\"\npath = \"~/shop.db\"\n"
        );
    }

    #[test]
    fn adding_appends_after_a_blank_line_and_keeps_the_rest() {
        let full = with_server(server("shop", Engine::Postgres, "db.example.com"), |s| {
            s.port = 5433;
            s.database = Some("shop".to_owned());
            s.tls = Some(TlsMode::Verify);
            s.ca = Some("~/ca.pem".to_owned());
            s.client = Some(ClientCertificate {
                cert: "/me.pem".to_owned(),
                key: "/me.key".to_owned(),
            });
            s.keyring = true;
        });
        let full = Connection {
            read_only: true,
            commit: CommitMode::Auto,
            projects: Some(vec![
                ProjectEntry::parse("~/code/shop").unwrap_or_else(|err| panic!("{err}")),
            ]),
            ..full
        };
        let text = edit(Some(THREE), &DatabaseEdit::Add(full.clone()));
        assert_eq!(
            text,
            format!(
                "{THREE}\n[connections.shop]\n\
                 engine = \"postgres\"\n\
                 host = \"db.example.com\"\n\
                 port = 5433\n\
                 user = \"me\"\n\
                 database = \"shop\"\n\
                 tls = \"verify\"\n\
                 ca = \"~/ca.pem\"\n\
                 client-cert = \"/me.pem\"\n\
                 client-key = \"/me.key\"\n\
                 keyring = true\n\
                 read-only = true\n\
                 commit = \"auto\"\n\
                 projects = [\"~/code/shop\"]\n"
            )
        );
        assert_eq!(parsed(&text, "shop"), full);
        let no_break = edit(
            Some("# only a comment"),
            &DatabaseEdit::Add(sqlite("x", "/x")),
        );
        assert_eq!(
            no_break,
            "# only a comment\n\n[connections.x]\nengine = \"sqlite\"\npath = \"/x\"\n"
        );
        let quoted = edit(None, &DatabaseEdit::Add(sqlite("a.b", "/x")));
        assert!(quoted.starts_with("[connections.\"a.b\"]\n"), "{quoted}");
    }

    #[test]
    fn an_ssh_host_is_written_after_the_port() {
        let tunnelled = with_server(server("t", Engine::Postgres, "127.0.0.1"), |s| {
            s.port = 6432;
            s.ssh = Some("deploy@bastion".to_owned());
        });
        let text = edit(None, &DatabaseEdit::Add(tunnelled.clone()));
        assert_eq!(
            text,
            "[connections.t]\nengine = \"postgres\"\nhost = \"127.0.0.1\"\nport = 6432\nssh = \"deploy@bastion\"\nuser = \"me\"\n"
        );
        assert_eq!(parsed(&text, "t"), tunnelled);
        let direct = with_server(tunnelled.clone(), |s| s.ssh = None);
        let removed = edit(Some(&text), &change("t", direct.clone()));
        assert_eq!(parsed(&removed, "t"), direct);
        assert!(!removed.contains("ssh"), "{removed}");
    }

    #[test]
    fn a_mysql_socket_is_written_as_socket_without_a_port() {
        let socket = server("m", Engine::Mysql, "/run/mysqld/mysqld.sock");
        let text = edit(None, &DatabaseEdit::Add(socket.clone()));
        assert_eq!(
            text,
            "[connections.m]\nengine = \"mysql\"\nsocket = \"/run/mysqld/mysqld.sock\"\nuser = \"me\"\n"
        );
        assert_eq!(parsed(&text, "m"), socket);
        let host = edit(
            Some(
                "[connections.m]\nengine = \"mysql\"\nhost = \"db\"\nport = 3306\nuser = \"me\"\n",
            ),
            &change("m", socket.clone()),
        );
        assert_eq!(
            host,
            "[connections.m]\nengine = \"mysql\"\nuser = \"me\"\nsocket = \"/run/mysqld/mysqld.sock\"\n"
        );
    }

    #[test]
    fn adding_to_inline_connections_inserts_there() {
        let text = edit(
            Some("connections = { a = { engine = \"sqlite\", path = \"/a\" } }\n"),
            &DatabaseEdit::Add(sqlite("b", "/b")),
        );
        assert_eq!(parsed(&text, "b"), sqlite("b", "/b"));
        assert!(text.starts_with("connections = { a = { engine = \"sqlite\", path = \"/a\" }"));
    }

    #[test]
    fn changing_touches_the_changed_keys_only() {
        let b = with_server(server("b", Engine::Postgres, "db2"), |s| {
            s.database = Some("shop".to_owned());
        });
        let text = edit(Some(THREE), &change("b", b.clone()));
        assert_eq!(
            text,
            THREE.replace(
                "host = \"db\"   # the server\n# the user\nuser = \"me\"\nport = 5432\n",
                "host = \"db2\"   # the server\n# the user\nuser = \"me\"\nport = 5432\ndatabase = \"shop\"\n"
            )
        );
        assert_eq!(parsed(&text, "b"), b);
        let same = edit(Some(THREE), &change("b", parsed(THREE, "b")));
        assert_eq!(same, THREE);
    }

    #[test]
    fn a_key_back_at_its_default_is_dropped() {
        let source = "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\nread-only = true # careful\ncommit = \"auto\"\n";
        assert_eq!(
            edit(Some(source), &change("a", sqlite("a", "/a"))),
            "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\n"
        );
    }

    #[test]
    fn another_engine_drops_the_keys_it_has_not() {
        let text = edit(Some(THREE), &change("b", sqlite("b", "/b.db")));
        assert_eq!(
            text,
            THREE.replace(
                "engine = \"postgres\"\nhost = \"db\"   # the server\n# the user\nuser = \"me\"\nport = 5432\n",
                "engine = \"sqlite\"\npath = \"/b.db\"\n"
            )
        );
        let mysql = server("b", Engine::Mysql, "db");
        let text = edit(Some(THREE), &change("b", mysql.clone()));
        assert_eq!(parsed(&text, "b"), mysql);
        assert!(!text.contains("port"), "{text}");
    }

    #[test]
    fn a_rename_keeps_the_place() {
        let text = edit(
            Some(THREE),
            &change(
                "b",
                Connection {
                    name: "shop".to_owned(),
                    ..parsed(THREE, "b")
                },
            ),
        );
        assert_eq!(text, THREE.replace("[connections.b]", "[connections.shop]"));
        let dotted = "[connections]\na.engine = \"sqlite\"\na.path = \"/a\"\nb.engine = \"sqlite\"\nb.path = \"/b\"\n";
        assert_eq!(
            edit(Some(dotted), &change("a", sqlite("z", "/a"))),
            "[connections]\nz.engine = \"sqlite\"\nz.path = \"/a\"\nb.engine = \"sqlite\"\nb.path = \"/b\"\n"
        );
        let inline = "connections = { a = { engine = \"sqlite\", path = \"/a\" }, b = { engine = \"sqlite\", path = \"/b\" } }\n";
        assert_eq!(
            edit(Some(inline), &change("a", sqlite("z", "/a"))),
            inline.replacen("a = {", "z = {", 1)
        );
        assert_eq!(
            refused(Some(THREE), &change("b", sqlite("c", "/x"))),
            "databases.toml has a connection c already"
        );
    }

    #[test]
    fn removing_drops_the_comments_directly_above() {
        assert_eq!(
            edit(Some(THREE), &remove("b")),
            "# Connections.\n\n[connections.a]\nengine = \"sqlite\"\npath = \"/a.db\" # first\n\n[connections.c]\nengine = \"sqlite\"\npath = \"/c.db\"\n"
        );
        assert_eq!(
            edit(Some(THREE), &remove("c")),
            THREE.replace(
                "\n[connections.c]\nengine = \"sqlite\"\npath = \"/c.db\"\n",
                ""
            )
        );
        let section = "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\n\n# Production:\n\n# b\n[connections.b]\nengine = \"sqlite\"\npath = \"/b\"\n\n[connections.c]\nengine = \"sqlite\"\npath = \"/c\"\n";
        assert_eq!(
            edit(Some(section), &remove("b")),
            "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\n\n# Production:\n\n[connections.c]\nengine = \"sqlite\"\npath = \"/c\"\n"
        );
        let last = "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\n\n# Old ones:\n\n[connections.b]\nengine = \"sqlite\"\npath = \"/b\"\n";
        assert_eq!(
            edit(Some(last), &remove("b")),
            "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\n\n# Old ones:\n"
        );
        let only = "# about a\n[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\n";
        assert_eq!(edit(Some(only), &remove("a")), "");
    }

    #[test]
    fn removing_from_dotted_and_inline_tables() {
        let dotted = "[connections]\na.engine = \"sqlite\"\na.path = \"/a\"\nb.engine = \"sqlite\"\nb.path = \"/b\"\n";
        assert_eq!(
            edit(Some(dotted), &remove("a")),
            "[connections]\nb.engine = \"sqlite\"\nb.path = \"/b\"\n"
        );
        let inline = "connections = { a = { engine = \"sqlite\", path = \"/a\" }, b = { engine = \"sqlite\", path = \"/b\" } }\n";
        let text = edit(Some(inline), &remove("a"));
        assert!(
            Databases::parse(&text, Path::new(FILE))
                .is_ok_and(|d| d.get("a").is_none() && d.get("b").is_some()),
            "{text}"
        );
        assert_eq!(
            refused(Some(inline), &remove("x")),
            "databases.toml has no connection x"
        );
    }

    #[test]
    fn binding_appends_to_projects_in_their_style() {
        let shared = "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\n";
        assert_eq!(
            edit(Some(shared), &bind("a", "~/w")),
            format!("{shared}projects = [\"~/w\"]\n")
        );
        let one = format!("{shared}projects = [\"/x\"]\n");
        assert_eq!(
            edit(Some(&one), &bind("a", "/y")),
            format!("{shared}projects = [\"/x\", \"/y\"]\n")
        );
        let none = format!("{shared}projects = []\n");
        assert_eq!(
            edit(Some(&none), &bind("a", "/y")),
            format!("{shared}projects = [\"/y\"]\n")
        );
        let lines = format!("{shared}projects = [\n  \"/x\", # mine\n  \"/z\",\n]\n");
        assert_eq!(
            edit(Some(&lines), &bind("a", "/y")),
            format!("{shared}projects = [\n  \"/x\", # mine\n  \"/z\",\n  \"/y\",\n]\n")
        );
        assert_eq!(edit(Some(&one), &bind("a", "/x")), one);
        let full: Vec<String> = (0..PROJECTS_MAX).map(|n| format!("\"/p{n}\"")).collect();
        let full = format!("{shared}projects = [{}]\n", full.join(", "));
        assert_eq!(
            refused(Some(&full), &bind("a", "/y")),
            "a is in 64 projects already"
        );
    }

    #[test]
    fn unbinding_leaves_an_empty_list() {
        let shared = "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\n";
        let two = format!("{shared}projects = [\"/x\", \"/y\"]\n");
        assert_eq!(
            edit(Some(&two), &unbind("a", &["/x"])),
            format!("{shared}projects = [\"/y\"]\n")
        );
        assert_eq!(
            edit(Some(&two), &unbind("a", &["/x", "/y"])),
            format!("{shared}projects = []\n")
        );
        assert_eq!(edit(Some(shared), &unbind("a", &["/x"])), shared);
    }

    #[test]
    fn crlf_files_keep_their_line_breaks() {
        let source = THREE.replace('\n', "\r\n");
        let removed = edit(Some(&source), &remove("b"));
        assert_eq!(
            removed,
            edit(Some(THREE), &remove("b")).replace('\n', "\r\n")
        );
        let added = edit(Some(&source), &DatabaseEdit::Add(sqlite("d", "/d")));
        assert!(
            added.ends_with("\r\n\r\n[connections.d]\r\nengine = \"sqlite\"\r\npath = \"/d\"\r\n")
        );
        assert!(!added.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn a_file_with_errors_is_never_touched() {
        let message = refused(
            Some("[connections.a]\nengine = \"oracle\"\n"),
            &DatabaseEdit::Add(sqlite("b", "/b")),
        );
        assert!(
            message.starts_with("databases.toml has errors; fix them first: /c/databases.toml:2:"),
            "{message}"
        );
        assert_eq!(
            refused(None, &remove("a")),
            "databases.toml has no connection a"
        );
        assert_eq!(
            refused(Some(THREE), &DatabaseEdit::Add(sqlite("a", "/a"))),
            "databases.toml has a connection a already"
        );
    }

    fn arb_text() -> impl Strategy<Value = String> {
        "[a-z/~ \"'#\\\\.-]{1,12}".prop_map(|text| format!("/{text}"))
    }

    fn arb_connection(name: String) -> impl Strategy<Value = Connection> {
        let tls = prop_oneof![
            Just(None),
            Just(Some(TlsMode::Off)),
            Just(Some(TlsMode::Prefer)),
            Just(Some(TlsMode::Require)),
            Just(Some(TlsMode::Verify)),
        ];
        (
            0..3u8,
            arb_text(),
            "[a-z][a-z.-]{0,10}",
            1..=u16::MAX,
            proptest::option::of("[a-z_]{1,8}"),
            tls,
            any::<(bool, bool, bool)>(),
            proptest::option::of(proptest::collection::vec(arb_text(), 0..4)),
        )
            .prop_map(
                move |(
                    engine,
                    path,
                    host,
                    port,
                    database,
                    tls,
                    (keyring, read_only, auto),
                    projects,
                )| {
                    let place = match engine {
                        0 => Place::Sqlite { path },
                        _ => Place::Server(Server {
                            engine: if engine == 1 {
                                Engine::Postgres
                            } else {
                                Engine::Mysql
                            },
                            host,
                            port,
                            user: "u".to_owned(),
                            database,
                            tls,
                            ca: None,
                            client: None,
                            keyring,
                            ssh: None,
                            docker: None,
                        }),
                    };
                    let projects = projects.map(|entries| {
                        let mut entries: Vec<String> = entries;
                        entries.dedup();
                        entries
                            .iter()
                            .filter_map(|entry| ProjectEntry::parse(entry).ok())
                            .collect()
                    });
                    Connection {
                        name: name.clone(),
                        place,
                        read_only,
                        commit: if auto {
                            CommitMode::Auto
                        } else {
                            CommitMode::Manual
                        },
                        projects,
                    }
                },
            )
    }

    fn arb_connections() -> impl Strategy<Value = Vec<Connection>> {
        (1..5usize).prop_flat_map(|count| {
            (0..count)
                .map(|n| arb_connection(format!("c{n}")))
                .collect::<Vec<_>>()
        })
    }

    /// The lines of the table of connection `name` in a file of appended
    /// tables.
    fn table_lines(text: &str, name: &str) -> Vec<String> {
        let marker = format!("[connections.{name}]");
        text.split("\n\n")
            .find(|table| table.starts_with(&marker))
            .map_or_else(Vec::new, |table| table.lines().map(str::to_owned).collect())
    }

    /// Whether the lines of `before` but blank ones and `skip` appear in `after` in order.
    fn kept_in_order(before: &str, after: &str, skip: &[&str]) -> bool {
        let mut rest = after.lines();
        before
            .lines()
            .filter(|line| !line.is_empty() && !skip.contains(line))
            .all(|line| rest.any(|other| other == line))
    }

    proptest! {
        #[test]
        fn random_connections_survive_every_edit(
            connections in arb_connections(),
            other in arb_connection("c0".to_owned()),
            pick in any::<prop::sample::Index>(),
        ) {
            let mut text: Option<String> = None;
            for connection in &connections {
                text = Some(edit(text.as_deref(), &DatabaseEdit::Add(connection.clone())));
            }
            let text = text.unwrap_or_default();
            let names: Vec<&str> = connections.iter().map(|c| c.name.as_str()).collect();
            let target = names[pick.index(names.len())];
            let changed = edit(Some(&text), &change(target, Connection {
                name: target.to_owned(),
                ..other.clone()
            }));
            let own = table_lines(&text, target);
            let own: Vec<&str> = own.iter().map(String::as_str).collect();
            prop_assert!(kept_in_order(&text, &changed, &own));
            let renamed = edit(Some(&changed), &change(target, Connection {
                name: "renamed".to_owned(),
                ..other.clone()
            }));
            let order: Vec<String> = Databases::parse(&renamed, Path::new(FILE))
                .map_or_else(|_| Vec::new(), |d| d.iter().map(|c| c.name.clone()).collect());
            let expected: Vec<String> = names
                .iter()
                .map(|name| if *name == target { "renamed".to_owned() } else { (*name).to_owned() })
                .collect();
            prop_assert_eq!(order, expected);
            let removed = edit(Some(&renamed), &remove("renamed"));
            let own = table_lines(&renamed, "renamed");
            let own: Vec<&str> = own.iter().map(String::as_str).collect();
            prop_assert!(kept_in_order(&renamed, &removed, &own));
            let left = Databases::parse(&removed, Path::new(FILE)).map(|d| d.iter().count());
            prop_assert_eq!(left, Ok(names.len() - 1));
        }
    }
}

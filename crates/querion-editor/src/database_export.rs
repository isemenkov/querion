//! `database_export`: the statement of the focused grid, or the table
//! selected in the Database panel, run again in a read-only session of
//! its own, its rows written to a file by the helper. One export of each
//! source at a time; any number at once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use querion_config::Connection;
use querion_db_protocol::{Access, Export, Format, FromHelper, Of, RunId, SessionId, Sql, Table};

use crate::command::{Command, Context, Scope};
use crate::database::{Link, NewSession, Purpose, dialect_of, elapsed, error_text, one_line};
use crate::database_grid::{size, thousands};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::picker::{self, CellStyle, Item, PickerKind, Target};
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;
use crate::window::WindowId;

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "database_export",
    doc: "Write the rows of the focused grid's statement, or of the table selected in the \
          Database panel, to a file as CSV, TSV, JSON or SQL.",
    run: database_export,
    scope: Scope::Global,
}];

const NOTHING: &str = "focus a result grid, or select a table in the Database panel";
/// Said with the start of an export of a session in a transaction.
const UNSEEN: &str = "it does not see the open transaction's uncommitted rows or temporary tables";

/// How an export's session opens.
#[derive(Debug, Clone)]
enum Opening {
    Connection(Box<Connection>),
    /// A SQLite file opened by path.
    File(PathBuf),
}

/// What an export reads, and where it was asked for.
#[derive(Debug, Clone)]
struct Source {
    opening: Opening,
    sql: String,
    table: Option<Table>,
    /// What the file is named after and the messages say.
    name: String,
    of: Subject,
    /// The grid's session has a transaction open.
    in_transaction: bool,
    window: WindowId,
}

/// What an export is of: one at a time of each.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Subject {
    /// A grid's statement, by its session.
    Session(SessionId),
    /// A table of the tree, by its connection and name.
    Table(String, Table),
}

/// An export the helper runs.
#[derive(Debug, Clone)]
struct Running {
    session: SessionId,
    of: Subject,
    name: String,
    /// The file's name, as the messages say it.
    file: String,
    window: WindowId,
}

/// A source and its format, while its path is asked for and checked.
#[derive(Debug, Clone)]
struct Asked {
    source: Source,
    format: Format,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ExportState {
    /// The source the format picker and the path prompt are for.
    picking: Option<Source>,
    asking: Option<Asked>,
    checks: BTreeMap<u64, Asked>,
    next_check: u64,
    /// What waits for the answer to whether to replace its file.
    replacing: Option<(Asked, PathBuf)>,
    running: BTreeMap<RunId, Running>,
}

impl Editor {
    /// `database_export`: what to export, then its format.
    fn export_command(&mut self) {
        let source = match self.export_source() {
            Ok(source) => source,
            Err(message) => {
                self.set_message(message);
                return;
            }
        };
        if let Some(running) = self
            .database
            .export
            .running
            .values()
            .find(|running| running.of == source.of)
        {
            let text = format!(
                "{} is being exported to {}; database_cancel stops it",
                running.name, running.file
            );
            self.set_message(text);
            return;
        }
        let rows: picker::Items = Format::ALL
            .into_iter()
            .map(|format| {
                Item::new(
                    [
                        picker::Cell::matched(format.extension()),
                        picker::Cell::new(described(format), CellStyle::Dim, true),
                    ],
                    Target::ExportFormat(format),
                )
            })
            .collect();
        self.database.export.picking = Some(source);
        self.open_picker(PickerKind::ExportFormat, rows, false);
    }

    /// The table selected in the focused Database panel, else the focused
    /// grid's statement.
    fn export_source(&self) -> Result<Source, String> {
        let window = self.window.id;
        if let Some((connection, schema, name)) = self.tree_selected_table() {
            let Some(found) = self.database.connections.get(&connection) else {
                return Err(format!("databases.toml has no connection {connection}"));
            };
            let dialect = dialect_of(found);
            let table = Table { schema, name };
            let sql = format!(
                "SELECT * FROM {}",
                crate::database_tree::qualified(table.schema.as_deref(), &table.name, dialect)
            );
            return Ok(Source {
                opening: Opening::Connection(Box::new(found.clone())),
                sql,
                name: table.name.clone(),
                of: Subject::Table(connection, table.clone()),
                table: Some(table),
                in_transaction: false,
                window,
            });
        }
        if self.tree_selected_connection().is_some() {
            return Err("select a table or view".to_owned());
        }
        let run = self
            .database
            .run_of(self.focused_view().document)
            .and_then(|id| self.database.runs.get(&id))
            .ok_or(NOTHING)?;
        let session = self
            .database
            .session(run.session)
            .ok_or("the connection of this result is closed")?;
        let opening = match (session.connection_name(), &session.file) {
            (Some(name), _) => match self.database.connections.get(name) {
                Some(found) => Opening::Connection(Box::new(found.clone())),
                None => return Err(format!("databases.toml has no connection {name}")),
            },
            (None, Some(path)) => Opening::File(path.clone()),
            (None, None) => return Err("the connection of this result is closed".to_owned()),
        };
        let name = run.common_table().unwrap_or_else(|| match &opening {
            Opening::File(path) => path.file_stem().map_or_else(
                || session.name.clone(),
                |stem| stem.to_string_lossy().into_owned(),
            ),
            Opening::Connection(_) => session.name.clone(),
        });
        Ok(Source {
            opening,
            sql: run.sql().to_owned(),
            table: None,
            name,
            of: Subject::Session(session.id),
            in_transaction: session.is_in_transaction(),
            window,
        })
    }

    /// A format picked: the path is asked for, its name suggested.
    pub(crate) fn export_format_chosen(&mut self, format: Format) {
        self.close_picker();
        let Some(source) = self.database.export.picking.take() else {
            return;
        };
        let label = if self.remote.is_some() {
            "local path: "
        } else {
            "export to: "
        };
        let suggested = format!("{}.{}", file_stem(&source.name), format.extension());
        self.database.export.asking = Some(Asked { source, format });
        self.open_prompt(Prompt::with_input(PromptKind::ExportPath, label, suggested));
    }

    /// The path typed: where it is on this machine, and whether a file is
    /// there, is looked up.
    pub(crate) fn accept_export_path(&mut self, line: &str) {
        let Some(asked) = self.database.export.asking.take() else {
            return;
        };
        let typed = line.trim();
        if typed.is_empty() {
            return;
        }
        let state = &mut self.database.export;
        state.next_check += 1;
        let id = state.next_check;
        state.checks.insert(id, asked);
        let base = self
            .remote
            .is_none()
            .then(|| self.project_root().to_path_buf())
            .filter(|root| !root.as_os_str().is_empty());
        self.requests.push(Request::DatabaseExportPath {
            id,
            path: PathBuf::from(typed),
            base,
        });
    }

    /// Where the path of check `id` is, and whether a file is there; or
    /// why it cannot be written.
    pub fn export_path_checked(&mut self, id: u64, checked: Result<(PathBuf, bool), String>) {
        let Some(asked) = self.database.export.checks.remove(&id) else {
            return;
        };
        let window = asked.source.window;
        match checked {
            Err(message) => self.say_in(window, format!("cannot export there: {message}")),
            Ok((path, true)) => {
                let label = format!("replace {}? y/n", file_name(&path));
                self.database.export.replacing = Some((asked, path));
                self.in_window(window, |editor| {
                    editor.open_prompt(Prompt::new(PromptKind::ExportReplace, label));
                });
            }
            Ok((path, false)) => self.start_export(asked, path, false),
        }
    }

    /// The answer to whether to replace the file.
    pub(crate) fn answer_export_replace(&mut self, yes: bool) {
        let Some((asked, path)) = self.database.export.replacing.take() else {
            return;
        };
        if yes {
            self.start_export(asked, path, true);
        } else {
            self.set_message("nothing was exported");
        }
    }

    /// Opens the export's session and sends the export.
    fn start_export(&mut self, asked: Asked, path: PathBuf, replace: bool) {
        let Asked { source, format } = asked;
        let access = Access {
            read_only: true,
            ..Access::default()
        };
        let session = match &source.opening {
            Opening::Connection(connection) => {
                self.open_session_for(connection, None, Purpose::Export, access)
            }
            Opening::File(file) => {
                let session = self.database.add_session(NewSession {
                    name: source.name.clone(),
                    window: source.window,
                    connection: None,
                    owner: None,
                    access,
                    dialect: querion_sql::Dialect::Sqlite,
                    purpose: Purpose::Export,
                });
                self.requests.push(Request::DatabaseOpen {
                    session,
                    path: file.clone(),
                    access,
                });
                session
            }
        };
        let run = self.next_run();
        let file = file_name(&path);
        let mut text = format!("exporting {} to {file}…", source.name);
        if source.in_transaction {
            text = format!("{text}; {UNSEEN}");
        }
        self.database.export.running.insert(
            run,
            Running {
                session,
                of: source.of,
                name: source.name,
                file,
                window: source.window,
            },
        );
        self.requests.push(Request::DatabaseExport {
            session,
            run,
            export: Export {
                sql: Sql(source.sql),
                format,
                path,
                replace,
                table: source.table,
            },
        });
        self.say_in(source.window, text);
    }

    /// What the helper says of exports; false for what is not theirs.
    pub(crate) fn export_message(&mut self, message: &FromHelper) -> bool {
        match message {
            FromHelper::Exporting {
                run,
                rows,
                elapsed_us,
                ..
            } => {
                if let Some(running) = self.database.export.running.get(run) {
                    let text = format!(
                        "exporting {}: {} rows, {}",
                        running.name,
                        thousands(usize::try_from(*rows).unwrap_or(usize::MAX)),
                        elapsed(*elapsed_us)
                    );
                    let window = running.window;
                    self.say_in(window, text);
                }
                true
            }
            FromHelper::Exported {
                run, rows, bytes, ..
            } => {
                if let Some(running) = self.end_export(*run) {
                    let count = thousands(usize::try_from(*rows).unwrap_or(usize::MAX));
                    let s = if *rows == 1 { "" } else { "s" };
                    let text = format!(
                        "exported {count} row{s} to {} ({})",
                        running.file,
                        size(*bytes)
                    );
                    self.say_in(running.window, text);
                }
                true
            }
            FromHelper::Cancelled { run } => self.export_ended(*run, |running| {
                format!("the export of {} was cancelled", running.name)
            }),
            FromHelper::Failed {
                of: Of::Run(run),
                error,
            } => {
                let error = error_text(error);
                self.export_ended(*run, |running| {
                    format!("cannot export {}: {error}", running.name)
                })
            }
            FromHelper::RunClosed { run, reason } => self.export_ended(*run, |running| {
                format!("cannot export {}: {}", running.name, one_line(reason))
            }),
            FromHelper::Opened { session, .. } => self.export_link(*session, Link::Up),
            FromHelper::Connecting { session } => {
                self.export_link(*session, Link::Connecting { again: true })
            }
            FromHelper::Lost { session, .. } => self.export_link(*session, Link::Lost),
            FromHelper::State { session, .. } | FromHelper::Notice { session, .. } => {
                self.is_export_session(*session)
            }
            FromHelper::Failed {
                of: Of::Session(session),
                error,
            } => {
                let error = error_text(error);
                self.export_session_ended(*session, |name| format!("cannot export {name}: {error}"))
            }
            FromHelper::SessionClosed { session, reason } => self
                .export_session_ended(*session, |name| {
                    format!("cannot export {name}: {}", one_line(reason))
                }),
            _ => false,
        }
    }

    fn is_export_session(&self, session: SessionId) -> bool {
        self.database
            .session(session)
            .is_some_and(|open| open.purpose == Purpose::Export)
    }

    /// An export session's link, said nowhere: its export says how it
    /// went.
    fn export_link(&mut self, session: SessionId, link: Link) -> bool {
        match self.database.session_mut(session) {
            Some(open) if open.purpose == Purpose::Export => {
                open.link = link;
                true
            }
            _ => false,
        }
    }

    /// The export `run` ended; `said` of it goes to its window.
    fn export_ended(&mut self, run: RunId, said: impl FnOnce(&Running) -> String) -> bool {
        let Some(running) = self.end_export(run) else {
            return false;
        };
        let text = said(&running);
        self.say_in(running.window, text);
        true
    }

    /// The export of an export session that ended.
    fn export_session_ended(
        &mut self,
        session: SessionId,
        said: impl FnOnce(&str) -> String,
    ) -> bool {
        let run = self
            .database
            .export
            .running
            .iter()
            .find(|(_, running)| running.session == session)
            .map(|(&run, _)| run);
        match run {
            Some(run) => self.export_ended(run, |running| said(&running.name)),
            None => false,
        }
    }

    /// Forgets the export and closes its session.
    fn end_export(&mut self, run: RunId) -> Option<Running> {
        let running = self.database.export.running.remove(&run)?;
        if self
            .database
            .end_session(running.session, "the export ended")
            .is_some()
        {
            self.requests.push(Request::DatabaseClose {
                session: running.session,
            });
        }
        Some(running)
    }

    /// The export to stop: of the focused grid's session or the selected
    /// table, else the newest of this window.
    pub(crate) fn export_to_cancel(&self, focused_only: bool) -> Option<RunId> {
        let running = &self.database.export.running;
        let focused = self.export_source().ok().map(|source| source.of);
        let of_focused = running
            .iter()
            .rev()
            .find(|(_, running)| Some(&running.of) == focused.as_ref());
        let newest = || {
            running
                .iter()
                .rev()
                .find(|(_, running)| running.window == self.window.id)
        };
        let found = if focused_only {
            of_focused
        } else {
            of_focused.or_else(newest)
        };
        found.map(|(&run, _)| run)
    }

    /// Every export ends with the helper.
    pub(crate) fn exports_ended(&mut self, reason: &str) {
        let running = std::mem::take(&mut self.database.export.running);
        for running in running.into_values() {
            let text = format!("cannot export {}: {reason}", running.name);
            self.say_in(running.window, text);
        }
    }
}

const fn described(format: Format) -> &'static str {
    match format {
        Format::Csv => "comma-separated, with a header",
        Format::Tsv => "tab-separated, as PostgreSQL's COPY reads it",
        Format::Json => "an array of objects",
        Format::Jsonl => "one object per line",
        Format::Sql => "INSERT statements",
    }
}

/// A name fit for a file: path separators and controls replaced.
fn file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    match stem.trim_start_matches('.') {
        "" => "export".to_owned(),
        _ => stem,
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[allow(clippy::unnecessary_wraps)]
fn database_export(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().export_command();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_after_what_is_exported() {
        assert_eq!(file_stem("orders"), "orders");
        assert_eq!(file_stem("a/b\\c\nd"), "a_b_c_d");
        assert_eq!(file_stem(".."), "export");
        assert_eq!(file_stem(".hidden"), ".hidden");
    }
}

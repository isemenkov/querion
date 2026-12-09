use querion_config::{Connection, DatabaseEdit, Databases, Place};
use querion_db_protocol::{Access, KeyringItem, SessionId};

use super::{
    AfterEdit, ConnectionField, Form, Link, NewSession, PendingEdit, Purpose, access_of, console,
    dialect_of, form, identity, link_name, not_saved, one_line, place_of, same_account, shown_name,
};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::input::KeyPress;
use crate::mode::Mode;
use crate::picker::{self, ActionId, CellStyle, ConnectionPick, Item, PickerKind, Target};
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;

impl Editor {
    /// The connections of `databases.toml`.
    #[must_use]
    pub const fn databases(&self) -> &Databases {
        &self.database.connections
    }

    /// Sessions open keep the connection they were opened with; an open
    /// picker of the connections lists them again.
    pub fn set_databases(&mut self, databases: Databases) {
        self.database.connections = databases;
        let listing = self.window.picker.as_ref().is_some_and(|picker| {
            matches!(
                picker.kind(),
                PickerKind::Connections { .. } | PickerKind::ConnectionForm { .. }
            )
        });
        if listing {
            self.rebuild_picker();
        }
        self.tree_connections_changed();
        self.settle_tree();
    }

    /// `database_connect`: the picker of the connections.
    pub(super) fn connect_picker(&mut self) {
        self.connections_picker(console::Picking::Connect);
    }

    /// The picker of the connections, for what `picking` does with one.
    pub(crate) fn connections_picker(&mut self, picking: console::Picking) {
        self.database.console.picking = Some((self.window.id, picking));
        self.pick_connection(ConnectionPick::Open);
    }

    /// The picker of the connections, for `pick`.
    pub(super) fn pick_connection(&mut self, pick: ConnectionPick) {
        let rows = self.connection_rows();
        self.open_picker(PickerKind::Connections { pick }, rows, false);
    }

    /// The connections picker's rows; with none to list, the one that
    /// adds a connection.
    pub(crate) fn connection_rows(&self) -> picker::Items {
        let rows = self.connection_items();
        if !rows.is_empty() {
            return rows;
        }
        std::iter::once(Item::new(
            [picker::Cell::matched("Add a connection")],
            Target::NewConnection,
        ))
        .collect()
    }

    /// Changes `databases.toml`; `done` is said once it is written,
    /// then `after` follows.
    pub(super) fn edit_databases_then(
        &mut self,
        edit: DatabaseEdit,
        done: String,
        after: AfterEdit,
    ) {
        self.database.next_edit += 1;
        let id = self.database.next_edit;
        self.database.edits.insert(
            id,
            PendingEdit {
                window: self.window.id,
                after,
            },
        );
        self.requests.push(Request::DatabaseEdit { id, edit, done });
    }

    /// Change `id` to `databases.toml` was written and the file read as
    /// `databases`, or not, as `message` says.
    pub fn database_edited(&mut self, id: u64, databases: Option<Databases>, message: String) {
        let pending = self.database.edits.remove(&id);
        let written = databases.is_some();
        if let Some(databases) = databases {
            self.set_databases(databases);
        }
        let Some(PendingEdit { window, after }) = pending else {
            self.set_message(message);
            return;
        };
        match after {
            AfterEdit::CloseForm { forget } => {
                self.in_window(window, |editor| {
                    let Some(form) = &mut editor.window.form else {
                        return;
                    };
                    if !form.saving {
                        return;
                    }
                    if !written {
                        form.saving = false;
                        return;
                    }
                    editor.end_form_test();
                    editor.window.form = None;
                    let open = editor.window.picker.as_ref().is_some_and(|picker| {
                        matches!(picker.kind(), PickerKind::ConnectionForm { .. })
                    });
                    if open {
                        editor.close_picker();
                    }
                    if let Some((name, item)) = forget {
                        let label = format!("forget the old password of {name}? y/n");
                        editor.open_prompt(Prompt::new(PromptKind::ForgetPassword(item), label));
                    }
                });
            }
            AfterEdit::Removed { name, password } if written => {
                self.close_sessions_of(&name);
                let shared = password.as_ref().is_some_and(|password| {
                    self.database
                        .connections
                        .iter()
                        .filter_map(identity)
                        .any(|other| same_account(&other, password))
                });
                if let Some(password) = password.filter(|_| !shared) {
                    self.forget_password(password);
                }
            }
            AfterEdit::Removed { .. } => {}
        }
        self.say_in(window, message);
    }

    /// Closes every session of connection `name`, rolling back what it
    /// did not commit.
    pub(super) fn close_sessions_of(&mut self, name: &str) {
        let ids: Vec<SessionId> = self
            .database
            .sessions
            .iter()
            .filter(|session| session.connection.as_deref() == Some(name))
            .map(|session| session.id)
            .collect();
        for id in ids {
            self.database
                .end_session(id, &format!("{name} was removed"));
            self.database_questions_end(Some(id));
            self.requests.push(Request::DatabaseClose { session: id });
        }
    }

    /// A connection chosen in a connections picker, for its pick.
    pub(crate) fn connection_chosen(&mut self, kind: &PickerKind, name: &str) {
        self.close_picker();
        match kind {
            PickerKind::Connections {
                pick: ConnectionPick::Edit,
            } => self.edit_connection(name),
            PickerKind::Connections {
                pick: ConnectionPick::Remove,
            } => self.ask_to_remove(name),
            _ => self.connection_picked(name),
        }
    }

    /// `ret` on the row that adds a connection or on a form's field.
    pub(crate) fn form_target(&mut self, target: &Target) {
        match *target {
            Target::NewConnection => {
                self.close_picker();
                self.add_connection();
            }
            Target::FormField(field) => self.change_field(field),
            _ => {}
        }
    }

    /// The connections picker's and the form's actions that act on no
    /// row; whether `id` was one.
    pub(crate) fn connections_action(&mut self, id: ActionId, kind: &PickerKind) -> bool {
        match (id, kind) {
            (ActionId::AddConnection, _) => {
                self.close_picker();
                self.add_connection();
            }
            (ActionId::SaveConnection, _) => self.save_form(),
            (ActionId::GivePassword, _) => self.ask_form_password(),
            (ActionId::TestConnection, _) => self.test_form(),
            (ActionId::FillFromUrl, _) => self.ask_form_url(),
            (ActionId::FillFromEnv, _) => self.ask_env_file(),
            (ActionId::FindServers, _) => self.find_servers(),
            _ => return false,
        }
        true
    }

    /// `database_add`, `A-n`: the form of a new connection.
    pub(crate) fn add_connection(&mut self) {
        if self.window.mode == Mode::Insert {
            return;
        }
        let name = form::free_name("db", &self.database.connections);
        self.window.form = Some(Form::new(name));
        self.show_form();
    }

    /// The form of connection `name`.
    pub(crate) fn edit_connection(&mut self, name: &str) {
        if self.window.mode == Mode::Insert {
            return;
        }
        let Some(connection) = self.database.connections.get(name) else {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        };
        self.window.form = Some(Form::of(connection));
        self.show_form();
        self.ask_kept();
    }

    /// Opens the picker of the form again, at the field it was left on.
    pub(crate) fn show_form(&mut self) {
        let Some(form) = &self.window.form else {
            return;
        };
        let kind = PickerKind::ConnectionForm {
            title: form.title(),
        };
        let field = form.field;
        let rows = self.form_items();
        if self.open_picker(kind, rows, false).is_some()
            && let Some(picker) = &mut self.window.picker
        {
            picker.select_target(&Target::FormField(field));
        }
    }

    /// The form's rows, each field's problem with it.
    pub(crate) fn form_items(&self) -> picker::Items {
        let Some(form) = &self.window.form else {
            return picker::Items::default();
        };
        let problems = form
            .check(&self.database.connections)
            .err()
            .unwrap_or_default();
        form.items(&problems)
    }

    /// `ret` on a field: a choice steps, any other asks for its value.
    pub(crate) fn change_field(&mut self, field: ConnectionField) {
        let Some(form) = &mut self.window.form else {
            return;
        };
        if form.saving {
            let message = format!("{} is being saved", form.name());
            self.set_message(message);
            return;
        }
        if form.step(field) {
            return;
        }
        form.field = field;
        let input = form.input(field);
        let prompt = Prompt::with_input(PromptKind::FormField(field), Form::label(field), input);
        self.open_prompt(prompt);
        if field == ConnectionField::Ssh {
            self.read_ssh_hosts();
        }
    }

    /// The value typed for `field`; the form comes back.
    pub(crate) fn accept_field(&mut self, field: ConnectionField, line: &str) {
        if let Some(form) = &mut self.window.form {
            form.set(field, line);
        }
        self.show_form();
    }

    /// `esc` on the form: a changed one asks first.
    pub(crate) fn leave_form(&mut self) {
        let changed = self
            .window
            .form
            .as_ref()
            .is_some_and(|form| form.is_changed() && !form.saving);
        if changed {
            self.take_picker();
            self.open_prompt(Prompt::new(PromptKind::DiscardForm, "discard changes? y/n"));
            return;
        }
        self.end_form_test();
        self.window.form = None;
        self.close_picker();
    }

    /// `A-s` on the form: written into `databases.toml` when every value
    /// is good; the form closes once it is. A password given goes to the
    /// keyring first, asked about when the form does not keep it there.
    pub(crate) fn save_form(&mut self) {
        let Some(form) = &self.window.form else {
            return;
        };
        if form.saving {
            self.set_message(format!("{} is being saved", form.name()));
            return;
        }
        let connection = match form.check(&self.database.connections) {
            Ok(connection) => connection,
            Err(problems) => {
                self.set_message(not_saved(&problems));
                return;
            }
        };
        if let Some(original) = form.original()
            && !form.is_changed()
        {
            let message = format!("{original} is unchanged");
            self.end_form_test();
            self.window.form = None;
            self.close_picker();
            self.set_message(message);
            return;
        }
        if form.is_server()
            && let Some(password) = form.password().cloned()
        {
            if !form.keyring() {
                let label = format!(
                    "keep the password of {} in the keyring? y/n",
                    connection.name
                );
                self.take_picker();
                self.open_prompt(Prompt::new(PromptKind::KeepFormPassword, label));
                return;
            }
            if let Some(item) = identity(&connection) {
                self.store_then_save(item, password);
                return;
            }
        }
        self.write_form(true);
    }

    /// Writes the form's connection into `databases.toml`; `stored` is
    /// false when the keyring did not keep its password.
    pub(crate) fn write_form(&mut self, stored: bool) {
        let Some(form) = &self.window.form else {
            return;
        };
        let connection = match form.check(&self.database.connections) {
            Ok(connection) => connection,
            Err(problems) => {
                self.set_message(not_saved(&problems));
                return;
            }
        };
        let name = connection.name.clone();
        let forget = self.old_identity(form, &connection);
        let (edit, mut done) = match form.original() {
            None => (DatabaseEdit::Add(connection), format!("{name} added")),
            Some(original) => (
                DatabaseEdit::Change {
                    name: original.to_owned(),
                    connection,
                },
                format!("{name} saved"),
            ),
        };
        if !stored {
            done.push_str("; the keyring is not available, its password will be asked");
        }
        if let Some(form) = &mut self.window.form {
            form.saving = true;
        }
        self.edit_databases_then(edit, done, AfterEdit::CloseForm { forget });
    }

    /// The keyring item of the connection the form changes, when its
    /// identity changes and no other connection has it: its password is
    /// not moved, only offered to be forgotten.
    pub(super) fn old_identity(
        &self,
        form: &Form,
        connection: &Connection,
    ) -> Option<(String, KeyringItem)> {
        let original = form.original()?;
        let old = self
            .database
            .connections
            .get(original)
            .filter(|old| matches!(&old.place, Place::Server(server) if server.keyring))
            .and_then(identity)?;
        let same = identity(connection).is_some_and(|new| same_account(&new, &old));
        let shared = self
            .database
            .connections
            .iter()
            .filter(|other| other.name != original)
            .filter_map(identity)
            .any(|other| same_account(&other, &old));
        (!same && !shared && form.kept != Some(false)).then(|| (connection.name.clone(), old))
    }

    /// A key in a question about a connection, a password or the form.
    pub(crate) fn connection_prompt_key(&mut self, kind: &PromptKind, press: &KeyPress) {
        if let PromptKind::FormSecret(which) = kind {
            self.form_secret_key(*which, press);
            return;
        }
        self.window.prompt = None;
        let yes = crate::editor::yes_key(press);
        match kind {
            PromptKind::KeepFormPassword => self.answer_keep_form_password(press),
            PromptKind::ForgetPassword(item) if yes => self.forget_password(item.clone()),
            PromptKind::DiscardForm if yes => {
                self.end_form_test();
                self.window.form = None;
            }
            PromptKind::DiscardForm => self.show_form(),
            PromptKind::RemoveConnection(name) if yes => self.remove_connection(name),
            _ => {}
        }
    }

    /// Asks whether to remove connection `name`.
    pub(crate) fn ask_to_remove(&mut self, name: &str) {
        if self.database.connections.get(name).is_none() {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        }
        let kind = PromptKind::RemoveConnection(name.to_owned());
        self.open_prompt(Prompt::new(kind, format!("remove {name}? y/n")));
    }

    /// Removes connection `name` from `databases.toml`; once written its
    /// sessions close and its password goes.
    pub(super) fn remove_connection(&mut self, name: &str) {
        let password = self
            .database
            .connections
            .get(name)
            .filter(
                |connection| matches!(&connection.place, Place::Server(server) if server.keyring),
            )
            .and_then(identity);
        self.edit_databases_then(
            DatabaseEdit::Remove {
                name: name.to_owned(),
            },
            format!("{name} removed"),
            AfterEdit::Removed {
                name: name.to_owned(),
                password,
            },
        );
    }

    /// The rows of the connections picker, in file order.
    pub(crate) fn connection_items(&self) -> picker::Items {
        self.database
            .connections
            .iter()
            .map(|connection| {
                let state = self
                    .database
                    .of_connection(&connection.name)
                    .map_or("", |session| link_name(session.link));
                let cells = [
                    picker::Cell::matched(shown_name(&connection.name, &connection.place)),
                    picker::Cell::new(connection.place.engine(), CellStyle::Dim, true),
                    picker::Cell::new(one_line(&place_of(connection)), CellStyle::Dim, true),
                    picker::Cell::new(state, CellStyle::Dim, false),
                ];
                Item::new(cells, Target::Connection(connection.name.clone()))
            })
            .collect()
    }

    /// A connection chosen in the picker, for what it was opened for.
    pub(crate) fn connection_picked(&mut self, name: &str) {
        use console::Picking;
        let picking = self
            .database
            .console
            .picking
            .take()
            .filter(|(window, _)| *window == self.window.id)
            .map_or(Picking::Connect, |(_, picking)| picking);
        match picking {
            Picking::Connect => self.connect(name),
            Picking::Console => self.open_console(name),
            Picking::Attach(document) => self.attach(document, name),
        }
    }

    /// A connection chosen to connect to: opened, or made the one
    /// statements run in when it is open.
    pub(crate) fn connect(&mut self, name: &str) {
        if let Some(at) = self.database.sessions.iter().position(|session| {
            session.connection.as_deref() == Some(name)
                && session.owner.is_none()
                && session.purpose == Purpose::User
        }) {
            let session = self.database.sessions.remove(at);
            let message = match session.link {
                Link::Lost => format!("{name} is disconnected; its next statement connects"),
                _ => format!("statements run in {name}"),
            };
            self.database.sessions.push(session);
            self.set_message(message);
            return;
        }
        let Some(connection) = self.database.connections.get(name).cloned() else {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        };
        self.open_session(&connection, None);
    }

    /// A session of `connection`, owned by `owner`, asked to open.
    pub(crate) fn open_session(
        &mut self,
        connection: &Connection,
        owner: Option<DocumentId>,
    ) -> SessionId {
        self.open_session_for(connection, owner, Purpose::User, access_of(connection))
    }

    /// A session of `connection` for `purpose`, asked to open.
    pub(crate) fn open_session_for(
        &mut self,
        connection: &Connection,
        owner: Option<DocumentId>,
        purpose: Purpose,
        access: Access,
    ) -> SessionId {
        let session = self.database.add_session(NewSession {
            name: connection.name.clone(),
            window: self.window.id,
            connection: Some(connection.name.clone()),
            owner,
            access,
            dialect: dialect_of(connection),
            purpose,
        });
        self.requests.push(Request::DatabaseConnect {
            session,
            connection: connection.clone(),
        });
        session
    }
}

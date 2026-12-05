//! The connection form's password and what fills it: a test of its
//! values, the keyring asked whether it has one and given one on save,
//! a URL and a `.env` file.

use std::path::{Path, PathBuf};

use querion_config::{Fill, KeyCode, Modifiers, Place, parse_env, parse_url};
use querion_db_protocol::{FromHelper, KeyringItem, Of, SessionId};

use super::{error_text, identity, one_line, same_account};
use crate::editor::Editor;
use crate::input::{KeyPress, has_command_modifier, printable};
use crate::picker::PickerKind;
use crate::prompt::{FormSecret, Prompt, PromptKind};
use crate::question::Answer;
use crate::request::Request;
use crate::window::WindowId;

/// A session opened to test a form's values, closed once it answers.
#[derive(Debug, Clone)]
pub(crate) struct FormTest {
    window: WindowId,
    /// The form's password, offered when the helper first asks.
    given: Option<Answer>,
    /// The last password the helper was answered with.
    answered: Option<Answer>,
}

/// What waits for the keyring, and the window of the form asking.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeyringWaits {
    stores: Vec<(KeyringItem, WindowId)>,
    has: Vec<(KeyringItem, WindowId)>,
}

/// The session a message of the helper is about.
const fn session_of(message: &FromHelper) -> Option<SessionId> {
    match message {
        FromHelper::Opened { session, .. }
        | FromHelper::Notice { session, .. }
        | FromHelper::State { session, .. }
        | FromHelper::SessionClosed { session, .. }
        | FromHelper::Lost { session, .. }
        | FromHelper::Connecting { session }
        | FromHelper::Secret { session, .. }
        | FromHelper::Keep { session, .. }
        | FromHelper::Failed {
            of: Of::Session(session),
            ..
        } => Some(*session),
        _ => None,
    }
}

impl Editor {
    /// Whether the form's picker is open here.
    fn form_shown(&self) -> bool {
        self.window
            .picker
            .as_ref()
            .is_some_and(|picker| matches!(picker.kind(), PickerKind::ConnectionForm { .. }))
    }

    /// The form's rows built again where it is shown.
    pub(super) fn refresh_form(&mut self) {
        if self.form_shown() {
            self.rebuild_picker();
        }
    }

    fn form_busy(&mut self) -> bool {
        let Some(form) = &self.window.form else {
            return true;
        };
        if form.saving {
            let message = format!("{} is being saved", form.name());
            self.set_message(message);
            return true;
        }
        false
    }

    /// `A-k`: asks for the password.
    pub(crate) fn ask_form_password(&mut self) {
        if self.form_busy() {
            return;
        }
        let Some(form) = &self.window.form else {
            return;
        };
        if !form.is_server() {
            self.set_message("a SQLite file has no password");
            return;
        }
        let label = format!("password for {}: ", form.name());
        self.open_prompt(Prompt::new(
            PromptKind::FormSecret(FormSecret::Password),
            label,
        ));
    }

    /// `A-u`: asks for a connection URL.
    pub(crate) fn ask_form_url(&mut self) {
        if self.form_busy() {
            return;
        }
        self.open_prompt(Prompt::new(
            PromptKind::FormSecret(FormSecret::Url),
            "connection URL: ",
        ));
    }

    /// A key in a secret prompt of the form: `ret` takes the input,
    /// `esc` drops it; both bring the form back.
    pub(crate) fn form_secret_key(&mut self, which: FormSecret, press: &KeyPress) {
        for key in std::iter::once(press.key).chain(press.fallback) {
            let plain = key.mods.is_empty();
            let ctrl = key.mods == Modifiers::CTRL;
            let Some(prompt) = &mut self.window.prompt else {
                return;
            };
            match key.code {
                KeyCode::Enter if plain => {
                    let answer = Answer::new(prompt.input().to_owned());
                    self.window.prompt = None;
                    let message = self.accept_form_secret(which, answer);
                    self.show_form();
                    if let Some(message) = message {
                        self.set_message(message);
                    }
                }
                KeyCode::Esc if plain => {
                    self.window.prompt = None;
                    self.show_form();
                }
                KeyCode::Char('c') if ctrl => {
                    self.window.prompt = None;
                    self.show_form();
                }
                KeyCode::Backspace if plain => prompt.backspace(),
                KeyCode::Delete if plain => prompt.delete(),
                KeyCode::Left if plain => prompt.left(),
                KeyCode::Right if plain => prompt.right(),
                KeyCode::Home if plain => prompt.home(),
                KeyCode::Char('a') if ctrl => prompt.home(),
                KeyCode::End if plain => prompt.end(),
                KeyCode::Char('e') if ctrl => prompt.end(),
                KeyCode::Char('u') if ctrl => prompt.clear_to_start(),
                KeyCode::Char('w') if ctrl => prompt.delete_word_back(),
                _ if key == press.key && !has_command_modifier(key) => {
                    match printable(press.text.as_deref()) {
                        Some(text) => prompt.insert(text),
                        None => continue,
                    }
                }
                _ => continue,
            }
            return;
        }
    }

    /// Takes what the secret prompt was answered with; the message to
    /// say once the form is back.
    fn accept_form_secret(&mut self, which: FormSecret, answer: Answer) -> Option<String> {
        match which {
            FormSecret::Password => {
                let password = (!answer.as_str().is_empty()).then_some(answer);
                if let Some(form) = &mut self.window.form {
                    form.give_password(password);
                    form.field = super::ConnectionField::Password;
                }
                None
            }
            FormSecret::Url if answer.as_str().trim().is_empty() => None,
            FormSecret::Url => Some(match parse_url(answer.as_str()) {
                Ok(fill) => {
                    let dir = self.working_dir.clone();
                    self.fill_form(&fill, "URL", &dir)
                }
                Err(why) => format!("URL not taken: {why}"),
            }),
        }
    }

    /// `A-v`: asks for the `.env` file to fill the form from, the
    /// working directory's offered.
    pub(crate) fn ask_env_file(&mut self) {
        if self.form_busy() {
            return;
        }
        self.open_prompt(Prompt::with_input(
            PromptKind::EnvFile,
            ".env file: ",
            ".env".to_owned(),
        ));
    }

    /// The `.env` file typed, relative to the working directory or from
    /// `~/`: read to fill the form, which comes back.
    pub(crate) fn accept_env_file(&mut self, line: &str) {
        let typed = line.trim();
        let path = match typed.strip_prefix("~/") {
            _ if typed.is_empty() => None,
            Some(rest) => self.home.as_deref().map(|home| home.join(rest)),
            None => Some(self.working_dir.join(typed)),
        };
        self.show_form();
        let Some(path) = path else {
            if !typed.is_empty() {
                self.set_message("no home directory to read ~/ from");
            }
            return;
        };
        self.database.next_env += 1;
        let id = self.database.next_env;
        let dir = path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
        self.database.env_reads.insert(id, (self.window.id, dir));
        self.requests.push(Request::DatabaseEnv { id, path });
    }

    /// The `.env` read for `A-v` `id`, or why not.
    pub fn database_env_read(&mut self, id: u64, read: Result<Answer, String>) {
        let Some((window, dir)) = self.database.env_reads.remove(&id) else {
            return;
        };
        self.in_window(window, |editor| {
            if editor.window.form.as_ref().is_none_or(|form| form.saving) {
                return;
            }
            let fill = read.and_then(|text| parse_env(text.as_str()));
            let message = match fill {
                Ok(fill) => {
                    let message = editor.fill_form(&fill, ".env", &dir);
                    if let Some(form) = editor.window.form.as_ref().filter(|form| form.is_server())
                    {
                        let host = form.host().to_owned();
                        editor.check_env_host(&host);
                    }
                    message
                }
                Err(why) => format!(".env not taken: {why}"),
            };
            editor.refresh_form();
            editor.set_message(message);
        });
    }

    /// The form takes `fill`, read from `from`, a relative SQLite file
    /// in `dir`; the message says what was not taken.
    fn fill_form(&mut self, fill: &Fill, from: &str, dir: &Path) -> String {
        let dir = dir.to_str().filter(|dir| dir.starts_with('/'));
        if let Some(form) = &mut self.window.form {
            form.fill(fill, dir);
        }
        let mut message = format!("filled from {from}");
        if fill.password.is_some() {
            message.push_str(", password given");
        }
        for note in &fill.notes {
            message.push_str("; ");
            message.push_str(note);
        }
        message
    }

    /// `A-t`: a session opened with the form's values, read-only, and
    /// closed once it says the server or the error.
    pub(crate) fn test_form(&mut self) {
        if self.form_busy() {
            return;
        }
        let Some(form) = &self.window.form else {
            return;
        };
        let mut connection = match form.connection() {
            Ok(connection) => connection,
            Err(problems) => {
                let message = match problems.first() {
                    Some(problem) => {
                        format!("{}: {}; not tested", problem.field.key(), problem.text)
                    }
                    None => "not tested".to_owned(),
                };
                self.set_message(message);
                return;
            }
        };
        connection.read_only = true;
        let given = form.password().cloned();
        let name = connection.name.clone();
        self.end_form_test();
        let session = self.database.new_session_id();
        self.database.tests.insert(
            session,
            FormTest {
                window: self.window.id,
                given,
                answered: None,
            },
        );
        if let Some(form) = &mut self.window.form {
            form.testing = Some(session);
        }
        self.requests.push(Request::DatabaseConnect {
            session,
            connection,
        });
        self.set_message(format!("testing {name}…"));
    }

    /// Closes the test of the form here.
    pub(crate) fn end_form_test(&mut self) {
        let Some(session) = self
            .window
            .form
            .as_mut()
            .and_then(|form| form.testing.take())
        else {
            return;
        };
        if self.database.tests.remove(&session).is_some() {
            self.database_questions_end(Some(session));
            self.requests.push(Request::DatabaseClose { session });
        }
    }

    /// The helper's `message` when it is about a test; whether it was.
    pub(crate) fn test_message(&mut self, message: &FromHelper) -> bool {
        let Some(session) = session_of(message) else {
            return false;
        };
        let Some(running) = self.database.tests.get_mut(&session) else {
            return false;
        };
        let window = running.window;
        match message {
            FromHelper::Opened { server, .. } => {
                let said = format!("connected: {}", one_line(server));
                self.test_ended(session, said, true);
            }
            FromHelper::Failed { error, .. } => {
                let said = format!("cannot connect: {}", error_text(error));
                self.test_ended(session, said, false);
            }
            FromHelper::SessionClosed { reason, .. } | FromHelper::Lost { reason, .. } => {
                let said = format!("cannot connect: {}", one_line(reason));
                self.test_ended(session, said, false);
            }
            FromHelper::Secret { ask, prompt, .. } => {
                if let Some(given) = running.given.take() {
                    running.answered = Some(given.clone());
                    self.requests.push(Request::DatabaseAnswer {
                        ask: *ask,
                        answer: Some(given),
                    });
                } else {
                    self.in_window(window, |editor| {
                        if editor.form_shown() {
                            editor.take_picker();
                        }
                    });
                    self.database_ask(session, *ask, one_line(prompt));
                }
            }
            FromHelper::Keep { ask, .. } => self.requests.push(Request::DatabaseKeep {
                ask: *ask,
                keep: false,
            }),
            FromHelper::Notice { text, .. } => self.say_in(window, one_line(text)),
            _ => {}
        }
        true
    }

    /// The test `session` ended with `text`; `connected` keeps the
    /// password it was answered with in its form.
    fn test_ended(&mut self, session: SessionId, said: String, connected: bool) {
        let Some(ended) = self.database.tests.remove(&session) else {
            return;
        };
        self.database_questions_end(Some(session));
        self.requests.push(Request::DatabaseClose { session });
        self.in_window(ended.window, |editor| {
            let Some(form) = &mut editor.window.form else {
                return;
            };
            if form.testing != Some(session) {
                return;
            }
            form.testing = None;
            if connected
                && !form.saving
                && let Some(answered) = ended.answered
            {
                form.give_password(Some(answered));
            }
            editor.set_message(said);
            editor.refresh_form();
        });
    }

    /// A password typed for test `session`, or refused; the form comes
    /// back.
    pub(crate) fn test_answered(&mut self, session: SessionId, answer: Option<&Answer>) {
        let Some(test) = self.database.tests.get_mut(&session) else {
            return;
        };
        test.answered = answer.cloned();
        if test.window == self.window.id {
            self.show_form();
        }
    }

    /// Asks the keyring whether it has the password of the form's
    /// connection, which keeps it there.
    pub(crate) fn ask_kept(&mut self) {
        let Some(form) = &self.window.form else {
            return;
        };
        let Some(item) = form
            .original()
            .and_then(|name| self.database.connections.get(name))
            .filter(
                |connection| matches!(&connection.place, Place::Server(server) if server.keyring),
            )
            .and_then(identity)
        else {
            return;
        };
        self.database
            .keyring
            .has
            .push((item.clone(), self.window.id));
        self.requests.push(Request::DatabaseHas { item });
    }

    /// The keyring answered whether it has `item`.
    pub(crate) fn kept_answered(&mut self, item: &KeyringItem, kept: Option<bool>) {
        let has = &mut self.database.keyring.has;
        let Some(at) = has.iter().position(|(asked, _)| asked == item) else {
            return;
        };
        let (_, window) = has.remove(at);
        self.in_window(window, |editor| {
            let connections = &editor.database.connections;
            let Some(form) = &mut editor.window.form else {
                return;
            };
            let same = form
                .original()
                .and_then(|name| connections.get(name))
                .and_then(identity)
                .is_some_and(|own| same_account(&own, item));
            if same {
                form.kept = kept;
                editor.refresh_form();
            }
        });
    }

    /// Saving the form, whose password is to be kept: given to the
    /// keyring first, the file written once it answered.
    pub(crate) fn store_then_save(&mut self, item: KeyringItem, password: Answer) {
        if let Some(form) = &mut self.window.form {
            form.saving = true;
        }
        self.database
            .keyring
            .stores
            .push((item.clone(), self.window.id));
        self.requests
            .push(Request::DatabaseStore { item, password });
    }

    /// The keyring kept `item`'s password, or not: the form is written,
    /// with `keyring` as before when it was not.
    pub(crate) fn stored(&mut self, item: &KeyringItem, kept: bool) {
        let stores = &mut self.database.keyring.stores;
        let Some(at) = stores.iter().position(|(asked, _)| asked == item) else {
            return;
        };
        let (_, window) = stores.remove(at);
        self.in_window(window, |editor| {
            let Some(form) = &mut editor.window.form else {
                return;
            };
            if !form.saving {
                return;
            }
            form.saving = false;
            if !kept {
                let before = form.keyring_before();
                form.set_keyring(before);
            }
            editor.write_form(kept);
        });
    }

    /// The helper ended: what waited for it is dropped, and a form
    /// waiting for the keyring can be saved again.
    pub(crate) fn keyring_ended(&mut self) {
        self.database.tests.clear();
        self.database.env_reads.clear();
        let waits = std::mem::take(&mut self.database.keyring);
        for (_, window) in waits.stores {
            self.in_window(window, |editor| {
                if let Some(form) = &mut editor.window.form {
                    form.saving = false;
                }
            });
        }
        if let Some(form) = &mut self.window.form {
            form.testing = None;
        }
    }

    /// The answer to whether to keep the form's password.
    pub(crate) fn answer_keep_form_password(&mut self, press: &KeyPress) {
        let key = |c: char| super::pressed(press, c);
        let Some(form) = &mut self.window.form else {
            return;
        };
        if key('y') {
            form.set_keyring(true);
        } else if key('n') {
            form.give_password(None);
        } else {
            self.show_form();
            return;
        }
        self.show_form();
        self.save_form();
    }
}

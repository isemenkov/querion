//! Push, pull and fetch: the jobs asked for, the questions git and ssh
//! ask in the minibuffer and the remotes picker of a first push.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use querion_config::{KeyCode, Modifiers};
use querion_db_protocol::{AskId, SessionId};
use querion_git::{Remote, SyncCommand};
use zeroize::Zeroizing;

use crate::command::{Command, Context, Scope};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::git_status::StatusAt;
use crate::input::{KeyPress, has_command_modifier, printable};
use crate::picker::{Cell, CellStyle, Item, PickerKind, Target};
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;

pub(crate) const BUILTIN: [Command; 4] = [
    Command {
        name: "git_push",
        doc: "Push the branch to its upstream; without one, pick a remote and set it.",
        run: git_push,
        scope: Scope::Global,
    },
    Command {
        name: "git_pull",
        doc: "Pull the branch's upstream, fast-forward only.",
        run: git_pull,
        scope: Scope::Global,
    },
    Command {
        name: "git_fetch",
        doc: "Fetch the branch's remote, or every remote without one.",
        run: git_fetch,
        scope: Scope::Global,
    },
    Command {
        name: "git_cancel",
        doc: "Stop the running push, pull or fetch.",
        run: git_cancel,
        scope: Scope::Global,
    },
];

/// How a push, pull or fetch went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutcome {
    Fetched,
    /// The commits a pull brought; none: already up to date.
    Pulled(usize),
    /// Pushed to the upstream, `origin/main`.
    Pushed(String),
    /// A push had nothing to send.
    PushedNothing,
    NotRepo,
    /// The repository runs a sync already, this one.
    Busy(SyncCommand),
    /// A pull with modified documents in the repository.
    Unsaved,
    /// The branch has no upstream to pull.
    NoUpstream(String),
    /// A fast-forward is not possible; the upstream.
    Diverged(String),
    /// The remote has commits the branch lacks.
    Rejected,
    Detached,
    /// A push without upstream in a repository without remotes.
    NoRemote,
    /// A push without upstream: the remotes to pick from, for `branch`
    /// of the repository at `root`.
    Remotes {
        root: PathBuf,
        branch: String,
        remotes: Vec<Remote>,
    },
    Cancelled,
    /// The first line saying why.
    Failed(String),
}

/// The text typed as an answer: shown by `Debug` as `Answer(..)`, so it
/// never reaches a log, and overwritten when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Answer(Zeroizing<String>);

impl Answer {
    #[must_use]
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The bytes, moved and not copied.
    #[must_use]
    pub fn into_bytes(mut self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(std::mem::take(&mut *self.0).into_bytes())
    }
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Answer(..)")
    }
}

/// Who asks a question, with its number there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// The git or ssh of a job.
    Sync { job: u64, ask: u64 },
    /// The ssh of a remote Querion's connection.
    Ssh { ask: u64 },
    /// The database helper, for a session.
    Database { session: SessionId, ask: AskId },
    /// The ssh of a database's tunnel, in its connect attempt.
    DatabaseSsh { attempt: u64, ask: u64 },
}

#[derive(Debug, Clone)]
struct Question {
    asker: Asker,
    kind: PromptKind,
    label: String,
}

impl Question {
    /// Of git or ssh, with the text it prompts with.
    fn of_git(asker: Asker, prompt: String) -> Self {
        let kind = if querion_git::is_secret(&prompt) {
            PromptKind::Secret
        } else {
            PromptKind::Answer
        };
        let mut label = prompt;
        label.truncate(label.trim_end().len());
        label.push(' ');
        Self { asker, kind, label }
    }
}

/// The question a prompt shown asks.
#[derive(Debug, Clone)]
struct Asking {
    prompt: u64,
    question: Question,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SyncState {
    seq: u64,
    running: BTreeMap<u64, SyncCommand>,
    /// Waiting for the minibuffer, oldest first.
    questions: VecDeque<Question>,
    asking: Option<Asking>,
}

impl SyncState {
    /// Emptied for another project; the sequence goes on, so a late
    /// answer for this one matches nothing.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            seq: self.seq,
            ..Self::default()
        };
    }
}

impl Editor {
    /// `git_push`, `git_pull`, `git_fetch`: asks for the
    /// command in the focused document's repository, else the working
    /// directory's; a push with `remote` pushes there and sets it as the
    /// upstream.
    pub(crate) fn git_sync(&mut self, command: SyncCommand, at: StatusAt, remote: Option<String>) {
        self.git_sync.seq += 1;
        let job = self.git_sync.seq;
        self.git_sync.running.insert(job, command);
        let modified = if command == SyncCommand::Pull {
            self.documents
                .values()
                .filter(|doc| doc.is_modified())
                .filter_map(|doc| doc.path().map(PathBuf::from))
                .collect()
        } else {
            Vec::new()
        };
        self.requests.push(Request::GitSync {
            job,
            command,
            at,
            remote,
            modified,
        });
    }

    /// Whether a push, pull or fetch runs.
    #[must_use]
    pub fn git_syncing(&self) -> bool {
        !self.git_sync.running.is_empty()
    }

    /// `git_cancel`: stops every running sync.
    fn cancel_git_sync(&mut self) {
        if self.git_sync.running.is_empty() {
            self.set_message("nothing to cancel");
            return;
        }
        let jobs = self.git_sync.running.keys().copied().collect();
        self.requests.push(Request::GitSyncCancel { jobs });
    }

    /// Git or ssh of job `job` asks `prompt`; the answer goes back as
    /// `Request::GitSyncAnswer` with `ask`. It opens in the minibuffer at
    /// once, or once the open prompt, picker or explorer closes.
    pub fn git_sync_ask(&mut self, job: u64, ask: u64, prompt: String) {
        if !self.git_sync.running.contains_key(&job) {
            self.requests
                .push(Request::GitSyncAnswer { ask, answer: None });
            return;
        }
        self.ask(Question::of_git(Asker::Sync { job, ask }, prompt));
    }

    /// The ssh of the connection asks `prompt`; the answer goes back as
    /// `Request::RemoteAnswer` with `ask`, opened as `git_sync_ask`'s.
    pub fn ssh_ask(&mut self, ask: u64, prompt: String) {
        self.ask(Question::of_git(Asker::Ssh { ask }, prompt));
    }

    /// The ssh of a database's tunnel asks `prompt` in connect attempt
    /// `attempt`; `Request::DatabaseSshAnswer` answers, opened as
    /// `git_sync_ask`'s.
    pub fn database_ssh_ask(&mut self, attempt: u64, ask: u64, prompt: String) {
        self.ask(Question::of_git(
            Asker::DatabaseSsh { attempt, ask },
            prompt,
        ));
    }

    /// Connect attempt `attempt` of a database's tunnel ended: its
    /// questions are dropped, the open one's prompt closed.
    pub fn database_ssh_questions_end(&mut self, attempt: u64) {
        self.drop_questions(
            |asker| matches!(asker, Asker::DatabaseSsh { attempt: of, .. } if of == attempt),
        );
    }

    /// The database helper asks for the password of `session`; the answer
    /// goes back as `Request::DatabaseAnswer`, opened as `git_sync_ask`'s.
    pub(crate) fn database_ask(&mut self, session: SessionId, ask: AskId, label: String) {
        self.ask(Question {
            asker: Asker::Database { session, ask },
            kind: PromptKind::Secret,
            label,
        });
    }

    /// The database helper asks whether to keep the password of
    /// `session`; `Request::DatabaseKeep` answers.
    pub(crate) fn database_ask_to_keep(&mut self, session: SessionId, ask: AskId, label: String) {
        self.ask(Question {
            asker: Asker::Database { session, ask },
            kind: PromptKind::KeepPassword,
            label,
        });
    }

    fn ask(&mut self, question: Question) {
        self.git_sync.questions.push_back(question);
        self.open_offer();
    }

    /// Whether a window shows the prompt.
    fn prompt_shown(&self, id: u64) -> bool {
        self.all_windows()
            .filter_map(|window| window.prompt.as_ref())
            .any(|prompt| prompt.id() == id)
    }

    /// Opens the oldest waiting question when nothing else is open here
    /// and no window shows one; true when one opened.
    pub(crate) fn open_question(&mut self) -> bool {
        if self.window.prompt.is_some()
            || self.window.picker.is_some()
            || self.window.explorer.is_some()
        {
            return false;
        }
        if let Some(asking) = &self.git_sync.asking {
            if self.prompt_shown(asking.prompt) {
                return false;
            }
            self.put_question_back();
        }
        let Some(question) = self.git_sync.questions.pop_front() else {
            return false;
        };
        let prompt = Prompt::new(question.kind.clone(), question.label.clone());
        let id = prompt.id();
        self.open_prompt(prompt);
        self.git_sync.asking = Some(Asking {
            prompt: id,
            question,
        });
        true
    }

    fn put_question_back(&mut self) {
        if let Some(asking) = self.git_sync.asking.take() {
            self.git_sync.questions.push_front(asking.question);
        }
    }

    /// The question open here is put back first in line when something
    /// else takes the minibuffer.
    pub(crate) fn displace_question(&mut self) {
        let open = self.window.prompt.as_ref().map(Prompt::id);
        if let Some(asking) = &self.git_sync.asking
            && open == Some(asking.prompt)
        {
            self.put_question_back();
        }
    }

    /// Drops the questions of the askers `of` picks, closing the prompt
    /// of one that is shown.
    fn drop_questions(&mut self, of: impl Fn(Asker) -> bool) {
        self.git_sync
            .questions
            .retain(|question| !of(question.asker));
        if let Some(Asking { prompt, .. }) = self
            .git_sync
            .asking
            .take_if(|asking| of(asking.question.asker))
        {
            for window in self.all_windows_mut() {
                window.prompt.take_if(|open| open.id() == prompt);
            }
        }
    }

    /// A session of the database helper closed, or every one with `None`.
    pub(crate) fn database_questions_end(&mut self, of: Option<SessionId>) {
        self.drop_questions(|asker| {
            matches!(asker, Asker::Database { session, .. } if of.is_none_or(|of| of == session))
        });
    }

    /// A key in the question whether to keep a password: `y` keeps, `n`
    /// and `esc` do not, others do nothing, as it opens by itself.
    pub(crate) fn keep_password_key(&mut self, press: &KeyPress) {
        for key in std::iter::once(press.key).chain(press.fallback) {
            let plain = key.mods.is_empty();
            let keep = match key.code {
                KeyCode::Char('y') if plain => true,
                KeyCode::Char('n') | KeyCode::Esc if plain => false,
                KeyCode::Char('c') if key.mods == Modifiers::CTRL => false,
                _ => continue,
            };
            if let Some(question) = self.close_question()
                && let Asker::Database { ask, .. } = question.asker
            {
                self.requests.push(Request::DatabaseKeep { ask, keep });
            }
            return;
        }
    }

    /// A key in a question's prompt: `ret` answers, `esc` refuses, `C-c`
    /// stops the job; the line keys edit.
    pub(crate) fn question_key(&mut self, press: &KeyPress) {
        for key in std::iter::once(press.key).chain(press.fallback) {
            let plain = key.mods.is_empty();
            let ctrl = key.mods == Modifiers::CTRL;
            let Some(prompt) = &mut self.window.prompt else {
                return;
            };
            match key.code {
                KeyCode::Enter if plain => {
                    let answer = Answer::new(prompt.input().to_owned());
                    self.answer_question(Some(answer), false);
                }
                KeyCode::Esc if plain => self.answer_question(None, false),
                KeyCode::Char('c') if ctrl => self.answer_question(None, true),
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

    /// Closes the prompt open here and gives the question it asked.
    fn close_question(&mut self) -> Option<Question> {
        let open = self.window.prompt.take()?.id();
        let asking = self
            .git_sync
            .asking
            .take_if(|asking| asking.prompt == open)?;
        Some(asking.question)
    }

    /// Closes the question's prompt with `answer`, `None` refusing;
    /// `stop` also stops its job.
    fn answer_question(&mut self, answer: Option<Answer>, stop: bool) {
        let Some(question) = self.close_question() else {
            return;
        };
        match question.asker {
            Asker::Ssh { ask } => self.requests.push(Request::RemoteAnswer {
                ask,
                answer: answer.filter(|_| !stop),
            }),
            Asker::DatabaseSsh { ask, .. } => self.requests.push(Request::DatabaseSshAnswer {
                ask,
                answer: answer.filter(|_| !stop),
            }),
            Asker::Database { ask, session } => {
                self.test_answered(session, answer.as_ref());
                self.requests.push(Request::DatabaseAnswer { ask, answer });
            }
            Asker::Sync { job, ask } => {
                self.requests.push(Request::GitSyncAnswer { ask, answer });
                if stop {
                    self.requests
                        .push(Request::GitSyncCancel { jobs: vec![job] });
                }
            }
        }
    }

    /// Whether a question of the connection's ssh waits for what is open
    /// to close.
    pub(crate) fn ssh_question_held(&self) -> bool {
        self.git_sync.asking.is_none()
            && self
                .git_sync
                .questions
                .iter()
                .any(|question| matches!(question.asker, Asker::Ssh { .. }))
    }

    /// The connection attempt ended: the ssh questions are dropped, the
    /// open one's prompt closed.
    pub fn ssh_questions_end(&mut self) {
        self.drop_questions(|asker| matches!(asker, Asker::Ssh { .. }));
    }

    /// Job `job` ended with `outcome`; its questions are dropped.
    pub fn git_sync_done(&mut self, job: u64, outcome: SyncOutcome) {
        let Some(command) = self.git_sync.running.remove(&job) else {
            return;
        };
        self.drop_questions(|asker| matches!(asker, Asker::Sync { job: of, .. } if of == job));
        let name = command.name();
        let message = match outcome {
            SyncOutcome::Fetched => "fetched".to_owned(),
            SyncOutcome::Pulled(0) | SyncOutcome::PushedNothing => "already up to date".to_owned(),
            SyncOutcome::Pulled(1) => "pulled 1 commit".to_owned(),
            SyncOutcome::Pulled(n) => format!("pulled {n} commits"),
            SyncOutcome::Pushed(to) => format!("pushed to {to}"),
            SyncOutcome::NotRepo => "not a git repository".to_owned(),
            SyncOutcome::Busy(running) => format!("{} is running", running.name()),
            SyncOutcome::Unsaved => "save or close modified files first".to_owned(),
            SyncOutcome::NoUpstream(branch) => format!("no upstream for {branch}"),
            SyncOutcome::Diverged(upstream) => {
                format!("cannot fast-forward: the branch and {upstream} diverged")
            }
            SyncOutcome::Rejected => "push rejected: pull first".to_owned(),
            SyncOutcome::Detached => "not on a branch".to_owned(),
            SyncOutcome::NoRemote => "no remote to push to".to_owned(),
            SyncOutcome::Remotes {
                root,
                branch,
                remotes,
            } => {
                self.pick_remote(root, branch, &remotes);
                return;
            }
            SyncOutcome::Cancelled => format!("{name} cancelled"),
            SyncOutcome::Failed(line) => format!("{name} failed: {line}"),
        };
        self.set_message(message);
        self.open_offer();
    }

    /// The remotes picker of a first push of `branch`.
    fn pick_remote(&mut self, root: PathBuf, branch: String, remotes: &[Remote]) {
        let items = remotes
            .iter()
            .map(|remote| {
                Item::new(
                    [
                        Cell::matched(remote.name.as_str()),
                        Cell::styled(remote.url.as_str(), CellStyle::Dim),
                    ],
                    Target::Remote(remote.name.clone()),
                )
            })
            .collect();
        let message = format!("no upstream for {branch}");
        let kind = PickerKind::Remotes { root, branch };
        if self.open_picker(kind, items, false).is_none() {
            self.set_message(message);
        }
    }

    /// A remote chosen in the remotes picker: the push runs there.
    pub(crate) fn push_to_remote(&mut self, kind: &PickerKind, remote: String) {
        if let PickerKind::Remotes { root, .. } = kind {
            let at = StatusAt {
                path: None,
                dir: root.clone(),
            };
            self.git_sync(SyncCommand::Push, at, Some(remote));
        }
    }
}

fn run_sync(ctx: &mut Context<'_>, command: SyncCommand) {
    let editor = ctx.editor_mut();
    let at = editor.status_at();
    editor.git_sync(command, at, None);
}

#[allow(clippy::unnecessary_wraps)]
fn git_push(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    run_sync(ctx, SyncCommand::Push);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_pull(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    run_sync(ctx, SyncCommand::Pull);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_fetch(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    run_sync(ctx, SyncCommand::Fetch);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_cancel(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().cancel_git_sync();
    Ok(())
}

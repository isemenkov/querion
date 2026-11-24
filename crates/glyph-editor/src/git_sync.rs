//! Push, pull and fetch: the jobs asked for, their progress in the
//! message, the questions git and ssh ask in the minibuffer and the
//! remotes picker of a first push.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use glyph_config::{KeyCode, Modifiers};
use glyph_git::{Remote, SyncCommand};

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
pub struct Answer(String);

impl Answer {
    #[must_use]
    pub fn new(text: String) -> Self {
        Self(text)
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Answer(..)")
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

/// A question asked by a job's git or ssh, or with no job by the ssh
/// of a remote Glyph's connection.
#[derive(Debug, Clone)]
struct Question {
    job: Option<u64>,
    ask: u64,
    prompt: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SyncState {
    seq: u64,
    running: BTreeMap<u64, SyncCommand>,
    /// Waiting for the minibuffer, oldest first.
    questions: VecDeque<Question>,
    /// The question the open prompt answers.
    asking: Option<Question>,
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
        self.set_message(format!("{}…", command.name()));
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

    /// Job `job`'s newest progress, `receiving objects 45%`.
    pub fn git_sync_progress(&mut self, job: u64, progress: &str) {
        if let Some(command) = self.git_sync.running.get(&job) {
            let message = format!("{}: {progress}", command.name());
            self.set_message(message);
        }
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
        self.git_sync.questions.push_back(Question {
            job: Some(job),
            ask,
            prompt,
        });
        self.open_offer();
    }

    /// The ssh of the connection asks `prompt`; the answer goes back as
    /// `Request::RemoteAnswer` with `ask`, opened as `git_sync_ask`'s.
    pub fn ssh_ask(&mut self, ask: u64, prompt: String) {
        self.git_sync.questions.push_back(Question {
            job: None,
            ask,
            prompt,
        });
        self.open_offer();
    }

    /// Opens the oldest waiting question when nothing else is open; true
    /// when one opened.
    pub(crate) fn open_question(&mut self) -> bool {
        if self.window.prompt.is_some()
            || self.window.picker.is_some()
            || self.window.explorer.is_some()
        {
            return false;
        }
        let Some(question) = self.git_sync.questions.pop_front() else {
            return false;
        };
        let kind = if glyph_git::is_secret(&question.prompt) {
            PromptKind::Secret
        } else {
            PromptKind::Answer
        };
        let label = format!("{} ", question.prompt.trim_end());
        self.open_prompt(Prompt::new(kind, label));
        self.git_sync.asking = Some(question);
        true
    }

    /// The open question is put back first in line when something else
    /// takes the minibuffer.
    pub(crate) fn displace_question(&mut self) {
        if self
            .window
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.kind().answers_git())
            && let Some(question) = self.git_sync.asking.take()
        {
            self.git_sync.questions.push_front(question);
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

    /// Closes the question's prompt with `answer`, `None` refusing;
    /// `stop` also stops its job.
    fn answer_question(&mut self, answer: Option<Answer>, stop: bool) {
        self.window.prompt = None;
        let Some(question) = self.git_sync.asking.take() else {
            return;
        };
        let Some(job) = question.job else {
            self.requests.push(Request::RemoteAnswer {
                ask: question.ask,
                answer: answer.filter(|_| !stop),
            });
            return;
        };
        self.requests.push(Request::GitSyncAnswer {
            ask: question.ask,
            answer,
        });
        if stop {
            self.requests
                .push(Request::GitSyncCancel { jobs: vec![job] });
        }
    }

    /// The connection attempt ended: the ssh questions are dropped, the
    /// open one's prompt closed.
    pub fn ssh_questions_end(&mut self) {
        self.git_sync
            .questions
            .retain(|question| question.job.is_some());
        if self
            .git_sync
            .asking
            .as_ref()
            .is_some_and(|question| question.job.is_none())
        {
            self.git_sync.asking = None;
            if self
                .window
                .prompt
                .as_ref()
                .is_some_and(|prompt| prompt.kind().answers_git())
            {
                self.window.prompt = None;
            }
        }
    }

    /// Job `job` ended with `outcome`; its questions are dropped.
    pub fn git_sync_done(&mut self, job: u64, outcome: SyncOutcome) {
        let Some(command) = self.git_sync.running.remove(&job) else {
            return;
        };
        self.git_sync
            .questions
            .retain(|question| question.job != Some(job));
        if self
            .git_sync
            .asking
            .as_ref()
            .is_some_and(|question| question.job == Some(job))
        {
            self.git_sync.asking = None;
            if self
                .window
                .prompt
                .as_ref()
                .is_some_and(|prompt| prompt.kind().answers_git())
            {
                self.window.prompt = None;
            }
        }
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

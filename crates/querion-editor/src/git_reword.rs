//! Rewording a commit from the git log: the message document, opened
//! for the commit under the cursor, and the rewrite its save runs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use querion_git::{ObjectId, Operation, SyncCommand};

use crate::command::{Command, Context, Scope};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::git::Repo;
use crate::git_log::NOT_IN_LOG;
use crate::prompt::{Prompt, PromptKind};
use crate::request::{Place, Request};
use crate::window::WindowId;

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "git_log_reword",
    doc: "Change the message of the commit under the cursor in the git log; saving it rewrites the commit and those after it.",
    run: git_log_reword,
    scope: Scope::Global,
}];

/// Where `HEAD` was when a message document was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewordHead {
    pub id: ObjectId,
    /// The branch's full name; `None` detached.
    pub branch: Option<String>,
}

/// A commit to reword.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reword {
    pub repo: Repo,
    pub id: ObjectId,
    /// `<git dir>/REWORD_EDITMSG`.
    pub file: PathBuf,
    /// The comment prefix the file's comment lines start with.
    pub comment: String,
    pub head: RewordHead,
}

/// Why a commit is not reworded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewordRefusal {
    /// `HEAD` does not reach it.
    NotOnBranch,
    /// One is stopped in the repository.
    Operation(Operation),
    /// A sync runs in the repository.
    Busy(SyncCommand),
}

/// A message document written and ready to open, or why none is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewordMessage {
    Ready(Reword),
    Refused(RewordRefusal),
    /// A remote branch contains the commit.
    Pushed,
}

/// How a reword went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewordOutcome {
    Reworded {
        subject: String,
        /// The commits rewritten and what they became, the reworded one
        /// first, `HEAD` last.
        moved: Vec<(ObjectId, ObjectId)>,
    },
    /// Nothing but comments and blank lines in the message.
    Empty,
    /// The message is the one the commit has.
    Unchanged,
    /// `HEAD` is elsewhere than when the message opened.
    Moved,
    Refused(RewordRefusal),
    /// A call of git failed; the first line it wrote.
    Failed(String),
}

impl RewordOutcome {
    /// Whether the commit has the message its document holds.
    #[must_use]
    pub const fn done(&self) -> bool {
        matches!(self, Self::Reworded { .. } | Self::Unchanged)
    }
}

#[derive(Debug, Clone)]
struct Message {
    reword: Reword,
    /// Once open.
    document: Option<DocumentId>,
}

#[derive(Debug, Clone)]
struct Asked {
    seq: u64,
    window: WindowId,
    repo: Repo,
    id: ObjectId,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RewordState {
    seq: u64,
    /// The newest message asked for.
    asked: Option<Asked>,
    /// By the path of their file, one per repository.
    messages: BTreeMap<PathBuf, Message>,
}

impl RewordState {
    /// Emptied for another project; the sequence goes on, so a late
    /// answer for this one matches nothing.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            seq: self.seq,
            ..Self::default()
        };
    }
}

fn short(id: &ObjectId) -> &str {
    id.as_str().get(..7).unwrap_or(id.as_str())
}

impl Editor {
    /// `git_log_reword`: asks for the message document of the commit
    /// under the primary cursor of the focused log view; one already
    /// open in the repository is shown as it is.
    fn reword_from_log(&mut self) {
        let Some((repo, commit)) = self.focused_log_commit() else {
            self.set_message(NOT_IN_LOG);
            return;
        };
        let (repo, id) = (repo.clone(), commit.id.clone());
        let path = repo.git_dir.join(querion_git::REWORD_FILE);
        if let Some(open) = self.document_at(&path) {
            let reworded = self
                .git_reword
                .messages
                .get(&path)
                .filter(|message| message.document == Some(open))
                .map(|message| message.reword.id.clone());
            if let Some(reworded) = reworded {
                self.show_document(open).ok();
                if reworded != id {
                    self.set_message(format!("already rewording {}", short(&reworded)));
                }
                return;
            }
            if self.close_buffer_of(open, false).is_err() {
                self.set_message(format!("save or close {} first", querion_git::REWORD_FILE));
                return;
            }
        }
        self.ask_reword(repo, id, false);
    }

    fn ask_reword(&mut self, repo: Repo, id: ObjectId, confirmed: bool) {
        self.git_reword.seq += 1;
        let seq = self.git_reword.seq;
        self.git_reword.asked = Some(Asked {
            seq,
            window: self.window.id,
            repo: repo.clone(),
            id: id.clone(),
        });
        self.requests.push(Request::GitRewordMessage {
            seq,
            repo,
            id,
            confirmed,
        });
    }

    /// The answer to the question of a pushed commit: `y` opens its
    /// message, any other key does nothing.
    pub(crate) fn answer_git_reword(&mut self, yes: bool, repo: Repo, id: ObjectId) {
        if yes {
            self.ask_reword(repo, id, true);
        }
    }

    /// The answer to `Request::GitRewordMessage` `seq`; dropped unless it
    /// is the newest. True when taken.
    pub fn git_reword_message(&mut self, seq: u64, result: Result<RewordMessage, String>) -> bool {
        let Some(asked) = self.git_reword.asked.take_if(|asked| asked.seq == seq) else {
            return false;
        };
        let window = asked.window;
        self.in_window(window, |editor| editor.reword_answered(asked, result))
            .is_some()
    }

    fn reword_answered(&mut self, asked: Asked, result: Result<RewordMessage, String>) {
        match result {
            Ok(RewordMessage::Ready(reword)) => {
                let path = reword.file.clone();
                let document = self.document_at(&path);
                self.git_reword
                    .messages
                    .insert(path.clone(), Message { reword, document });
                if let Some(id) = document {
                    self.pick_language(id);
                }
                self.requests.push(Request::Open {
                    path,
                    place: Place::Focused,
                });
            }
            Ok(RewordMessage::Pushed) => {
                let question = format!("{} is already pushed; rewrite it? (y/n)", short(&asked.id));
                let Asked { repo, id, .. } = asked;
                self.open_prompt(Prompt::new(PromptKind::GitReword { repo, id }, question));
            }
            Ok(RewordMessage::Refused(refusal)) => self.reword_refused(&refusal, &asked.id),
            Err(message) => self.set_message(format!("cannot start a reword: {message}")),
        }
    }

    fn reword_refused(&mut self, refusal: &RewordRefusal, id: &ObjectId) {
        let message = match refusal {
            RewordRefusal::NotOnBranch => format!("{} is not on the current branch", short(id)),
            RewordRefusal::Operation(operation) => format!("finish the {} first", operation.name()),
            RewordRefusal::Busy(running) => format!("{} is running", running.name()),
        };
        self.set_message(message);
    }

    /// Whether `path` is the file of a reword's message document.
    pub(crate) fn is_reword_path(&self, path: &Path) -> bool {
        self.git_reword.messages.contains_key(path)
    }

    /// Takes the document opened at `path` as the message document when
    /// it is its file.
    pub(crate) fn reword_message_opened(&mut self, id: DocumentId, path: &Path) {
        if let Some(message) = self.git_reword.messages.get_mut(path)
            && message
                .document
                .is_none_or(|open| !self.documents.contains_key(&open))
        {
            message.document = Some(id);
        }
    }

    fn reword_message(&self, document: DocumentId) -> Option<&Message> {
        self.documents.get(&document)?;
        self.git_reword
            .messages
            .values()
            .find(|message| message.document == Some(document))
    }

    /// Whether the document is the open message of a reword.
    #[must_use]
    pub fn is_reword_message(&self, document: DocumentId) -> bool {
        self.reword_message(document).is_some()
    }

    /// A save of `document` finished; a reword's message rewords.
    pub(crate) fn reword_saved(&mut self, document: DocumentId) {
        if let Some(message) = self.reword_message(document) {
            let reword = message.reword.clone();
            self.requests.push(Request::GitReword(Box::new(reword)));
        }
    }

    /// The outcome of `Request::GitReword` with the message in `file`:
    /// reworded, the log's cursors go to the new commits and the message
    /// document closes, unless edited since, when it goes on rewording
    /// the new commit; otherwise it stays.
    pub fn git_reworded(&mut self, file: &Path, outcome: RewordOutcome) {
        let message = match outcome {
            RewordOutcome::Reworded { subject, moved } => {
                self.reworded(file, &subject, moved);
                return;
            }
            RewordOutcome::Empty => "empty message, not reworded".to_owned(),
            RewordOutcome::Unchanged => "message unchanged".to_owned(),
            RewordOutcome::Moved => "the branch moved, reword again".to_owned(),
            RewordOutcome::Refused(refusal) => {
                if let Some(message) = self.git_reword.messages.get(file) {
                    let id = message.reword.id.clone();
                    self.reword_refused(&refusal, &id);
                }
                return;
            }
            RewordOutcome::Failed(line) => format!("reword failed: {line}"),
        };
        self.set_message(message);
    }

    fn reworded(&mut self, file: &Path, subject: &str, moved: Vec<(ObjectId, ObjectId)>) {
        let hash = moved
            .first()
            .map_or_default(|(_, new)| short(new).to_owned());
        let said = match moved.len() {
            0 | 1 => format!("reworded {hash} {subject}"),
            n => format!("reworded {hash}, {n} commits rewritten"),
        };
        let mut closed = Ok(false);
        if let Some(mut message) = self.git_reword.messages.remove(file) {
            let moved: BTreeMap<ObjectId, ObjectId> = moved.into_iter().collect();
            self.move_log_commits(&message.reword.repo, &moved);
            closed = message
                .document
                .filter(|&id| self.documents.contains_key(&id))
                .map_or(Ok(false), |id| self.close_buffer_of(id, false));
            if closed.is_err() {
                let to = |id: &ObjectId| moved.get(id).unwrap_or(id).clone();
                message.reword.id = to(&message.reword.id);
                message.reword.head.id = to(&message.reword.head.id);
                self.git_reword.messages.insert(file.to_path_buf(), message);
            }
        }
        self.set_message(said);
        if closed == Ok(true) {
            self.dashboard_after_last_close();
        }
    }
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_reword(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().reword_from_log();
    Ok(())
}

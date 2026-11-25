//! Commit and amend: the commit message document, opened from the
//! repository's staged changes, and the commit its save runs.

use std::path::{Path, PathBuf};

use crate::command::{Command, Context, Scope};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::git::Repo;
use crate::git_status::StatusAt;
use crate::request::{Place, Request};

/// The language the message document takes when one is configured.
pub const COMMIT_LANGUAGE: &str = "git-commit";

pub(crate) const BUILTIN: [Command; 2] = [
    Command {
        name: "git_commit",
        doc: "Open a commit message for the staged changes; saving it commits.",
        run: git_commit,
        scope: Scope::Global,
    },
    Command {
        name: "git_commit_amend",
        doc: "Open the last commit's message to amend it with the staged changes; saving it amends.",
        run: git_commit_amend,
        scope: Scope::Global,
    },
];

/// A message document written and ready to open, or why none is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitMessage {
    Ready {
        repo: Repo,
        /// `<git dir>/COMMIT_EDITMSG`.
        path: PathBuf,
        /// The comment prefix the document's comment lines start with.
        comment: String,
    },
    NotRepo,
    NothingStaged,
    /// Amending in a repository without commits.
    NoCommit,
}

/// How a commit went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    Committed {
        hash: String,
        subject: String,
    },
    /// Nothing but comments and blank lines in the message.
    Empty,
    /// A conflicted file is left; the first one, relative to the root.
    Conflicted(PathBuf),
    /// `git commit` failed; the first line it wrote.
    Failed(String),
}

#[derive(Debug, Clone)]
struct Message {
    repo: Repo,
    path: PathBuf,
    comment: String,
    amend: bool,
    /// Once open.
    document: Option<DocumentId>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CommitState {
    seq: u64,
    /// The newest message asked for, amending or not.
    asked: Option<(u64, bool)>,
    message: Option<Message>,
}

impl CommitState {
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
    /// `git_commit` and `git_commit_amend`: writes the message
    /// document of the focused document's repository, else the working
    /// directory's, and opens it once written.
    pub(crate) fn git_commit(&mut self, amend: bool) {
        self.git_commit.seq += 1;
        let seq = self.git_commit.seq;
        self.git_commit.asked = Some((seq, amend));
        let at = StatusAt {
            path: self.focused_document().path().map(Path::to_path_buf),
            dir: self.working_dir.clone(),
        };
        let open = self
            .documents
            .values()
            .filter_map(|doc| doc.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name == glyph_git::MESSAGE_FILE)
            })
            .map(Path::to_path_buf)
            .collect();
        self.requests.push(Request::GitCommitMessage {
            seq,
            at,
            amend,
            open,
        });
    }

    /// The answer to `Request::GitCommitMessage` `seq`; dropped unless it
    /// is the newest. A message document already open keeps its text and
    /// comment prefix. True when taken.
    pub fn git_commit_message(&mut self, seq: u64, result: Result<CommitMessage, String>) -> bool {
        let amend = match self.git_commit.asked {
            Some((asked, amend)) if asked == seq => amend,
            _ => return false,
        };
        self.git_commit.asked = None;
        match result {
            Ok(CommitMessage::Ready {
                repo,
                path,
                comment,
            }) => {
                let document = self.document_at(&path);
                let comment = match &self.git_commit.message {
                    Some(kept) if kept.path == path && document.is_some() => kept.comment.clone(),
                    _ => comment,
                };
                self.git_commit.message = Some(Message {
                    repo,
                    path: path.clone(),
                    comment,
                    amend,
                    document,
                });
                if let Some(id) = document {
                    self.pick_language(id);
                }
                self.requests.push(Request::Open {
                    path,
                    place: Place::Focused,
                });
            }
            Ok(CommitMessage::NotRepo) => self.set_message("not a git repository"),
            Ok(CommitMessage::NothingStaged) => self.set_message("nothing staged"),
            Ok(CommitMessage::NoCommit) => self.set_message("no commit to amend"),
            Err(message) => self.set_message(format!("cannot start a commit: {message}")),
        }
        true
    }

    /// Whether `path` is the message document's file.
    pub(crate) fn is_commit_path(&self, path: &Path) -> bool {
        self.git_commit
            .message
            .as_ref()
            .is_some_and(|message| message.path == path)
    }

    /// Takes the document opened at `path` as the message document when
    /// it is its file.
    pub(crate) fn commit_message_opened(&mut self, id: DocumentId, path: &Path) {
        if let Some(message) = &mut self.git_commit.message
            && message.path == path
            && message
                .document
                .is_none_or(|open| !self.documents.contains_key(&open))
        {
            message.document = Some(id);
        }
    }

    /// Whether the document is the open commit message.
    #[must_use]
    pub fn is_commit_message(&self, document: DocumentId) -> bool {
        self.git_commit
            .message
            .as_ref()
            .is_some_and(|message| message.document == Some(document))
            && self.documents.contains_key(&document)
    }

    /// What an open message document is shown as: `commit`, `reword`.
    #[must_use]
    pub fn git_message_name(&self, document: DocumentId) -> Option<&'static str> {
        if self.is_commit_message(document) {
            Some("commit")
        } else if self.is_reword_message(document) {
            Some("reword")
        } else {
            None
        }
    }

    /// A save of `document` finished; the commit message commits, a
    /// reword's rewords.
    pub fn commit_saved(&mut self, document: DocumentId) {
        self.reword_saved(document);
        if !self.is_commit_message(document) {
            return;
        }
        let Some(message) = &self.git_commit.message else {
            return;
        };
        self.requests.push(Request::GitCommit {
            repo: message.repo.clone(),
            file: message.path.clone(),
            comment: message.comment.clone(),
            amend: message.amend,
        });
    }

    /// The outcome of `Request::GitCommit`: committed, the message
    /// document closes, unless edited since; otherwise it stays.
    pub fn git_committed(&mut self, outcome: CommitOutcome) {
        match outcome {
            CommitOutcome::Committed { hash, subject } => {
                let document = self
                    .git_commit
                    .message
                    .as_ref()
                    .and_then(|message| message.document)
                    .filter(|&id| self.documents.contains_key(&id));
                let closed = document.map_or(Ok(false), |id| self.close_buffer_of(id, false));
                if closed.is_ok() {
                    self.git_commit.message = None;
                }
                self.set_message(format!("committed {hash} {subject}"));
                if closed == Ok(true) {
                    self.dashboard_after_last_close();
                }
            }
            CommitOutcome::Empty => self.set_message("empty message, not committed"),
            CommitOutcome::Conflicted(path) => self.set_message(format!(
                "resolve conflicts first: {}",
                path.to_string_lossy()
            )),
            CommitOutcome::Failed(line) => self.set_message(format!("commit failed: {line}")),
        }
    }
}

#[allow(clippy::unnecessary_wraps)]
fn git_commit(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().git_commit(false);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_commit_amend(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().git_commit(true);
    Ok(())
}

use std::path::Path;
use std::time::Instant;

use glyph_core::Rope;
pub use glyph_git::{ObjectId, Repo};

use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::git_diff::{Changes, HeadSyntax, OldRows};
use crate::request::Request;

/// The experiment the git state belongs to.
pub const GIT_DIFF: &str = "git_diff";

/// One version of a file: its blob, and its text in work tree form
/// unless the blob is binary, not UTF-8, too large or a Git LFS pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub oid: ObjectId,
    pub text: Option<Rope>,
}

/// What a document is compared with: its file at `HEAD` and in the
/// index, each absent when the file is not there (a new file, no commit
/// yet, a conflict for the index).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Base {
    pub head: Option<Side>,
    pub index: Option<Side>,
}

impl Base {
    #[must_use]
    pub fn head_text(&self) -> Option<&Rope> {
        self.head.as_ref()?.text.as_ref()
    }

    /// The staged text and its blob, which tells whether the index moved
    /// since.
    #[must_use]
    pub fn index_text(&self) -> Option<(&Rope, &ObjectId)> {
        let side = self.index.as_ref()?;
        Some((side.text.as_ref()?, &side.oid))
    }
}

/// What staging or unstaging writes as a file's index entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexWrite {
    /// The file's bytes as on disk: byte order mark and line breaks as
    /// the document has them.
    Blob(Vec<u8>),
    /// No entry: a file not at `HEAD` with nothing staged.
    Remove,
}

/// A document's place in git.
#[derive(Debug, Clone, Default)]
pub(crate) struct GitState {
    asked: bool,
    repo: Option<Repo>,
    pub(crate) base: Option<Base>,
    /// The newest refresh applied.
    refresh: u64,
    /// Raised whenever `base` changes.
    pub(crate) generation: u64,
    pub(crate) changes: Option<Changes>,
    /// Raised whenever `changes` is replaced.
    pub(crate) changes_serial: u64,
    /// The document version and base generation the last diff was
    /// asked for at.
    pub(crate) diff_asked: Option<(u64, u64)>,
    /// When the diff of an edited version is asked for.
    pub(crate) diff_due: Option<(u64, Instant)>,
    /// For the inline changes, once a view showed them.
    pub(crate) head_syntax: Option<HeadSyntax>,
    /// Raised whenever `head_syntax` or its tree changes.
    pub(crate) head_serial: u64,
    pub(crate) old_rows: OldRows,
    pub(crate) head: Option<glyph_git::Head>,
    /// The newest refresh whose `head` was applied.
    pub(crate) head_refresh: u64,
    pub(crate) operation: Option<glyph_git::Operation>,
    /// The path git knows the file by, while git reports it unmerged.
    pub(crate) unmerged: Option<std::path::PathBuf>,
    /// The newest refresh whose `operation` and `unmerged` were applied.
    pub(crate) merge_refresh: u64,
    pub(crate) conflicts: Vec<crate::git_conflict::Conflict>,
    /// The document version `conflicts` were parsed at.
    pub(crate) conflicts_version: Option<u64>,
    /// Raised whenever `conflicts` changes.
    pub(crate) conflicts_serial: u64,
}

impl GitState {
    fn clear(&mut self) {
        self.repo = None;
        self.head = None;
        self.operation = None;
        self.unmerged = None;
        self.conflicts_version = None;
        if !self.conflicts.is_empty() {
            self.conflicts.clear();
            self.conflicts_serial += 1;
        }
        if self.base.take().is_some() {
            self.generation += 1;
        }
        self.set_changes(None);
        self.diff_due = None;
    }

    pub(crate) fn set_changes(&mut self, changes: Option<Changes>) {
        if self.changes.is_some() || changes.is_some() {
            self.changes = changes;
            self.changes_serial += 1;
        }
    }
}

impl Document {
    /// The repository holding the file, once found.
    #[must_use]
    pub const fn git_repo(&self) -> Option<&Repo> {
        self.git.repo.as_ref()
    }

    /// The texts the document is compared with; `None` outside a
    /// repository, before the first read and for an untracked file.
    #[must_use]
    pub const fn git_base(&self) -> Option<&Base> {
        self.git.base.as_ref()
    }

    /// Raised whenever `git_base` changes.
    #[must_use]
    pub const fn git_base_generation(&self) -> u64 {
        self.git.generation
    }
}

impl Editor {
    /// With `git_diff` or `git` on, asks for the repository of the
    /// document's path, forgetting what the old path had. Documents
    /// without a path or whole-file features have none.
    pub(crate) fn ask_git(&mut self, id: DocumentId) {
        if !self.experiment(GIT_DIFF) && !self.experiment(crate::git_status::GIT) {
            return;
        }
        let Some(doc) = self.documents.get_mut(&id) else {
            return;
        };
        doc.git.clear();
        let path = doc.path.clone().filter(|_| doc.whole_file_features());
        let asked = std::mem::replace(&mut doc.git.asked, path.is_some());
        match path {
            Some(path) => self.requests.push(Request::GitRepo { document: id, path }),
            None if asked => self.requests.push(Request::GitForget { document: id }),
            None => {}
        }
    }

    /// Tells the git side a document is going.
    pub(crate) fn forget_git(&mut self, id: DocumentId) {
        if self.documents.get(&id).is_some_and(|doc| doc.git.asked) {
            self.requests.push(Request::GitForget { document: id });
        }
    }

    /// The repository found for `path`; false and nothing changes when
    /// the document closed or has another path now. A different
    /// repository drops the base.
    pub fn set_git_repo(&mut self, document: DocumentId, path: &Path, repo: Option<Repo>) -> bool {
        let Some(doc) = self.documents.get_mut(&document) else {
            return false;
        };
        if !doc.git.asked || doc.path() != Some(path) {
            return false;
        }
        if doc.git.repo != repo {
            doc.git.clear();
            doc.git.repo = repo;
        }
        true
    }

    /// The base read by refresh number `refresh`; false and nothing
    /// changes when the document closed, has no repository, or a newer
    /// refresh was applied.
    pub fn set_git_base(&mut self, document: DocumentId, refresh: u64, base: Option<Base>) -> bool {
        let Some(doc) = self.documents.get_mut(&document) else {
            return false;
        };
        if doc.git.repo.is_none() || refresh <= doc.git.refresh {
            return false;
        }
        doc.git.refresh = refresh;
        if doc.git.base != base {
            if base.is_none() {
                doc.git.set_changes(None);
            }
            doc.git.base = base;
            doc.git.generation += 1;
            doc.git.diff_due = None;
        }
        true
    }
}

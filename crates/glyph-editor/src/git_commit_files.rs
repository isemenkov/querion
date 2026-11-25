//! The files a commit changed, from the git log: a picker of them, each
//! opened in a read-only document as it was in the commit, its changes
//! marked against the commit's first parent.

use std::path::{Path, PathBuf};

use glyph_core::Rope;
use glyph_git::{ChangedFile, FileChange, ObjectId};

use crate::command::{Command, Context, Scope};
use crate::document::{DocumentId, ReadOnly};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::git::Base;
use crate::git_log::NOT_IN_LOG;
use crate::picker::{Cell, CellStyle, Item, Items, PickerKind, Preview, Target};
use crate::request::Request;
use crate::window::WindowId;

const HASH_CHARS: usize = 7;

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "git_log_files",
    doc: "Pick a file the commit under the cursor in the git log changed and open it as it was in that commit.",
    run: git_log_files,
    scope: Scope::Global,
}];

/// A file a commit of the repository at `root` changed against its
/// first parent, `None` for a root commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommitFile {
    pub root: PathBuf,
    pub id: ObjectId,
    pub parent: Option<ObjectId>,
    pub file: ChangedFile,
}

impl CommitFile {
    fn deleted(&self) -> bool {
        self.file.change == FileChange::Deleted
    }

    /// The commit whose version opens: the parent's for a deleted file.
    #[must_use]
    pub fn shown_at(&self) -> Option<&ObjectId> {
        if self.deleted() {
            self.parent.as_ref()
        } else {
            Some(&self.id)
        }
    }

    /// The path of the version that opens, relative to the root.
    #[must_use]
    pub fn shown_path(&self) -> &Path {
        if self.deleted() {
            self.file.before_path()
        } else {
            &self.file.path
        }
    }

    /// The blob of the version that opens; `None` for a submodule.
    #[must_use]
    pub fn shown_blob(&self) -> Option<&ObjectId> {
        let side = if self.deleted() {
            self.file.before.as_ref()
        } else {
            self.file.new.as_ref()
        };
        side?.blob.as_ref()
    }

    fn key(&self) -> Option<CommitAt> {
        Some(CommitAt {
            root: self.root.clone(),
            at: self.shown_at()?.clone(),
            path: self.shown_path().to_path_buf(),
        })
    }
}

/// What opening a commit file read: the text of the version shown,
/// `None` when it is not text, and what its changes are marked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitText {
    pub text: Option<Rope>,
    /// The parent's version as the `HEAD` side, none for an added file;
    /// `None` for a deleted file, which shows the parent's version.
    pub base: Option<Base>,
}

/// The file a commit file document shows: `path`, relative to `root`, as
/// it is in commit `at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommitAt {
    pub(crate) root: PathBuf,
    pub(crate) at: ObjectId,
    pub(crate) path: PathBuf,
}

/// The reads asked for; only the newest answer of each is taken.
#[derive(Debug, Clone, Default)]
pub(crate) struct CommitFilesState {
    seq: u64,
    /// The file list asked for: its number, window, picker and parent.
    listing: Option<(u64, WindowId, PickerKind, Option<ObjectId>)>,
    /// The file asked to open: its number and window.
    opening: Option<(u64, WindowId)>,
}

impl CommitFilesState {
    /// Emptied for another project; the sequence goes on, so a late
    /// answer matches nothing.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            seq: self.seq,
            ..Self::default()
        };
    }

    const fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
}

fn short(id: &ObjectId) -> &str {
    &id.as_str()[..HASH_CHARS]
}

/// The picker's title: the short hash and the subject.
fn title(id: &ObjectId, subject: &str) -> String {
    let subject: String = subject
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!("{} {subject}", short(id))
}

fn count(n: Option<u64>) -> String {
    n.map_or_else(|| "-".to_owned(), |n| n.to_string())
}

/// A row per file in `diff-tree` order: its letter in the status
/// picker's colors, `+a −d`, and its path, `old -> new` for a rename.
pub(crate) fn commit_file_items(
    root: &Path,
    id: &ObjectId,
    parent: Option<&ObjectId>,
    files: Vec<ChangedFile>,
) -> Items {
    files
        .into_iter()
        .map(|file| {
            let style = match file.change {
                FileChange::Added => CellStyle::Added,
                FileChange::Deleted => CellStyle::Deleted,
                FileChange::Modified
                | FileChange::Renamed
                | FileChange::Copied
                | FileChange::TypeChanged => CellStyle::Changed,
            };
            let path = match &file.old {
                Some(old) => format!("{} -> {}", old.display(), file.path.display()),
                None => file.path.display().to_string(),
            };
            let counts = format!("+{} −{}", count(file.added), count(file.deleted));
            Item::new(
                [
                    Cell::styled(file.change.letter().to_string(), style),
                    Cell::styled(counts, CellStyle::Dim),
                    Cell::matched(path),
                ],
                Target::CommitFile(Box::new(CommitFile {
                    root: root.to_path_buf(),
                    id: id.clone(),
                    parent: parent.cloned(),
                    file,
                })),
            )
        })
        .collect()
}

/// The preview of a row: the version that opens, read on a worker.
pub(crate) fn commit_preview(file: &CommitFile) -> Option<Preview> {
    Some(Preview::Commit {
        root: file.root.clone(),
        path: file.root.join(file.shown_path()),
        at: file.shown_at()?.clone(),
        blob: file.shown_blob().cloned(),
    })
}

impl Editor {
    /// `git_log_files`: asks for the files the commit under the primary
    /// cursor of the focused log view changed.
    fn list_commit_files(&mut self) {
        let Some((repo, commit)) = self.focused_log_commit() else {
            self.set_message(NOT_IN_LOG);
            return;
        };
        let root = repo.root.clone();
        let id = commit.id.clone();
        let parent = commit.parents.first().cloned();
        let kind = PickerKind::CommitFiles {
            root: root.clone(),
            id: id.clone(),
            title: title(&id, &commit.subject),
        };
        let seq = self.commit_files.next();
        self.commit_files.listing = Some((seq, self.window.id, kind, parent.clone()));
        self.requests.push(Request::GitCommitFiles {
            seq,
            root,
            id,
            parent,
        });
    }

    /// The answer to `Request::GitCommitFiles` `seq`: the picker opens
    /// over the files, in the window that asked. True when taken.
    pub fn git_commit_files(&mut self, seq: u64, result: Result<Vec<ChangedFile>, String>) -> bool {
        let Some((_, window, kind, parent)) = self
            .commit_files
            .listing
            .take_if(|(asked, ..)| *asked == seq)
        else {
            return false;
        };
        self.in_window(window, |editor| {
            editor.commit_files_here(kind, parent.as_ref(), result);
        })
        .is_some()
    }

    fn commit_files_here(
        &mut self,
        kind: PickerKind,
        parent: Option<&ObjectId>,
        result: Result<Vec<ChangedFile>, String>,
    ) {
        let files = match result {
            Ok(files) if files.is_empty() => {
                self.set_message("no changed files");
                return;
            }
            Ok(files) => files,
            Err(message) => {
                self.set_message(message);
                return;
            }
        };
        let PickerKind::CommitFiles { root, id, .. } = &kind else {
            return;
        };
        let items = commit_file_items(root, id, parent, files);
        self.open_picker(kind, items, false);
    }

    /// The document showing `at`, if one is open.
    fn commit_document(&self, at: &CommitAt) -> Option<DocumentId> {
        self.documents
            .iter()
            .find(|(_, doc)| doc.commit_file.as_ref() == Some(at))
            .map(|(&id, _)| id)
    }

    /// A row chosen: shows its document if open, else asks for its text.
    pub(crate) fn open_commit_file(&mut self, file: CommitFile) {
        let Some(at) = file.key() else {
            return;
        };
        if let Some(document) = self.commit_document(&at) {
            self.show_document(document).ok();
            return;
        }
        let seq = self.commit_files.next();
        self.commit_files.opening = Some((seq, self.window.id));
        self.requests.push(Request::GitCommitFile {
            seq,
            file: Box::new(file),
        });
    }

    /// The answer to `Request::GitCommitFile` `seq`: the document opens
    /// in the focused view of the window that asked. True when taken.
    pub fn git_commit_file(
        &mut self,
        seq: u64,
        file: &CommitFile,
        result: Result<CommitText, String>,
    ) -> bool {
        let Some((_, window)) = self
            .commit_files
            .opening
            .take_if(|(asked, _)| *asked == seq)
        else {
            return false;
        };
        self.in_window(window, |editor| editor.commit_file_here(file, result))
            .is_some()
    }

    fn commit_file_here(&mut self, file: &CommitFile, result: Result<CommitText, String>) {
        let (Some(at), Some(shown)) = (file.key(), file.shown_at()) else {
            return;
        };
        let read = match result {
            Ok(read) => read,
            Err(message) => {
                self.set_message(message);
                return;
            }
        };
        let path = file.shown_path();
        let Some(text) = read.text else {
            self.set_message(format!(
                "{} is not text at {}",
                path.display(),
                short(shown)
            ));
            return;
        };
        if let Some(document) = self.commit_document(&at) {
            self.show_document(document).ok();
            return;
        }
        let name = format!("{} @ {}", path.display(), short(shown));
        let document = self.open_document(text, None);
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.read_only = Some(ReadOnly::Generated);
            doc.generated = Some(name);
            doc.commit_file = Some(at);
            if let Some(base) = read.base {
                doc.git.base = Some(base);
                doc.git.generation += 1;
            }
        }
        self.pick_language(document);
        self.show_document(document).ok();
    }
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_files(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().list_commit_files();
    Ok(())
}

#[cfg(test)]
mod tests {
    use glyph_git::FileSide;

    use super::*;

    const A: &str = "5abd101ad1b642c3e35bd7cb9c93649d01c4b65d";
    const B: &str = "f795d0424397ee90d281d1b83d0cf18828665e49";

    fn id(hex: &str) -> ObjectId {
        ObjectId::parse(hex).unwrap_or_else(|| panic!("{hex}"))
    }

    fn changed(change: FileChange, path: &str, old: Option<&str>) -> ChangedFile {
        let side = Some(FileSide { blob: Some(id(B)) });
        ChangedFile {
            change,
            path: PathBuf::from(path),
            old: old.map(PathBuf::from),
            new: (change != FileChange::Deleted)
                .then(|| side.clone())
                .flatten(),
            before: (change != FileChange::Added).then_some(side).flatten(),
            added: Some(3),
            deleted: Some(u64::from(change != FileChange::Added)),
        }
    }

    #[test]
    fn a_deleted_file_shows_the_parents_version() {
        let file = CommitFile {
            root: PathBuf::from("/r"),
            id: id(A),
            parent: Some(id(B)),
            file: changed(FileChange::Deleted, "gone.rs", None),
        };
        assert_eq!(file.shown_at(), Some(&id(B)));
        assert_eq!(file.shown_path(), Path::new("gone.rs"));
        let renamed = CommitFile {
            file: changed(FileChange::Renamed, "new.rs", Some("old.rs")),
            ..file.clone()
        };
        assert_eq!(renamed.shown_at(), Some(&id(A)));
        assert_eq!(renamed.shown_path(), Path::new("new.rs"));
        let root = CommitFile {
            parent: None,
            ..file
        };
        assert_eq!(root.shown_at(), None);
    }

    #[test]
    fn rows_show_the_letter_counts_and_path() {
        let files = vec![
            changed(FileChange::Added, "a.rs", None),
            changed(FileChange::Renamed, "d/new.rs", Some("old.rs")),
            ChangedFile {
                added: None,
                deleted: None,
                ..changed(FileChange::Deleted, "img.png", None)
            },
        ];
        let items = commit_file_items(Path::new("/r"), &id(A), Some(&id(B)), files);
        let cells: Vec<Vec<(String, CellStyle)>> = items
            .iter()
            .map(|item| {
                item.cells
                    .iter()
                    .map(|cell| (cell.text.to_string(), cell.style))
                    .collect()
            })
            .collect();
        assert_eq!(
            cells,
            [
                vec![
                    ("A".to_owned(), CellStyle::Added),
                    ("+3 −0".to_owned(), CellStyle::Dim),
                    ("a.rs".to_owned(), CellStyle::Normal),
                ],
                vec![
                    ("R".to_owned(), CellStyle::Changed),
                    ("+3 −1".to_owned(), CellStyle::Dim),
                    ("old.rs -> d/new.rs".to_owned(), CellStyle::Normal),
                ],
                vec![
                    ("D".to_owned(), CellStyle::Deleted),
                    ("+- −-".to_owned(), CellStyle::Dim),
                    ("img.png".to_owned(), CellStyle::Normal),
                ],
            ]
        );
        assert!(items.iter().all(|item| item.cells[2].matched));
    }

    #[test]
    fn the_title_is_the_short_hash_and_subject() {
        assert_eq!(title(&id(A), "Fix\tit"), "5abd101 Fix it");
    }
}

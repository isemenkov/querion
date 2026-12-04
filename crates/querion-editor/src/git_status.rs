//! The git status picker: the repository's changed files as a tree per
//! group, opened, staged and unstaged from it, and the `:` commands that
//! stage or unstage the changed files a glob matches.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use querion_git::{EntryKind, Status, StatusEntry};

use crate::command::{Command, Context, Scope};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::git::Repo;
use crate::git_diff::{ChangesBase, file_bytes};
use crate::git_tree::{ChangeFile, ChangeGroup, ChangeTree, FoldKeys, change_files};
use crate::picker::{Picker, PickerId, PickerKind, Preview, Target};
use crate::request::{Place, Request};
use crate::typed::Line;

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "git_status",
    doc: "List the repository's changed files to open, stage and unstage them.",
    run: git_status,
    scope: Scope::Global,
}];

/// Where to read `git status`: the repository holding `path`, else the
/// one holding `dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusAt {
    pub path: Option<PathBuf>,
    pub dir: PathBuf,
}

/// One file to stage or unstage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageFile {
    /// Relative to the repository root.
    pub path: PathBuf,
    /// The path before a rename, unstaged with it.
    pub old: Option<PathBuf>,
    /// The open document's text as the file would hold it, staged in
    /// place of the file.
    pub text: Option<Vec<u8>>,
}

/// How a stage or unstage went.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StageOutcome {
    pub done: usize,
    /// The files that failed, relative to the root, with the first line
    /// git wrote.
    pub failed: Vec<(PathBuf, String)>,
}

/// What a status read is for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StatusFor {
    /// Open the picker over the rows.
    Open,
    /// Give the open picker `picker` its rows again.
    Picker(PickerId),
    /// Stage or unstage the files matching `glob`.
    Glob { glob: String, unstage: bool },
}

/// The rows the status picker shows, by absolute path.
#[derive(Debug, Clone)]
struct Rows {
    repo: Repo,
    head: bool,
    entries: BTreeMap<PathBuf, StatusEntry>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct StatusState {
    seq: u64,
    /// The newest read asked for and what it is for.
    asked: Option<(u64, StatusFor)>,
    rows: Option<Rows>,
    /// Files opened from the picker whose view shows their changes once
    /// they arrive, and what against.
    show_changes: BTreeMap<PathBuf, ChangesBase>,
    /// The picker's folds of each repository root, while Querion runs.
    folds: BTreeMap<PathBuf, FoldKeys>,
    /// Where the picker of each repository root was closed, while Querion
    /// runs.
    positions: BTreeMap<PathBuf, Position>,
}

/// The selected row of a closed status picker and how many rows below
/// the top of the list it was.
#[derive(Debug, Clone)]
struct Position {
    target: Target,
    offset: usize,
}

impl StatusState {
    /// Emptied for another project but the folds and positions; the
    /// sequence goes on, so a late answer for this one matches nothing.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            seq: self.seq,
            folds: std::mem::take(&mut self.folds),
            positions: std::mem::take(&mut self.positions),
            ..Self::default()
        };
    }
}

/// Whether the work tree has no file at the entry's path.
fn deleted(entry: &StatusEntry) -> bool {
    entry.worktree == Some('D') || (entry.index == Some('D') && entry.worktree.is_none())
}

/// Whether the entry has changes in the index to unstage.
fn staged(entry: &StatusEntry) -> bool {
    entry.kind != EntryKind::Untracked && entry.index.is_some()
}

/// The entries of `status` by absolute path; a file both deleted in the
/// index and untracked, as `git rm --cached` leaves it, is one row.
fn by_path(root: &Path, status: Status) -> BTreeMap<PathBuf, StatusEntry> {
    let mut entries: BTreeMap<PathBuf, StatusEntry> = BTreeMap::new();
    for entry in status.entries {
        let path = root.join(&entry.path);
        match entries.get_mut(&path) {
            Some(kept) if entry.kind == EntryKind::Untracked => kept.worktree = Some('?'),
            Some(kept) if kept.kind == EntryKind::Untracked => {
                let mut entry = entry;
                entry.worktree = Some('?');
                *kept = entry;
            }
            _ => {
                entries.insert(path, entry);
            }
        }
    }
    entries
}

impl Editor {
    fn ask_status(&mut self, at: StatusAt, glob: Option<String>, purpose: StatusFor) {
        self.git_status.seq += 1;
        let seq = self.git_status.seq;
        self.git_status.asked = Some((seq, purpose));
        self.requests.push(Request::GitStatus { seq, at, glob });
    }

    /// The repository of the focused document, else of the working
    /// directory.
    pub(crate) fn status_at(&self) -> StatusAt {
        StatusAt {
            path: self.focused_document().path().map(Path::to_path_buf),
            dir: self.working_dir.clone(),
        }
    }

    /// `git_status`: opens the picker once the status is read.
    pub(crate) fn git_status_picker(&mut self) {
        let at = self.status_at();
        self.ask_status(at, None, StatusFor::Open);
    }

    /// Reads the status again for the open picker `picker` of `root`.
    pub(crate) fn refresh_git_status(&mut self, picker: PickerId, root: &Path) {
        let at = StatusAt {
            path: None,
            dir: root.to_path_buf(),
        };
        self.ask_status(at, None, StatusFor::Picker(picker));
    }

    /// Opens the status picker again with the rows read last for `root`
    /// until the status is read anew.
    pub(crate) fn resume_git_status(&mut self, root: &Path) -> Option<PickerId> {
        let id = self.open_status_picker(root)?;
        let kept = self
            .git_status
            .rows
            .as_ref()
            .filter(|rows| rows.repo.root == root)
            .map(|rows| change_files(rows.entries.values()));
        if let (Some(files), Some(picker)) = (kept, &mut self.window.picker) {
            picker.change_changes(|changes| {
                changes.set_files(&files);
                None
            });
        }
        self.refresh_git_status(id, root);
        Some(id)
    }

    /// Opens an empty status picker of `root` with its folds.
    fn open_status_picker(&mut self, root: &Path) -> Option<PickerId> {
        let folds = self.git_status.folds.get(root).cloned().unwrap_or_default();
        let changes = ChangeTree::new(root.to_path_buf(), folds);
        let kind = PickerKind::GitStatus {
            root: root.to_path_buf(),
        };
        self.open_picker_with(|id| Picker::with_changes(id, kind, changes))
    }

    /// What closing a picker does for the status picker: its folds and
    /// its selected row with its place in the list are kept for its root.
    pub(crate) fn close_status(&mut self, picker: &Picker) {
        let (PickerKind::GitStatus { .. }, Some(changes)) = (picker.kind(), picker.changes())
        else {
            return;
        };
        let root = changes.root().to_path_buf();
        self.git_status
            .folds
            .insert(root.clone(), changes.folds().clone());
        match (picker.selected(), picker.target()) {
            (Some(selected), Some(target)) => {
                let position = Position {
                    target: target.clone(),
                    offset: selected.saturating_sub(picker.scroll()),
                };
                self.git_status.positions.insert(root, position);
            }
            _ => {
                self.git_status.positions.remove(&root);
            }
        }
    }

    /// The answer to `Request::GitStatus` `seq`: the repository and its
    /// status, `None` outside one. Dropped unless it is the newest read.
    /// True when taken.
    pub fn git_status_result(
        &mut self,
        seq: u64,
        result: Result<Option<(Repo, Status)>, String>,
    ) -> bool {
        let purpose = match &self.git_status.asked {
            Some((asked, purpose)) if *asked == seq => purpose.clone(),
            _ => return false,
        };
        self.git_status.asked = None;
        let open = match purpose {
            StatusFor::Picker(id) => self
                .window
                .picker
                .as_ref()
                .is_some_and(|picker| picker.id() == id),
            StatusFor::Open | StatusFor::Glob { .. } => true,
        };
        if !open {
            return false;
        }
        let (repo, status) = match result {
            Ok(Some(found)) => found,
            Ok(None) => {
                self.stop_status_picker();
                self.set_message("not a git repository");
                return true;
            }
            Err(message) => {
                self.stop_status_picker();
                self.set_message(format!("cannot read the git status: {message}"));
                return true;
            }
        };
        match purpose {
            StatusFor::Glob { glob, unstage } => self.stage_glob(&repo, status, &glob, unstage),
            StatusFor::Open => {
                if status.entries.is_empty() {
                    self.set_message("no changes");
                    return true;
                }
                let root = repo.root.clone();
                self.set_status_rows(repo, status);
                let files = self.status_files();
                if self.open_status_picker(&root).is_some() {
                    let kept = self.git_status.positions.get(&root).cloned();
                    if let Some(picker) = &mut self.window.picker {
                        picker.change_changes(|changes| {
                            changes.set_files(&files);
                            kept.as_ref()
                                .and_then(|kept| changes.node_near(&kept.target))
                                .or_else(|| changes.first_file())
                        });
                        if let (Some(kept), Some(selected)) = (kept, picker.selected()) {
                            picker.set_scroll(selected.saturating_sub(kept.offset));
                        }
                        picker.stop_walking();
                    }
                }
            }
            StatusFor::Picker(_) => {
                self.set_status_rows(repo, status);
                let files = self.status_files();
                self.forget_previews();
                if let Some(picker) = &mut self.window.picker {
                    let selected = picker.target().cloned();
                    picker.change_changes(|changes| {
                        changes.set_files(&files);
                        selected.and_then(|target| changes.node_near(&target))
                    });
                    picker.stop_walking();
                }
            }
        }
        true
    }

    /// A resumed status picker whose read failed shows what it had.
    fn stop_status_picker(&mut self) {
        if let Some(picker) = &mut self.window.picker
            && matches!(picker.kind(), PickerKind::GitStatus { .. })
        {
            picker.stop_walking();
        }
    }

    fn set_status_rows(&mut self, repo: Repo, status: Status) {
        let head = status.head;
        let entries = by_path(&repo.root, status);
        self.git_status.rows = Some(Rows {
            repo,
            head,
            entries,
        });
    }

    fn status_files(&self) -> Vec<ChangeFile> {
        self.git_status
            .rows
            .as_ref()
            .map_or_default(|rows| change_files(rows.entries.values()))
    }

    /// The absolute paths of the files the status rows `targets` stand
    /// for, each once, in order: a folder or header row stands for every
    /// file under it in its group.
    fn status_paths(&self, targets: &[Target]) -> Vec<PathBuf> {
        self.status_bases(targets)
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    /// As `status_paths`, each with what its view shows its changes
    /// against: the index from a `Changes` row, as its preview, else
    /// `HEAD`; a file in two of `targets` takes the first one's.
    fn status_bases(&self, targets: &[Target]) -> Vec<(PathBuf, ChangesBase)> {
        let Some(changes) = self.window.picker.as_ref().and_then(Picker::changes) else {
            return Vec::new();
        };
        let mut seen = BTreeSet::new();
        targets
            .iter()
            .flat_map(|target| {
                let base = match target {
                    Target::Change {
                        group: ChangeGroup::Changes,
                        ..
                    } => ChangesBase::Index,
                    _ => ChangesBase::Head,
                };
                changes
                    .files_of(target)
                    .into_iter()
                    .map(move |path| (path, base))
            })
            .filter(|(path, _)| seen.insert(path.clone()))
            .collect()
    }

    fn status_entry(&self, path: &Path) -> Option<&StatusEntry> {
        self.git_status.rows.as_ref()?.entries.get(path)
    }

    /// The preview of a status file row: its staged diff in `Staged`, its
    /// work tree diff in `Conflicts` and `Changes`, the file in
    /// `Untracked`. None for a folder or header.
    pub(crate) fn status_preview(&self, root: &Path, target: &Target) -> Option<Preview> {
        let Target::Change {
            group,
            path,
            dir: false,
        } = target
        else {
            return None;
        };
        let entry = self.status_entry(path)?;
        let staged = *group == ChangeGroup::Staged;
        if *group == ChangeGroup::Untracked {
            return self.preview_of(&Target::Path(path.clone()));
        }
        Some(Preview::Diff {
            root: root.to_path_buf(),
            path: path.clone(),
            old: entry
                .old
                .as_ref()
                .filter(|_| staged)
                .map(|old| root.join(old)),
            staged,
        })
    }

    /// Opens the files of the status rows `targets` at `place`, the
    /// selected row's first, others as tabs; a file deleted in the work
    /// tree is not opened. The views show the files' changes.
    ///
    /// # Errors
    ///
    /// `NoRoom` for a split.
    pub(crate) fn open_status_rows(
        &mut self,
        targets: &[Target],
        selected: Option<Target>,
        place: Place,
    ) -> Result<(), EditorError> {
        let first = selected.map_or_default(|target| self.status_paths(&[target]));
        let (gone, files): (Vec<_>, Vec<_>) = self
            .status_bases(targets)
            .into_iter()
            .partition(|(path, _)| self.status_entry(path).is_some_and(deleted));
        let bases: BTreeMap<PathBuf, ChangesBase> = files.iter().cloned().collect();
        let targets: Vec<Target> = files
            .into_iter()
            .map(|(path, _)| Target::Path(path))
            .collect();
        if targets.is_empty() {
            if !gone.is_empty() {
                self.set_message("deleted in the work tree");
            }
            return Ok(());
        }
        let first = first
            .into_iter()
            .map(Target::Path)
            .find(|target| targets.contains(target))
            .unwrap_or_else(|| targets[0].clone());
        self.close_picker();
        if let Place::Split { axis, .. } = place {
            for target in &targets {
                self.show_changes_on_open(target, &bases);
            }
            self.open_in_splits(targets, axis);
        } else {
            self.show_changes_on_open(&first, &bases);
            let rest: Vec<Target> = targets.into_iter().filter(|t| *t != first).collect();
            self.open_target(first, place)?;
            for target in rest {
                self.open_target(target, Place::Tab)?;
            }
        }
        if !gone.is_empty() {
            self.set_message("deleted in the work tree");
        }
        self.scroll_to_cursor(self.window.focused);
        Ok(())
    }

    fn show_changes_on_open(&mut self, target: &Target, bases: &BTreeMap<PathBuf, ChangesBase>) {
        if let Target::Path(path) = target
            && let Some(&base) = bases.get(path)
        {
            self.git_status.show_changes.insert(path.clone(), base);
        }
    }

    /// After document `id` at `path` was shown at `place`: its view shows
    /// the changes, against the base of the row it was opened from, when
    /// it was opened from the status picker. True when it does.
    pub(crate) fn show_status_changes(&mut self, path: &Path, place: Place) -> bool {
        let Some(base) = self.git_status.show_changes.remove(path) else {
            return false;
        };
        if !matches!(place, Place::Focused | Place::Split { .. }) {
            return false;
        }
        let focused = self.window.focused;
        let shows = self
            .views
            .get(&focused)
            .is_some_and(|view| self.document_at(path) == Some(view.document));
        if !shows {
            return false;
        }
        if let Some(view) = self.views.get_mut(&focused) {
            view.changes_shown.insert(view.document, base);
        }
        self.sync_change_blocks();
        true
    }

    /// Stages, or unstages, the files of the status rows `targets`.
    pub(crate) fn stage_rows(&mut self, targets: &[Target], unstage: bool) {
        let paths = self.status_paths(targets);
        let Some(rows) = &self.git_status.rows else {
            return;
        };
        let entries: Vec<StatusEntry> = paths
            .iter()
            .filter_map(|path| rows.entries.get(path).cloned())
            .collect();
        let (repo, head) = (rows.repo.clone(), rows.head);
        self.write_stage(&repo, head, &entries, unstage, None);
    }

    /// The status of the files `glob` matches, read for
    /// `:git-add` and `:git-unstage`.
    pub(crate) fn stage_by_glob(&mut self, glob: &str, unstage: bool) {
        let at = self.status_at();
        let purpose = StatusFor::Glob {
            glob: glob.to_owned(),
            unstage,
        };
        self.ask_status(at, Some(glob.to_owned()), purpose);
    }

    fn stage_glob(&mut self, repo: &Repo, status: Status, glob: &str, unstage: bool) {
        let head = status.head;
        let entries: Vec<StatusEntry> = by_path(&repo.root, status).into_values().collect();
        self.write_stage(repo, head, &entries, unstage, Some(glob));
    }

    /// Asks to stage, or unstage, `entries`: an open document with
    /// unsaved edits stages its text; only staged files unstage, and a
    /// conflicted one does not.
    fn write_stage(
        &mut self,
        repo: &Repo,
        head: bool,
        entries: &[StatusEntry],
        unstage: bool,
        glob: Option<&str>,
    ) {
        let mut conflicted = 0;
        let mut files = Vec::new();
        for entry in entries {
            if unstage && entry.kind == EntryKind::Conflicted {
                conflicted += 1;
                continue;
            }
            if unstage && !staged(entry) {
                continue;
            }
            let text = (!unstage)
                .then(|| self.document_at(&repo.root.join(&entry.path)))
                .flatten()
                .and_then(|id| self.documents.get(&id))
                .filter(|doc| doc.is_modified())
                .map(|doc| file_bytes(doc.text(), doc.encoding()));
            files.push(StageFile {
                path: entry.path.clone(),
                old: entry.old.clone().filter(|_| unstage),
                text,
            });
        }
        if files.is_empty() {
            let message = match glob {
                Some(glob) if entries.is_empty() => format!("no changed file matches {glob}"),
                Some(glob) if unstage && conflicted == 0 => {
                    format!("no staged file matches {glob}")
                }
                _ if conflicted > 0 => "cannot unstage a conflicted file".to_owned(),
                _ if unstage => "nothing to unstage".to_owned(),
                _ => "nothing to stage".to_owned(),
            };
            self.set_message(message);
            return;
        }
        self.requests.push(Request::GitStageFiles {
            repo: repo.clone(),
            head,
            unstage,
            files,
            resolve: None,
        });
    }

    /// The answer to `Request::GitStageFiles`: says how it went and reads
    /// the status again for an open status picker. A file staged as the
    /// resolution of its conflicts is told resolved by `resolved`, its
    /// name.
    pub fn git_files_staged(
        &mut self,
        unstage: bool,
        resolved: Option<&str>,
        outcome: &StageOutcome,
    ) {
        let verb = if unstage { "unstage" } else { "stage" };
        let message = if let Some(name) = resolved {
            match outcome.failed.first() {
                Some((_, why)) => format!("cannot mark {name} resolved: {why}"),
                None => format!("{name} resolved"),
            }
        } else if let Some((path, why)) = outcome.failed.first() {
            let more = match outcome.failed.len() {
                1 => String::new(),
                n => format!(" ({} more failed)", n - 1),
            };
            format!("cannot {verb} {}: {why}{more}", path.display())
        } else {
            let noun = if outcome.done == 1 { "file" } else { "files" };
            format!("{verb}d {} {noun}", outcome.done)
        };
        self.set_message(message);
        if let Some(picker) = &self.window.picker
            && let PickerKind::GitStatus { root } = picker.kind()
        {
            let (id, root) = (picker.id(), root.clone());
            self.refresh_git_status(id, &root);
        }
    }
}

#[allow(clippy::unnecessary_wraps)]
fn git_status(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().git_status_picker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
pub(crate) fn git_add(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let glob = line.argument.unwrap_or_default();
    ctx.editor_mut().stage_by_glob(glob, false);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
pub(crate) fn git_unstage(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let glob = line.argument.unwrap_or_default();
    ctx.editor_mut().stage_by_glob(glob, true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        kind: EntryKind,
        index: Option<char>,
        worktree: Option<char>,
        path: &str,
    ) -> StatusEntry {
        StatusEntry {
            kind,
            index,
            worktree,
            path: PathBuf::from(path),
            old: None,
        }
    }

    #[test]
    fn an_index_removal_joins_its_untracked_file() {
        let status = Status {
            head: true,
            entries: vec![
                entry(EntryKind::Changed, Some('D'), None, "kept"),
                entry(EntryKind::Untracked, Some('?'), Some('?'), "kept"),
            ],
        };
        let rows = by_path(Path::new("/r"), status);
        let kept = rows.get(Path::new("/r/kept"));
        assert_eq!(
            kept.map(|e| (e.index, e.worktree)),
            Some((Some('D'), Some('?')))
        );
        assert!(kept.is_some_and(|e| !deleted(e) && staged(e)));
    }

    #[test]
    fn deleted_and_staged_follow_the_letters() {
        assert!(deleted(&entry(EntryKind::Changed, None, Some('D'), "a")));
        assert!(deleted(&entry(EntryKind::Changed, Some('D'), None, "a")));
        assert!(!deleted(&entry(
            EntryKind::Changed,
            Some('M'),
            Some('M'),
            "a"
        )));
        assert!(!staged(&entry(
            EntryKind::Untracked,
            Some('?'),
            Some('?'),
            "a"
        )));
        assert!(!staged(&entry(EntryKind::Changed, None, Some('M'), "a")));
        assert!(staged(&entry(
            EntryKind::Changed,
            Some('A'),
            Some('M'),
            "a"
        )));
    }
}

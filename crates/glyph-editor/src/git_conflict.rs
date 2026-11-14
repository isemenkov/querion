//! Merge conflicts: the regions git's markers bound in a file git
//! reports unmerged, the commands that take a side of them, staging on
//! a save without markers, and continuing or aborting the merge,
//! rebase, cherry-pick or revert that stopped.

use std::ops::Range;
use std::path::{Path, PathBuf};

use glyph_core::{ChangeSet, Edit, Range as TextRange, RopeSlice, Selection, Transaction};
use glyph_git::{Operation, SyncCommand};

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::git_status::{GIT, StageFile, StatusAt};
use crate::jump::jumping;
use crate::mode::Mode;
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;

pub(crate) const BUILTIN: [Command; 9] = [
    Command {
        name: "exp_git_conflict_next",
        doc: "Move each cursor to the start of the next merge conflict, or count conflicts on.",
        run: exp_git_conflict_next,
        scope: Scope::Text,
    },
    Command {
        name: "exp_git_conflict_prev",
        doc: "Move each cursor to the start of the previous merge conflict, or count conflicts back.",
        run: exp_git_conflict_prev,
        scope: Scope::Text,
    },
    Command {
        name: "exp_git_conflict_ours",
        doc: "Resolve the conflicts the selections touch with our side.",
        run: exp_git_conflict_ours,
        scope: Scope::Text,
    },
    Command {
        name: "exp_git_conflict_theirs",
        doc: "Resolve the conflicts the selections touch with their side.",
        run: exp_git_conflict_theirs,
        scope: Scope::Text,
    },
    Command {
        name: "exp_git_conflict_base",
        doc: "Resolve the conflicts the selections touch with the common base.",
        run: exp_git_conflict_base,
        scope: Scope::Text,
    },
    Command {
        name: "exp_git_conflict_both",
        doc: "Resolve the conflicts the selections touch with our side, then theirs.",
        run: exp_git_conflict_both,
        scope: Scope::Text,
    },
    Command {
        name: "exp_git_conflict_both_reverse",
        doc: "Resolve the conflicts the selections touch with their side, then ours.",
        run: exp_git_conflict_both_reverse,
        scope: Scope::Text,
    },
    Command {
        name: "exp_git_continue",
        doc: "Continue the merge, rebase, cherry-pick or revert once its conflicts are resolved.",
        run: exp_git_continue,
        scope: Scope::Global,
    },
    Command {
        name: "exp_git_abort",
        doc: "Abort the merge, rebase, cherry-pick or revert, after asking.",
        run: exp_git_abort,
        scope: Scope::Global,
    },
];

/// Git's default `conflict-marker-size`.
pub const MARKER_SIZE: usize = 7;

/// One conflicted region, in lines; its marker lines are the first line
/// of `whole`, the line before `base` when there is one, the line before
/// `theirs` and the last line of `whole`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub whole: Range<usize>,
    pub ours: Range<usize>,
    /// The common ancestor's lines, written in the diff3 and zdiff3
    /// styles.
    pub base: Option<Range<usize>>,
    pub theirs: Range<usize>,
    pub labels: Labels,
}

/// The text after each marker: `HEAD`, a branch, a commit and subject.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Labels {
    pub ours: String,
    pub base: Option<String>,
    pub theirs: String,
}

/// Which marker a line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    /// `<<<<<<<`
    Ours,
    /// `|||||||`
    Base,
    /// `=======`
    Separator,
    /// `>>>>>>>`
    Theirs,
}

/// What a conflict is resolved with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    Ours,
    Theirs,
    Base,
    Both,
    BothReverse,
}

impl Conflict {
    /// The marker lines, in order.
    pub fn markers(&self) -> impl Iterator<Item = (usize, Marker)> + '_ {
        [
            Some((self.whole.start, Marker::Ours)),
            self.base
                .as_ref()
                .map(|base| (base.start - 1, Marker::Base)),
            Some((self.theirs.start - 1, Marker::Separator)),
            Some((self.whole.end - 1, Marker::Theirs)),
        ]
        .into_iter()
        .flatten()
    }

    /// The lines kept by `take`, in order; `None` for the base of a
    /// conflict without one.
    #[must_use]
    pub fn kept(&self, take: Take) -> Option<Vec<Range<usize>>> {
        Some(match take {
            Take::Ours => vec![self.ours.clone()],
            Take::Theirs => vec![self.theirs.clone()],
            Take::Base => vec![self.base.clone()?],
            Take::Both => vec![self.ours.clone(), self.theirs.clone()],
            Take::BothReverse => vec![self.theirs.clone(), self.ours.clone()],
        })
    }
}

/// The marker a line starts with and the label after it: the marker's
/// char `MARKER_SIZE` times, then a space, a line break or the end.
fn marker_of(line: RopeSlice<'_>) -> Option<(Marker, String)> {
    let mut chars = line.chars();
    let first = chars.next()?;
    let marker = match first {
        '<' => Marker::Ours,
        '|' => Marker::Base,
        '=' => Marker::Separator,
        '>' => Marker::Theirs,
        _ => return None,
    };
    for _ in 1..MARKER_SIZE {
        if chars.next()? != first {
            return None;
        }
    }
    match chars.next() {
        None | Some('\n' | '\r') => Some((marker, String::new())),
        Some(' ') => {
            let label: String = chars.collect();
            Some((marker, label.trim_end_matches(['\n', '\r']).to_owned()))
        }
        Some(_) => None,
    }
}

/// The conflicts in `text`, in order. A marker out of order, or a region
/// left open at the end, is plain text; a `<<<<<<<` inside a region
/// starts a new one there.
#[must_use]
pub fn parse(text: RopeSlice<'_>) -> Vec<Conflict> {
    #[derive(Clone, Copy)]
    enum Part {
        Ours,
        Base(usize),
        Theirs(Option<usize>, usize),
    }
    let mut out = Vec::new();
    let mut open: Option<(usize, Part, Labels)> = None;
    for (line, slice) in text.lines().enumerate() {
        let Some((marker, label)) = marker_of(slice) else {
            continue;
        };
        open = match (open.take(), marker) {
            (_, Marker::Ours) => Some((
                line,
                Part::Ours,
                Labels {
                    ours: label,
                    ..Labels::default()
                },
            )),
            (Some((start, Part::Ours, mut labels)), Marker::Base) => {
                labels.base = Some(label);
                Some((start, Part::Base(line), labels))
            }
            (Some((start, Part::Ours, labels)), Marker::Separator) => {
                Some((start, Part::Theirs(None, line), labels))
            }
            (Some((start, Part::Base(base), labels)), Marker::Separator) => {
                Some((start, Part::Theirs(Some(base), line), labels))
            }
            (Some((start, Part::Theirs(base, separator), mut labels)), Marker::Theirs) => {
                labels.theirs = label;
                let ours_end = base.unwrap_or(separator);
                out.push(Conflict {
                    whole: start..line + 1,
                    ours: start + 1..ours_end,
                    base: base.map(|base| base + 1..separator),
                    theirs: separator + 1..line,
                    labels,
                });
                None
            }
            _ => None,
        };
    }
    out
}

/// The conflicts among `conflicts` with a line in `lines`.
#[must_use]
pub fn conflicts_in(conflicts: &[Conflict], lines: Range<usize>) -> &[Conflict] {
    let first = conflicts.partition_point(|conflict| conflict.whole.end <= lines.start);
    let last = conflicts.partition_point(|conflict| conflict.whole.start < lines.end);
    &conflicts[first..last.max(first)]
}

/// How continuing or aborting went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationOutcome {
    NotRepo,
    /// No merge, rebase, cherry-pick or revert stopped.
    Nothing,
    /// A modified document lies in the repository.
    Unsaved,
    /// The repository runs a sync.
    Busy(SyncCommand),
    /// A conflicted file is left; the first one, relative to the root.
    Conflicted(PathBuf),
    /// A merge, cherry-pick or revert waits for its commit.
    Commit,
    /// The abort of `operation` in the repository at `root` waits for a
    /// yes.
    AskAbort {
        root: PathBuf,
        operation: Operation,
    },
    Aborted(Operation),
    /// The rebase went through its last step.
    Rebased,
    /// The rebase stopped at a step with conflicted files.
    RebaseStopped(usize),
    /// The rebase stopped otherwise, at an `edit` step or on an error:
    /// the first line git wrote.
    RebaseHalted(String),
    /// Git failed: the first line it wrote.
    Failed(String),
}

impl OperationOutcome {
    /// Whether git ran and may have moved `HEAD`, the index and files.
    #[must_use]
    pub const fn ran(&self) -> bool {
        matches!(
            self,
            Self::Aborted(_) | Self::Rebased | Self::RebaseStopped(_) | Self::RebaseHalted(_)
        )
    }
}

/// What `Request::GitOperation` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationStep {
    /// Commit the merge, cherry-pick or revert, or continue the rebase.
    Continue,
    /// Check an abort can run and ask.
    CheckAbort,
    /// Abort, once asked.
    Abort,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ConflictState {
    /// The repository root of the abort asked about.
    asked: Option<PathBuf>,
}

impl Document {
    /// The conflicts in the document's text while git reports its file
    /// unmerged, else none.
    #[must_use]
    pub fn git_conflicts(&self) -> &[Conflict] {
        &self.git.conflicts
    }

    /// Raised whenever `git_conflicts` changes.
    #[must_use]
    pub const fn git_conflicts_serial(&self) -> u64 {
        self.git.conflicts_serial
    }

    /// The merge, rebase, cherry-pick or revert stopped in the document's
    /// repository.
    #[must_use]
    pub const fn git_operation(&self) -> Option<Operation> {
        self.git.operation
    }

    /// The path git knows the file by while it reports it unmerged.
    #[must_use]
    pub fn git_unmerged(&self) -> Option<&Path> {
        self.git.unmerged.as_deref()
    }

    /// Parses the conflicts again when the text changed since.
    pub(crate) fn sync_conflicts(&mut self) {
        let git = &mut self.git;
        if git.unmerged.is_none() {
            if !git.conflicts.is_empty() {
                git.conflicts.clear();
                git.conflicts_serial += 1;
            }
            git.conflicts_version = None;
            return;
        }
        if git.conflicts_version == Some(self.version) {
            return;
        }
        let conflicts = parse(self.rope.slice(..));
        git.conflicts_version = Some(self.version);
        if conflicts != git.conflicts {
            git.conflicts = conflicts;
            git.conflicts_serial += 1;
        }
    }
}

impl Editor {
    /// The operation stopped and whether the file is unmerged, as `git`
    /// told by refresh number `refresh`, with `unmerged` the path git
    /// knows the file by; false and nothing changes when the document
    /// closed, has no repository, or a newer read was applied.
    pub fn set_git_merge(
        &mut self,
        document: DocumentId,
        refresh: u64,
        operation: Option<Operation>,
        unmerged: Option<PathBuf>,
    ) -> bool {
        let Some(doc) = self.documents.get_mut(&document) else {
            return false;
        };
        if doc.git_repo().is_none() || refresh <= doc.git.merge_refresh {
            return false;
        }
        doc.git.merge_refresh = refresh;
        doc.git.operation = operation;
        doc.git.unmerged = unmerged;
        doc.sync_conflicts();
        true
    }

    /// Parses the conflicts of the documents edited since.
    pub(crate) fn sync_conflicts(&mut self) {
        for doc in self.documents.values_mut() {
            doc.sync_conflicts();
        }
    }

    /// The conflicts the document shows: none with `git` off.
    #[must_use]
    pub fn git_conflicts(&self, document: DocumentId) -> &[Conflict] {
        if !self.experiment(GIT) {
            return &[];
        }
        self.documents
            .get(&document)
            .map_or(&[], Document::git_conflicts)
    }

    /// What the status line shows of the operation stopped in the
    /// document's repository, with `git` on: `MERGING`, `REBASING 2/5`,
    /// `CHERRY-PICKING`, `REVERTING`.
    #[must_use]
    pub fn git_operation_label(&self, document: DocumentId) -> Option<String> {
        if !self.experiment(GIT) {
            return None;
        }
        Some(self.documents.get(&document)?.git_operation()?.label())
    }

    /// A save of `document` finished: its unmerged file without markers
    /// left is staged as resolved; with markers left the message says how
    /// many.
    pub fn conflict_saved(&mut self, document: DocumentId) {
        if !self.experiment(GIT) {
            return;
        }
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        let Some(path) = doc.git.unmerged.clone() else {
            return;
        };
        if doc.is_modified() {
            return;
        }
        let Some(repo) = doc.git_repo().cloned() else {
            return;
        };
        doc.sync_conflicts();
        let left = doc.git.conflicts.len();
        let name = doc.name();
        if left > 0 {
            let noun = if left == 1 { "conflict" } else { "conflicts" };
            self.set_message(format!("{name}: {left} {noun} left"));
            return;
        }
        let head = doc
            .git_head()
            .is_none_or(|head| !matches!(head, glyph_git::Head::Unborn(_)));
        self.requests.push(Request::GitStageFiles {
            repo,
            head,
            unstage: false,
            files: vec![StageFile {
                path,
                old: None,
                text: None,
            }],
            resolve: Some(name),
        });
    }

    fn git_operation(&mut self, step: OperationStep, at: StatusAt) {
        let modified = self.modified_paths();
        self.requests
            .push(Request::GitOperation { step, at, modified });
    }

    /// The outcome of `Request::GitOperation`.
    pub fn git_operation_done(&mut self, outcome: OperationOutcome) {
        let message = match outcome {
            OperationOutcome::NotRepo => "not a git repository".to_owned(),
            OperationOutcome::Nothing => {
                "no merge, rebase, cherry-pick or revert in progress".to_owned()
            }
            OperationOutcome::Unsaved => "save or close modified files first".to_owned(),
            OperationOutcome::Busy(running) => format!("{} is running", running.name()),
            OperationOutcome::Conflicted(path) => {
                format!("resolve conflicts first: {}", path.to_string_lossy())
            }
            OperationOutcome::Commit => {
                self.git_commit(false);
                return;
            }
            OperationOutcome::AskAbort { root, operation } => {
                self.git_conflict.asked = Some(root);
                let question = format!("abort the {}? (y/n)", operation.name());
                self.open_prompt(Prompt::new(PromptKind::GitAbort, question));
                return;
            }
            OperationOutcome::Aborted(operation) => format!("{} aborted", operation.name()),
            OperationOutcome::Rebased => "rebase finished".to_owned(),
            OperationOutcome::RebaseStopped(count) => {
                let noun = if count == 1 { "file" } else { "files" };
                format!("rebase stopped: {count} conflicted {noun}")
            }
            OperationOutcome::RebaseHalted(line) => format!("rebase stopped: {line}"),
            OperationOutcome::Failed(line) => line,
        };
        self.set_message(message);
    }

    /// The answer to the abort question: `y` aborts, any other key keeps
    /// the operation.
    pub(crate) fn answer_git_abort(&mut self, yes: bool) {
        let Some(root) = self.git_conflict.asked.take() else {
            return;
        };
        if !yes {
            self.set_message("not aborted");
            return;
        }
        let at = StatusAt {
            path: None,
            dir: root,
        };
        self.git_operation(OperationStep::Abort, at);
    }
}

/// The focused document's conflicts, parsed from its text now, or the
/// message to show without any.
fn focused_conflicts(ctx: &Context<'_>) -> Result<Vec<Conflict>, &'static str> {
    if ctx.document().git_unmerged().is_none() {
        return Err("no conflicts");
    }
    let conflicts = parse(ctx.text().slice(..));
    if conflicts.is_empty() {
        return Err("no conflicts");
    }
    Ok(conflicts)
}

fn goto_conflict(
    ctx: &mut Context<'_>,
    missing: &'static str,
    pick: impl Fn(&[usize], usize) -> Option<usize>,
) -> Result<(), EditorError> {
    let conflicts = match focused_conflicts(ctx) {
        Ok(conflicts) => conflicts,
        Err(message) => {
            ctx.editor_mut().set_message(message);
            return Ok(());
        }
    };
    let text = ctx.text().slice(..);
    let starts: Vec<usize> = conflicts
        .iter()
        .map(|conflict| text.line_to_char(conflict.whole.start))
        .collect();
    let mode = ctx.mode();
    let mut moved = false;
    let selection = ctx.selection().transform(|range| {
        let Some(pos) = pick(&starts, cursor::cursor_position(text, range)) else {
            return range;
        };
        moved = true;
        match mode {
            Mode::Select => cursor::extend(text, range, cursor::clamp(text, pos, mode)),
            Mode::Normal | Mode::Insert => cursor::place(text, pos, mode),
        }
    });
    if !moved {
        ctx.editor_mut().set_message(missing);
        return Ok(());
    }
    ctx.set_selection(selection)
}

fn exp_git_conflict_next(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    jumping(ctx, |ctx| {
        goto_conflict(ctx, "no next conflict", |starts, pos| {
            let first = starts.partition_point(|&start| start <= pos);
            (first < starts.len()).then(|| starts[(first + count - 1).min(starts.len() - 1)])
        })
    })
}

fn exp_git_conflict_prev(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    jumping(ctx, |ctx| {
        goto_conflict(ctx, "no previous conflict", |starts, pos| {
            let before = starts.partition_point(|&start| start < pos);
            (before > 0).then(|| starts[before - count.min(before)])
        })
    })
}

/// The lines `range` covers; one ending right after a line break ends
/// on its line.
fn range_lines(text: RopeSlice<'_>, range: TextRange) -> Range<usize> {
    let first = cursor::line_of(text, range.from());
    let last = if range.to() > range.from() {
        cursor::line_of(text, range.to() - 1)
    } else {
        first
    };
    first..last + 1
}

fn line_start(text: RopeSlice<'_>, line: usize) -> usize {
    if line < text.len_lines() {
        text.line_to_char(line)
    } else {
        text.len_chars()
    }
}

/// Replaces each conflict the selections touch by the lines `take`
/// keeps, in one undo step; the kept lines are selected after.
fn resolve(ctx: &mut Context<'_>, take: Take) -> Result<(), EditorError> {
    ctx.check_writable()?;
    let conflicts = match focused_conflicts(ctx) {
        Ok(conflicts) => conflicts,
        Err(message) => {
            ctx.editor_mut().set_message(message);
            return Ok(());
        }
    };
    let text = ctx.text().slice(..);
    let mut touched: Vec<&Conflict> = Vec::new();
    for &range in ctx.selection() {
        for conflict in conflicts_in(&conflicts, range_lines(text, range)) {
            if !touched.iter().any(|seen| std::ptr::eq(*seen, conflict)) {
                touched.push(conflict);
            }
        }
    }
    if touched.is_empty() {
        ctx.editor_mut().set_message("no conflict here");
        return Ok(());
    }
    touched.sort_by_key(|conflict| conflict.whole.start);
    let mut kept = Vec::with_capacity(touched.len());
    for conflict in &touched {
        let Some(lines) = conflict.kept(take) else {
            ctx.editor_mut().set_message("no base in this conflict");
            return Ok(());
        };
        kept.push(lines);
    }
    let mut edits = Vec::with_capacity(touched.len());
    let mut spans = Vec::with_capacity(touched.len());
    let mut shift = 0isize;
    for (conflict, lines) in touched.iter().zip(&kept) {
        let from = line_start(text, conflict.whole.start);
        let to = line_start(text, conflict.whole.end);
        let insert: String = lines
            .iter()
            .map(|lines| {
                text.slice(line_start(text, lines.start)..line_start(text, lines.end))
                    .to_string()
            })
            .collect();
        let len = insert.chars().count();
        let start = from.saturating_add_signed(shift);
        spans.push(TextRange::new(start, start + len));
        shift += len.cast_signed() - (to - from).cast_signed();
        edits.push(Edit::replace(from, to, insert));
    }
    let changeset = ChangeSet::from_edits(text.len_chars(), edits)?;
    let mut tx = Transaction::new(changeset);
    if let Ok(selection) = Selection::new(spans, 0) {
        tx = tx.with_selection(selection);
    }
    ctx.apply(&tx)?;
    let mode = ctx.mode();
    if mode != Mode::Insert {
        let text = ctx.text().slice(..);
        let settled = ctx.selection().transform(|range| {
            if range.is_empty() {
                cursor::place(text, range.from(), mode)
            } else {
                range
            }
        });
        ctx.set_selection(settled)?;
    }
    let (done, left) = (touched.len(), conflicts.len() - touched.len());
    let noun = if done == 1 { "conflict" } else { "conflicts" };
    ctx.editor_mut()
        .set_message(format!("resolved {done} {noun}, {left} left"));
    Ok(())
}

fn exp_git_conflict_ours(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    resolve(ctx, Take::Ours)
}

fn exp_git_conflict_theirs(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    resolve(ctx, Take::Theirs)
}

fn exp_git_conflict_base(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    resolve(ctx, Take::Base)
}

fn exp_git_conflict_both(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    resolve(ctx, Take::Both)
}

fn exp_git_conflict_both_reverse(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    resolve(ctx, Take::BothReverse)
}

#[allow(clippy::unnecessary_wraps)]
fn exp_git_continue(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    let at = editor.status_at();
    editor.git_operation(OperationStep::Continue, at);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn exp_git_abort(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    let at = editor.status_at();
    editor.git_operation(OperationStep::CheckAbort, at);
    Ok(())
}

#[cfg(test)]
mod tests {
    use glyph_core::Rope;

    use super::*;

    fn parsed(text: &str) -> Vec<Conflict> {
        parse(Rope::from_str(text).slice(..))
    }

    fn labels(ours: &str, base: Option<&str>, theirs: &str) -> Labels {
        Labels {
            ours: ours.to_owned(),
            base: base.map(str::to_owned),
            theirs: theirs.to_owned(),
        }
    }

    #[test]
    fn a_two_way_conflict() {
        let text = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\nmore\n>>>>>>> feature/x\nb\n";
        assert_eq!(
            parsed(text),
            [Conflict {
                whole: 1..7,
                ours: 2..3,
                base: None,
                theirs: 4..6,
                labels: labels("HEAD", None, "feature/x"),
            }]
        );
    }

    #[test]
    fn a_diff3_conflict_and_several() {
        let text = "<<<<<<< ours\no\n||||||| base\nb\n=======\nt\n>>>>>>> theirs\nx\n<<<<<<< HEAD\n=======\n>>>>>>> 1a2b3c4 (Subject)\n";
        let conflicts = parsed(text);
        assert_eq!(conflicts.len(), 2);
        assert_eq!(conflicts[0].base, Some(3..4));
        assert_eq!(conflicts[0].ours, 1..2);
        assert_eq!(conflicts[0].theirs, 5..6);
        assert_eq!(conflicts[0].labels, labels("ours", Some("base"), "theirs"));
        assert_eq!(
            conflicts[0].markers().collect::<Vec<_>>(),
            [
                (0, Marker::Ours),
                (2, Marker::Base),
                (4, Marker::Separator),
                (6, Marker::Theirs)
            ]
        );
        assert_eq!(conflicts[1].whole, 8..11);
        assert_eq!((conflicts[1].ours.len(), conflicts[1].theirs.len()), (0, 0));
        assert_eq!(conflicts[1].labels.theirs, "1a2b3c4 (Subject)");
    }

    #[test]
    fn crlf_lines_and_no_trailing_break() {
        let text = "<<<<<<< HEAD\r\na\r\n=======\r\nb\r\n>>>>>>> x";
        let conflicts = parsed(text);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].labels, labels("HEAD", None, "x"));
        assert_eq!(conflicts[0].whole, 0..5);
    }

    #[test]
    fn unclosed_out_of_order_and_odd_markers_are_text() {
        assert_eq!(parsed("<<<<<<< HEAD\na\n=======\nb\n").len(), 0);
        assert_eq!(parsed("=======\n<<<<<<< HEAD\n>>>>>>> x\n").len(), 0);
        assert_eq!(parsed(" <<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n").len(), 0);
        assert_eq!(parsed("<<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n").len(), 0);
        assert_eq!(parsed("<<<<<<<x\na\n=======\nb\n>>>>>>> x\n").len(), 0);
        let restarted = parsed("<<<<<<< a\nx\n<<<<<<< b\ny\n=======\nz\n>>>>>>> c\n");
        assert_eq!(restarted.len(), 1);
        assert_eq!(restarted[0].whole, 2..7);
    }

    #[test]
    fn conflicts_in_lines() {
        let text = "<<<<<<< a\n=======\n>>>>>>> b\nx\n<<<<<<< a\n=======\n>>>>>>> b\n";
        let conflicts = parsed(text);
        assert_eq!(conflicts_in(&conflicts, 0..1).len(), 1);
        assert_eq!(conflicts_in(&conflicts, 3..4).len(), 0);
        assert_eq!(conflicts_in(&conflicts, 2..5).len(), 2);
        assert_eq!(conflicts_in(&conflicts, 6..9)[0].whole, 4..7);
    }
}

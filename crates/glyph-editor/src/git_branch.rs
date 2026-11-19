//! Switching and creating branches, and the branch the status line
//! shows.

use std::path::PathBuf;

use glyph_git::{Head, RefEntry, RefKind, SyncCommand};

use crate::command::{Command, Context, Scope};
use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::git_log::ref_items;
use crate::git_status::StatusAt;
use crate::picker::{Items, PickerId, PickerKind, RefsMode, Target};
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;

pub(crate) const BUILTIN: [Command; 2] = [
    Command {
        name: "git_switch",
        doc: "Switch to a branch, a remote branch or a tag of the repository.",
        run: git_switch,
        scope: Scope::Global,
    },
    Command {
        name: "git_branch_create",
        doc: "Create a branch at HEAD and switch to it.",
        run: git_branch_create,
        scope: Scope::Global,
    },
];

const UNSAVED: &str = "save or close modified files first";

/// A ref to switch to: its kind and short name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchRef {
    pub kind: RefKind,
    pub name: String,
}

/// How a branch job went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchOutcome {
    /// The refs of the repository at `root`, for the switch picker.
    Refs {
        root: PathBuf,
        refs: Vec<RefEntry>,
    },
    /// Switched to this branch or tag.
    Switched(String),
    /// Created and switched to this branch.
    Created(String),
    NotRepo,
    /// A modified document lies in the repository.
    Unsaved,
    /// The repository runs a sync.
    Busy(SyncCommand),
    /// Not a name git takes for a branch.
    Invalid,
    /// A branch of that name exists.
    Exists(String),
    /// `git switch` failed: the first line it wrote.
    SwitchFailed(String),
    /// Reading the repository failed.
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BranchState {
    seq: u64,
    /// The newest refs read asked for, and the switch picker it fills
    /// when it was resumed.
    asked: Option<(u64, Option<PickerId>)>,
}

impl BranchState {
    /// Emptied for another project; the sequence goes on, so a late
    /// answer for this one matches nothing.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            seq: self.seq,
            ..Self::default()
        };
    }
}

impl Document {
    /// Where `HEAD` of the document's repository is; `None` outside one
    /// and before the first read.
    #[must_use]
    pub const fn git_head(&self) -> Option<&Head> {
        self.git.head.as_ref()
    }
}

impl Editor {
    /// The paths of the modified documents.
    pub(crate) fn modified_paths(&self) -> Vec<PathBuf> {
        self.documents
            .values()
            .filter(|doc| doc.is_modified())
            .filter_map(|doc| doc.path().map(PathBuf::from))
            .collect()
    }

    fn ask_switch_refs(&mut self, at: StatusAt, picker: Option<PickerId>) {
        self.git_branch.seq += 1;
        let seq = self.git_branch.seq;
        self.git_branch.asked = Some((seq, picker));
        let modified = self.modified_paths();
        self.requests
            .push(Request::GitSwitchRefs { seq, at, modified });
    }

    /// `git_switch`: reads the refs of the focused document's
    /// repository, else the working directory's, for the switch picker.
    pub(crate) fn git_switch(&mut self) {
        let at = self.status_at();
        self.ask_switch_refs(at, None);
    }

    /// Opens the switch picker of `root` again over its refs read anew.
    pub(crate) fn resume_switch_picker(&mut self, root: PathBuf) -> Option<PickerId> {
        let at = StatusAt {
            path: None,
            dir: root.clone(),
        };
        let kind = PickerKind::Refs {
            mode: RefsMode::Switch { root },
        };
        let id = self.open_picker(kind, Items::default(), true)?;
        self.ask_switch_refs(at, Some(id));
        Some(id)
    }

    /// A row of the switch picker of `root` chosen.
    pub(crate) fn switch_to(&mut self, root: PathBuf, target: &Target) {
        let Target::Ref { kind, name, .. } = target else {
            return;
        };
        let to = SwitchRef {
            kind: *kind,
            name: name.clone(),
        };
        let modified = self.modified_paths();
        self.requests
            .push(Request::GitSwitch { root, to, modified });
        self.set_message(format!("switching to {name}…"));
    }

    /// `git_branch_create`: asks for the new branch's name.
    fn ask_branch_name(&mut self) {
        self.open_prompt(Prompt::new(PromptKind::Branch, "new branch: "));
    }

    /// The new branch's name entered: the job checks and creates it.
    pub(crate) fn accept_branch_name(&mut self, line: &str) {
        let name = line.trim();
        if name.is_empty() {
            return;
        }
        let at = self.status_at();
        self.requests.push(Request::GitBranchCreate {
            at,
            name: name.to_owned(),
        });
    }

    /// The answer to `Request::GitSwitchRefs` `seq`; dropped unless it is
    /// the newest. True when taken.
    pub fn git_switch_refs(&mut self, seq: u64, outcome: BranchOutcome) -> bool {
        let picker = match self.git_branch.asked {
            Some((asked, picker)) if asked == seq => picker,
            _ => return false,
        };
        self.git_branch.asked = None;
        let ours = |editor: &Self| {
            editor
                .window
                .picker
                .as_ref()
                .is_some_and(|open| Some(open.id()) == picker)
        };
        if picker.is_some() && !ours(self) {
            return false;
        }
        let BranchOutcome::Refs { root, refs } = outcome else {
            if picker.is_some() {
                self.close_picker();
            }
            self.git_branch_done(outcome);
            return true;
        };
        let items = ref_items(&refs, false, true);
        if picker.is_some() {
            if let Some(open) = &mut self.window.picker {
                open.append(items, true);
            }
            return true;
        }
        if items.is_empty() {
            self.set_message("no other branch or tag");
            return true;
        }
        let kind = PickerKind::Refs {
            mode: RefsMode::Switch { root },
        };
        self.open_picker(kind, items.into_iter().collect(), false);
        true
    }

    /// A switch or create ended with `outcome`.
    pub fn git_branch_done(&mut self, outcome: BranchOutcome) {
        let message = match outcome {
            BranchOutcome::Refs { .. } => return,
            BranchOutcome::Switched(name) => format!("switched to {name}"),
            BranchOutcome::Created(name) => format!("created and switched to {name}"),
            BranchOutcome::NotRepo => "not a git repository".to_owned(),
            BranchOutcome::Unsaved => UNSAVED.to_owned(),
            BranchOutcome::Busy(running) => format!("{} is running", running.name()),
            BranchOutcome::Invalid => "not a valid branch name".to_owned(),
            BranchOutcome::Exists(name) => format!("branch {name} exists"),
            BranchOutcome::SwitchFailed(line) => format!("cannot switch: {line}"),
            BranchOutcome::Failed(line) => line,
        };
        self.set_message(message);
    }

    /// `HEAD` read by refresh number `refresh`; false and nothing
    /// changes when the document closed, has no repository, or a newer
    /// read was applied.
    pub fn set_git_head(&mut self, document: DocumentId, refresh: u64, head: Option<Head>) -> bool {
        let Some(doc) = self.documents.get_mut(&document) else {
            return false;
        };
        if doc.git_repo().is_none() || refresh <= doc.git.head_refresh {
            return false;
        }
        doc.git.head_refresh = refresh;
        doc.git.head = head;
        true
    }

    /// What the status line shows of the document's `HEAD`: the branch, `(<hash>)` detached or `(no commits)`.
    #[must_use]
    pub fn git_head_label(&self, document: DocumentId) -> Option<String> {
        let head = self.documents.get(&document)?.git_head()?;
        Some(head.label())
    }
}

#[allow(clippy::unnecessary_wraps)]
fn git_switch(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().git_switch();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_branch_create(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().ask_branch_name();
    Ok(())
}

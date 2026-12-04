#[allow(dead_code)]
mod common;

use std::time::{Duration, Instant};

use common::{HistoryOp, edits_from, history_ops, model_apply, text};
use proptest::prelude::*;
use querion_core::{ChangeSet, DEFAULT_PAUSE, History, Revision, Rope, Selection, Transaction};

const STEP: Duration = Duration::from_millis(10);

/// A history next to a model that keeps the text of every revision and
/// predicts which edits merge.
struct Run {
    history: History,
    rope: Rope,
    selection: Selection,
    now: Instant,
    texts: Vec<String>,
    parents: Vec<usize>,
    open: bool,
    last_edit: Instant,
    last_after: Option<Selection>,
}

impl Run {
    fn new(model: String, rope: Rope) -> Self {
        let now = Instant::now();
        Self {
            history: History::new(rope.len_chars()),
            rope,
            selection: Selection::point(0),
            now,
            texts: vec![model],
            parents: vec![0],
            open: false,
            last_edit: now,
            last_after: None,
        }
    }

    fn current(&self) -> usize {
        self.history.current().index()
    }

    fn run(&mut self, ops: Vec<HistoryOp>) -> Result<(), TestCaseError> {
        for op in ops {
            self.step(op)?;
        }
        Ok(())
    }

    fn step(&mut self, op: HistoryOp) -> Result<(), TestCaseError> {
        let old = self.current();
        let count = self.history.revision_count();
        let before = self.rope.clone();
        let (tx, expected) = match op {
            HistoryOp::Edit { steps, cursor } => return self.edit(steps, cursor),
            HistoryOp::Seal => {
                self.history.seal();
                self.open = false;
                return Ok(());
            }
            HistoryOp::Pause => {
                self.now += DEFAULT_PAUSE;
                return Ok(());
            }
            HistoryOp::Undo => (self.history.undo(&mut self.rope)?, self.parents[old]),
            HistoryOp::Redo => {
                let tx = self.history.redo(&mut self.rope)?;
                let new = self.current();
                prop_assert!(tx.is_none() || self.parents[new] == old);
                (tx, new)
            }
            HistoryOp::Jump(seed) => {
                let target = seed % count;
                (
                    self.history
                        .jump_to(Revision::new(target), &mut self.rope)?,
                    target,
                )
            }
            HistoryOp::Earlier(n) => (
                self.history.earlier(n, &mut self.rope)?,
                old.saturating_sub(n),
            ),
            HistoryOp::Later(n) => (
                self.history.later(n, &mut self.rope)?,
                (old + n).min(count - 1),
            ),
        };
        self.open = false;
        prop_assert_eq!(self.current(), expected);
        prop_assert_eq!(tx.is_some(), expected != old);
        if let Some(tx) = tx {
            let mut replay = before;
            tx.apply(&mut replay)?;
            prop_assert_eq!(&replay, &self.rope);
            let selection = tx.selection();
            prop_assert!(selection.is_some_and(|s| s.is_within(self.rope.len_chars())));
            if let Some(selection) = selection {
                self.selection = selection.clone();
            }
        } else {
            prop_assert_eq!(&before, &self.rope);
        }
        self.check_text()
    }

    fn edit(
        &mut self,
        steps: Vec<common::EditStep>,
        cursor: Option<usize>,
    ) -> Result<(), TestCaseError> {
        let old = self.current();
        let len = self.rope.len_chars();
        self.now += STEP;
        if let Some(cursor) = cursor {
            self.selection = Selection::point(cursor % (len + 1));
        }
        let edits = edits_from(len, steps);
        let text = model_apply(&self.texts[old], &edits);
        let tx = Transaction::new(ChangeSet::from_edits(len, edits)?);
        let identity = tx.changes().is_identity();
        let merges = !identity
            && self.open
            && self.now.duration_since(self.last_edit) < DEFAULT_PAUSE
            && self.last_after.as_ref() == Some(&self.selection);
        let selection_before = self.selection.clone();
        self.history
            .apply(&tx, &selection_before, &mut self.rope, self.now)?;
        let after = selection_before.map(tx.changes());
        if identity {
            prop_assert_eq!(self.current(), old);
        } else if merges {
            prop_assert_eq!(self.current(), old);
            self.texts[old] = text;
        } else {
            prop_assert_eq!(self.current(), self.texts.len());
            self.texts.push(text);
            self.parents.push(old);
        }
        if !identity {
            self.open = true;
            self.last_edit = self.now;
            self.last_after = Some(after.clone());
        }
        self.selection = after;
        self.check_text()
    }

    fn check_text(&self) -> Result<(), TestCaseError> {
        prop_assert_eq!(self.rope.to_string(), self.texts[self.current()].clone());
        prop_assert_eq!(self.history.revision_count(), self.texts.len());
        Ok(())
    }
}

proptest! {
    #[test]
    fn every_step_matches_the_model((model, rope) in text(), ops in history_ops()) {
        Run::new(model, rope).run(ops)?;
    }

    #[test]
    fn undo_to_the_root_restores_the_original((model, rope) in text(), ops in history_ops()) {
        let mut run = Run::new(model.clone(), rope);
        run.run(ops)?;
        while run.history.undo(&mut run.rope)?.is_some() {}
        prop_assert!(run.history.at_root());
        prop_assert_eq!(run.rope.to_string(), model);
    }

    #[test]
    fn jump_to_any_revision_gives_its_text(
        (model, rope) in text(),
        ops in history_ops(),
    ) {
        let mut run = Run::new(model, rope);
        run.run(ops)?;
        for target in 0..run.history.revision_count() {
            let mut history = run.history.clone();
            let mut rope = run.rope.clone();
            history.jump_to(Revision::new(target), &mut rope)?;
            prop_assert_eq!(rope.to_string(), run.texts[target].clone());
        }
    }
}

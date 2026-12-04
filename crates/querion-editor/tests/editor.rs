use std::time::{Duration, Instant};

use proptest::prelude::*;
use querion_core::change::keep_breaks;
use querion_core::{ChangeSet, Edit, Rope, Selection, Transaction};
use querion_editor::{Editor, EditorError, ViewId};

const PIECES: [&str; 8] = ["a", "Z", " ", "\n", "\r\n", "é", "中", "👩\u{200d}💻"];

#[derive(Debug, Clone)]
enum Step {
    Edit {
        view: usize,
        edits: Vec<(usize, usize, Option<&'static str>)>,
        cursor: Option<usize>,
    },
    Select {
        view: usize,
        anchor: usize,
        head: usize,
    },
    Undo {
        view: usize,
    },
    Redo {
        view: usize,
    },
    Focus {
        view: usize,
    },
}

fn piece() -> impl Strategy<Value = &'static str> {
    prop::sample::select(PIECES.to_vec())
}

fn step() -> impl Strategy<Value = Step> {
    let edit = (
        any::<usize>(),
        prop::collection::vec(
            (any::<usize>(), 0..4_usize, prop::option::of(piece())),
            1..4,
        ),
        prop::option::of(any::<usize>()),
    )
        .prop_map(|(view, edits, cursor)| Step::Edit {
            view,
            edits,
            cursor,
        });
    prop_oneof![
        4 => edit,
        2 => (any::<usize>(), any::<usize>(), any::<usize>())
            .prop_map(|(view, anchor, head)| Step::Select { view, anchor, head }),
        2 => any::<usize>().prop_map(|view| Step::Undo { view }),
        1 => any::<usize>().prop_map(|view| Step::Redo { view }),
        1 => any::<usize>().prop_map(|view| Step::Focus { view }),
    ]
}

fn initial() -> impl Strategy<Value = String> {
    prop::collection::vec(piece(), 0..12).prop_map(|pieces| pieces.concat())
}

/// Sorted, non-overlapping edits from seeds against a text of `len` chars.
fn edits_from(len: usize, seeds: &[(usize, usize, Option<&'static str>)]) -> Vec<Edit> {
    let mut edits: Vec<Edit> = Vec::new();
    let mut starts: Vec<_> = seeds
        .iter()
        .map(|&(at, span, text)| {
            let from = at % (len + 1);
            let to = (from + span).min(len);
            (from, to, text)
        })
        .collect();
    starts.sort_by_key(|&(from, to, _)| (from, to));
    for (from, to, text) in starts {
        if edits.last().is_some_and(|last| from < last.to) {
            continue;
        }
        edits.push(Edit {
            from,
            to,
            text: text.map(str::to_owned),
        });
    }
    edits
}

fn model_apply(model: &str, edits: &[Edit]) -> String {
    let chars: Vec<char> = model.chars().collect();
    let mut out = String::new();
    let mut pos = 0;
    for edit in edits {
        out.extend(&chars[pos..edit.from]);
        out.push_str(edit.text.as_deref().unwrap_or(""));
        pos = edit.to;
    }
    out.extend(&chars[pos..]);
    out
}

/// Every revision's text; with a pause between all steps nothing merges.
struct Model {
    texts: Vec<String>,
    parent: Vec<usize>,
    last_child: Vec<Option<usize>>,
    current: usize,
}

impl Model {
    fn new(text: String) -> Self {
        Self {
            texts: vec![text],
            parent: vec![0],
            last_child: vec![None],
            current: 0,
        }
    }

    fn text(&self) -> &str {
        &self.texts[self.current]
    }

    fn edit(&mut self, text: String) {
        let id = self.texts.len();
        self.texts.push(text);
        self.parent.push(self.current);
        self.last_child.push(None);
        self.last_child[self.current] = Some(id);
        self.current = id;
    }

    fn undo(&mut self) -> bool {
        if self.current == 0 {
            return false;
        }
        let parent = self.parent[self.current];
        self.last_child[parent] = Some(self.current);
        self.current = parent;
        true
    }

    fn redo(&mut self) -> bool {
        match self.last_child[self.current] {
            Some(child) => {
                self.current = child;
                true
            }
            None => false,
        }
    }
}

struct Setup {
    editor: Editor,
    views: Vec<ViewId>,
    model: Model,
    version: u64,
}

fn setup(text: &str, views: usize) -> Result<Setup, EditorError> {
    let mut editor = Editor::new();
    let scratch = editor.focused_view().document();
    let doc = editor.open_document(Rope::from_str(text), None);
    let views = (0..views)
        .map(|_| editor.open_view(doc))
        .collect::<Result<Vec<_>, _>>()?;
    editor.close_document(scratch)?;
    Ok(Setup {
        editor,
        views,
        model: Model::new(text.to_owned()),
        version: 0,
    })
}

fn run_step(s: &mut Setup, step: &Step, now: Instant) -> Result<(), TestCaseError> {
    let pick = |view: usize| s.views[view % s.views.len()];
    let len = s.editor.focused_document().text().len_chars();
    match step {
        Step::Edit {
            view,
            edits,
            cursor,
        } => {
            let view = pick(*view);
            let edits = edits_from(len, edits);
            let changes = ChangeSet::from_edits(len, edits.iter().cloned())?;
            let identity = changes.is_identity();
            let len_after = changes.len_after();
            let ending = s.editor.focused_document().line_ending().as_str();
            let fix = keep_breaks(&Rope::from_str(s.model.text()), &changes, ending)?;
            let mut tx = Transaction::new(changes);
            if let Some(at) = cursor {
                tx = tx.with_selection(Selection::point(at % (len_after + 1)));
            }
            s.editor.apply(view, &tx, now)?;
            if !identity {
                let mut text = Rope::from_str(&model_apply(s.model.text(), &edits));
                fix.apply(&mut text)?;
                s.model.edit(text.to_string());
                s.version += 1;
            }
        }
        Step::Select { view, anchor, head } => {
            let selection = Selection::single(anchor % (len + 1), head % (len + 1));
            s.editor.set_selection(pick(*view), selection)?;
        }
        Step::Undo { view } => {
            let moved = s.editor.undo(pick(*view))?;
            prop_assert_eq!(moved, s.model.undo());
            s.version += u64::from(moved);
        }
        Step::Redo { view } => {
            let moved = s.editor.redo(pick(*view))?;
            prop_assert_eq!(moved, s.model.redo());
            s.version += u64::from(moved);
        }
        Step::Focus { view } => s.editor.focus(pick(*view))?,
    }
    Ok(())
}

fn check(s: &Setup) -> Result<(), TestCaseError> {
    let doc = s.editor.focused_document();
    prop_assert_eq!(doc.text().to_string(), s.model.text());
    prop_assert_eq!(doc.version(), s.version);
    let len = doc.text().len_chars();
    for (_, view) in s.editor.views() {
        prop_assert!(view.selection().is_within(len));
    }
    Ok(())
}

fn times() -> impl Iterator<Item = Instant> {
    let start = Instant::now();
    (1..).map(move |n| start + Duration::from_secs(2 * n))
}

proptest! {
    #[test]
    fn views_follow_a_string_model(
        text in initial(),
        views in 2..=3_usize,
        steps in prop::collection::vec(step(), 0..40),
    ) {
        let mut s = setup(&text, views)?;
        for (step, now) in steps.iter().zip(times()) {
            run_step(&mut s, step, now)?;
            check(&s)?;
        }
    }

    #[test]
    fn undo_to_the_root_restores_the_text(
        text in initial(),
        views in 2..=3_usize,
        steps in prop::collection::vec(step(), 0..40),
    ) {
        let mut s = setup(&text, views)?;
        for (step, now) in steps.iter().zip(times()) {
            run_step(&mut s, step, now)?;
        }
        let view = s.editor.focused();
        while s.editor.undo(view)? {}
        let doc = s.editor.focused_document();
        prop_assert_eq!(doc.text().to_string(), text);
        let len = doc.text().len_chars();
        for (_, view) in s.editor.views() {
            prop_assert!(view.selection().is_within(len));
        }
    }
}

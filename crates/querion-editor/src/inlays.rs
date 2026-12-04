use querion_config::Color;
use querion_core::{Assoc, ChangeSet};

use crate::markup::Role;

/// What a swatch puts in its row: a no-break space its square is drawn
/// over and a thin space before the text after it.
pub const SWATCH_TEXT: &str = "\u{a0}\u{2009}";

/// Which side of its position an inlay stays on when text is inserted
/// exactly there: `Before` keeps it before the new text, `After` moves
/// it along after the new text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Affinity {
    Before,
    After,
}

impl Affinity {
    const fn assoc(self) -> Assoc {
        match self {
            Self::Before => Assoc::Before,
            Self::After => Assoc::After,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InlayContent {
    /// Drawn in `role`'s color; `Role::Text` is the theme's inlay text
    /// color.
    Text { text: String, role: Role },
    /// A one-cell square of `color`.
    Swatch { color: Color },
}

impl InlayContent {
    /// The text the inlay puts in its row.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Text { text, .. } => text,
            Self::Swatch { .. } => SWATCH_TEXT,
        }
    }
}

/// Read-only content shown inside a line before the char `pos`, not
/// part of the text: cursors, selections and clicks skip over it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Inlay {
    pub pos: usize,
    pub affinity: Affinity,
    pub content: InlayContent,
}

/// Who gave a document's inlays; each source replaces only its own. At
/// one position inlays show `Before` ones first, then by source, then
/// in the order their source gave them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InlaySource {
    /// Tests and benchmarks; no feature sets it.
    Test,
    /// Swatches before the colors written in the text.
    Colors,
}

/// A document's inlays per source, each sorted by position.
#[derive(Debug, Clone, Default)]
pub(crate) struct Inlays {
    /// Sorted by source, none empty.
    sources: Vec<(InlaySource, Vec<Inlay>)>,
    /// Raised by every `set`.
    generation: u64,
}

impl Inlays {
    #[cfg(test)]
    pub(crate) const NONE: Self = Self {
        sources: Vec::new(),
        generation: 0,
    };

    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Replaces `source`'s inlays with `inlays` on a text of `len` chars:
    /// those past its end and those with no text are left out, control
    /// chars in a text show as spaces.
    pub(crate) fn set(&mut self, source: InlaySource, mut inlays: Vec<Inlay>, len: usize) {
        inlays.retain(|inlay| inlay.pos <= len && !inlay.content.text().is_empty());
        for inlay in &mut inlays {
            if let InlayContent::Text { text, .. } = &mut inlay.content
                && text.contains(char::is_control)
            {
                *text = text
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
            }
        }
        inlays.sort_by_key(|inlay| inlay.pos);
        self.generation += 1;
        match self.sources.binary_search_by_key(&source, |(at, _)| *at) {
            Ok(at) if inlays.is_empty() => {
                self.sources.remove(at);
            }
            Ok(at) => self.sources[at].1 = inlays,
            Err(_) if inlays.is_empty() => {}
            Err(at) => self.sources.insert(at, (source, inlays)),
        }
    }

    /// Moves every inlay through `changes` by its affinity, dropping
    /// those whose char they stick to was deleted: the one at `pos` for
    /// `After`, the one before it for `Before`.
    pub(crate) fn edited(&mut self, changes: &ChangeSet) {
        if self.sources.is_empty() || changes.is_identity() {
            return;
        }
        let len = changes.len_before();
        for (_, inlays) in &mut self.sources {
            let mut positions: Vec<(usize, Assoc)> = Vec::with_capacity(inlays.len() * 2);
            for inlay in inlays.iter() {
                let (pos, assoc) = (inlay.pos, inlay.affinity.assoc());
                let pair = match inlay.affinity {
                    Affinity::After if pos < len => [(pos, assoc), (pos + 1, Assoc::Before)],
                    Affinity::Before if pos > 0 => [(pos - 1, Assoc::After), (pos, assoc)],
                    _ => [(pos, assoc), (pos, assoc)],
                };
                positions.extend(pair);
            }
            changes.map_positions(&mut positions);
            let (pairs, _) = positions.as_chunks::<2>();
            let mut kept = pairs.iter();
            inlays.retain_mut(|inlay| {
                let Some(&[(a, _), (b, _)]) = kept.next() else {
                    return false;
                };
                let anchored = match inlay.affinity {
                    Affinity::After if inlay.pos < len => Some(a),
                    Affinity::Before if inlay.pos > 0 => Some(b),
                    _ => None,
                };
                match anchored {
                    Some(pos) if b == a + 1 => {
                        inlay.pos = pos;
                        true
                    }
                    Some(_) => false,
                    None => {
                        inlay.pos = a;
                        true
                    }
                }
            });
            inlays.sort_by_key(|inlay| inlay.pos);
        }
        self.sources.retain(|(_, inlays)| !inlays.is_empty());
    }

    /// `source`'s inlays, sorted by position.
    pub(crate) fn of(&self, source: InlaySource) -> &[Inlay] {
        self.sources
            .binary_search_by_key(&source, |(at, _)| *at)
            .map_or(&[], |at| &self.sources[at].1)
    }

    /// The inlays at the chars `from..to`, in the order they show.
    pub(crate) fn between(&self, from: usize, to: usize) -> Vec<&Inlay> {
        let mut out: Vec<&Inlay> = Vec::new();
        for (_, inlays) in &self.sources {
            let start = inlays.partition_point(|inlay| inlay.pos < from);
            let end = inlays.partition_point(|inlay| inlay.pos < to);
            out.extend(&inlays[start..end]);
        }
        out.sort_by_key(|inlay| (inlay.pos, inlay.affinity));
        out
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::{Edit, Rope};

    use super::*;

    fn text(pos: usize, affinity: Affinity, text: &str) -> Inlay {
        Inlay {
            pos,
            affinity,
            content: InlayContent::Text {
                text: text.to_owned(),
                role: Role::Text,
            },
        }
    }

    fn swatch(pos: usize) -> Inlay {
        Inlay {
            pos,
            affinity: Affinity::After,
            content: InlayContent::Swatch {
                color: Color::rgb(1, 2, 3),
            },
        }
    }

    fn store(len: usize, inlays: Vec<Inlay>) -> Inlays {
        let mut store = Inlays::default();
        store.set(InlaySource::Test, inlays, len);
        store
    }

    fn positions(store: &Inlays) -> Vec<usize> {
        store
            .between(0, usize::MAX)
            .iter()
            .map(|inlay| inlay.pos)
            .collect()
    }

    fn changes(len: usize, edits: impl IntoIterator<Item = Edit>) -> ChangeSet {
        ChangeSet::from_edits(len, edits).expect("edits")
    }

    #[test]
    fn an_insert_at_the_position_moves_only_after_inlays() {
        let mut both = store(
            10,
            vec![
                text(4, Affinity::Before, "b"),
                text(4, Affinity::After, "a"),
            ],
        );
        both.edited(&changes(10, [Edit::insert(4, "xyz")]));
        let shown: Vec<(usize, &str)> = both
            .between(0, 20)
            .iter()
            .map(|inlay| (inlay.pos, inlay.content.text()))
            .collect();
        assert_eq!(shown, [(4, "b"), (7, "a")]);
    }

    #[test]
    fn inserts_before_move_and_inserts_after_keep() {
        for affinity in [Affinity::Before, Affinity::After] {
            let mut one = store(10, vec![text(4, affinity, "x")]);
            one.edited(&changes(10, [Edit::insert(1, "ab")]));
            assert_eq!(positions(&one), [6], "{affinity:?}");
            one.edited(&changes(12, [Edit::insert(9, "ab")]));
            assert_eq!(positions(&one), [6], "{affinity:?}");
        }
    }

    #[test]
    fn deleting_the_anchor_char_drops_the_inlay() {
        let mut after = store(10, vec![text(4, Affinity::After, "x")]);
        after.edited(&changes(10, [Edit::delete(3, 4)]));
        assert_eq!(positions(&after), [3]);
        after.edited(&changes(9, [Edit::delete(3, 4)]));
        assert!(after.is_empty());
        let mut before = store(10, vec![text(4, Affinity::Before, "x")]);
        before.edited(&changes(10, [Edit::delete(4, 6)]));
        assert_eq!(positions(&before), [4]);
        before.edited(&changes(8, [Edit::delete(3, 4)]));
        assert!(before.is_empty());
    }

    #[test]
    fn inlays_without_an_anchor_char_stay() {
        let mut ends = store(
            4,
            vec![
                text(0, Affinity::Before, "s"),
                text(4, Affinity::After, "e"),
            ],
        );
        ends.edited(&changes(4, [Edit::delete(0, 4)]));
        assert_eq!(positions(&ends), [0, 0]);
    }

    #[test]
    fn a_replace_across_three_inlays_drops_those_it_covers() {
        let mut three = store(20, vec![swatch(2), swatch(5), swatch(8), swatch(15)]);
        three.edited(&changes(20, [Edit::replace(4, 10, "#fff")]));
        assert_eq!(positions(&three), [2, 13]);
    }

    #[test]
    fn inlays_at_one_position_show_before_first_then_by_source_then_given_order() {
        let mut store = store(
            10,
            vec![
                text(3, Affinity::After, "a1"),
                text(3, Affinity::Before, "b1"),
                text(3, Affinity::After, "a2"),
                text(1, Affinity::After, "first"),
            ],
        );
        let shown: Vec<&str> = store
            .between(0, 10)
            .iter()
            .map(|inlay| inlay.content.text())
            .collect();
        assert_eq!(shown, ["first", "b1", "a1", "a2"]);
        store.set(InlaySource::Test, Vec::new(), 10);
        assert!(store.is_empty());
    }

    #[test]
    fn set_raises_the_generation_and_cleans_the_inlays() {
        let mut store = Inlays::default();
        assert_eq!(store.generation(), 0);
        store.set(
            InlaySource::Test,
            vec![
                text(2, Affinity::After, "a\nb\t"),
                text(3, Affinity::After, ""),
                text(11, Affinity::After, "past"),
                text(1, Affinity::After, "c"),
            ],
            10,
        );
        assert_eq!(store.generation(), 1);
        let shown: Vec<(usize, &str)> = store
            .between(0, 11)
            .iter()
            .map(|inlay| (inlay.pos, inlay.content.text()))
            .collect();
        assert_eq!(shown, [(1, "c"), (2, "a b ")]);
        assert_eq!(store.between(2, 3).len(), 1);
        assert_eq!(store.between(3, 10), Vec::<&Inlay>::new());
    }

    #[test]
    fn undo_moves_inlays_back_with_the_text() {
        let rope = Rope::from_str("let x = 1;");
        let mut store = store(10, vec![text(5, Affinity::After, ": i32")]);
        let typed = changes(10, [Edit::insert(4, "mut ")]);
        store.edited(&typed);
        assert_eq!(positions(&store), [9]);
        store.edited(&typed.invert(rope.slice(..)).expect("inverse"));
        assert_eq!(positions(&store), [5]);
    }

    proptest! {
        #[test]
        fn edits_keep_inlays_sorted_and_in_the_text(
            at in proptest::collection::vec((0usize..40, any::<bool>()), 0..12),
            edits in proptest::collection::vec((0usize..40, 0usize..5, "[a-z]{0,4}"), 1..6),
        ) {
            let mut len = 40;
            let inlays = at
                .iter()
                .map(|&(pos, before)| {
                    let affinity = if before { Affinity::Before } else { Affinity::After };
                    text(pos, affinity, "x")
                })
                .collect();
            let mut store = store(len, inlays);
            for (from, delete, insert) in edits {
                let from = from.min(len);
                let to = (from + delete).min(len);
                let change = changes(len, [Edit::replace(from, to, insert)]);
                len = change.len_after();
                store.edited(&change);
                let shown = positions(&store);
                prop_assert!(shown.is_sorted());
                prop_assert!(shown.iter().all(|&pos| pos <= len));
            }
        }
    }
}

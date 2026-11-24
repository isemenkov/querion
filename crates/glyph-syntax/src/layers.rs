use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use tree_sitter::InputEdit;

use crate::inject::Layer;

/// Cells made at once when a reader first needs one of them.
const CHUNK: usize = 64;

/// The injected layers of a tree, shallow ones first, kept in step with
/// the text lazily: an edit moves at once the layers it reaches and only
/// logs itself for the rest, which a reader brings up to date the first
/// time it asks for one. A layer brought up equals one every edit moved
/// at once: it goes through the same edits in the same order. Copies
/// share the layers brought up so far.
#[derive(Debug, Clone, Default)]
pub(crate) struct Layers(Arc<Inner>);

impl std::ops::Deref for Layers {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl Layers {
    pub(crate) fn new(layers: Vec<Arc<Layer>>) -> Self {
        Self(Arc::new(Inner::new(layers)))
    }

    /// Moves the layers each edit reaches, in order, and logs the edits
    /// for the rest: those wholly before an edit stay, those wholly
    /// after it only shift.
    pub(crate) fn edit(&mut self, edits: &[InputEdit]) {
        if self.len() > 0 && !edits.is_empty() {
            Arc::make_mut(&mut self.0).edit(edits);
        }
    }
}

/// The parse's layers, what happened since and the layers brought up.
#[derive(Debug, Clone, Default)]
pub(crate) struct Inner {
    base: Arc<Base>,
    pending: Arc<Pending>,
    /// The layers brought up to the whole log.
    cells: Arc<Cells>,
    /// Those of the log before the last `edit`, so a layer read then
    /// goes through the newer edits alone.
    prev: Option<Arc<Cells>>,
}

/// What happened since the parse.
#[derive(Debug, Clone, Default)]
struct Pending {
    /// The edits, in order.
    log: Vec<InputEdit>,
    /// The layers an edit reached, by slot.
    moved: Vec<Moved>,
}

/// The layers as the parse gave them, with an index by their bytes.
#[derive(Debug, Default)]
struct Base {
    layers: Vec<Arc<Layer>>,
    /// The slots by the start of their bytes.
    by_start: Vec<usize>,
    /// Those starts, in that order.
    starts: Vec<usize>,
    /// A max tree over `by_start` of each layer's last byte plus one,
    /// leaves at `width`.
    ends: Vec<usize>,
    width: usize,
}

/// A layer an edit reached, moved to `at` entries of the log, with the
/// bytes it covers now.
#[derive(Debug, Clone)]
struct Moved {
    slot: usize,
    layer: Arc<Layer>,
    at: usize,
    bounds: (usize, usize),
}

/// The cells of `CHUNK` slots.
type Chunk = Box<[OnceLock<Arc<Layer>>]>;

/// Layers brought up to `at` entries of the log, one cell per slot.
#[derive(Debug, Default)]
struct Cells {
    at: usize,
    chunks: Box<[OnceLock<Chunk>]>,
    used: AtomicBool,
}

impl Cells {
    fn new(at: usize, count: usize) -> Self {
        Self {
            at,
            chunks: (0..count.div_ceil(CHUNK))
                .map(|_| OnceLock::new())
                .collect(),
            used: AtomicBool::new(false),
        }
    }

    fn cell(&self, slot: usize) -> &OnceLock<Arc<Layer>> {
        let chunk =
            self.chunks[slot / CHUNK].get_or_init(|| (0..CHUNK).map(|_| OnceLock::new()).collect());
        &chunk[slot % CHUNK]
    }

    fn peek(&self, slot: usize) -> Option<&Arc<Layer>> {
        self.chunks
            .get(slot / CHUNK)?
            .get()?
            .get(slot % CHUNK)?
            .get()
    }

    #[cfg(test)]
    fn filled(&self) -> usize {
        self.chunks
            .iter()
            .filter_map(OnceLock::get)
            .flat_map(|chunk| chunk.iter())
            .filter(|cell| cell.get().is_some())
            .count()
    }
}

/// The first byte of a layer's ranges and the last byte any edit can
/// change it below: an edit starting past it leaves the layer alone
/// (`Layer::moves`), one ending at or before the first only shifts its
/// ranges.
fn bounds(layer: &Layer) -> (usize, usize) {
    let extent = layer.extent();
    (
        extent.start,
        extent.end.max(layer.tree.root_node().end_byte()),
    )
}

/// Where `edit` takes a byte, a byte inside the replaced ones going to
/// its start.
const fn moved_byte(edit: &InputEdit, byte: usize) -> usize {
    if byte >= edit.old_end_byte {
        byte - edit.old_end_byte + edit.new_end_byte
    } else if byte > edit.start_byte {
        edit.start_byte
    } else {
        byte
    }
}

/// The least byte `moved_byte` takes to `byte` or past it.
const fn unmoved_byte(edit: &InputEdit, byte: usize) -> usize {
    if byte <= edit.start_byte {
        byte
    } else if byte <= edit.new_end_byte {
        edit.old_end_byte
    } else {
        byte - edit.new_end_byte + edit.old_end_byte
    }
}

impl Base {
    fn new(layers: Vec<Arc<Layer>>) -> Self {
        let bounds: Vec<(usize, usize)> = layers.iter().map(|layer| bounds(layer)).collect();
        let mut by_start: Vec<usize> = (0..layers.len()).collect();
        by_start.sort_by_key(|&slot| bounds[slot].0);
        let starts = by_start.iter().map(|&slot| bounds[slot].0).collect();
        let width = layers.len().next_power_of_two();
        let mut ends = vec![0; 2 * width];
        for (at, &slot) in by_start.iter().enumerate() {
            ends[width + at] = bounds[slot].1.saturating_add(1);
        }
        for node in (1..width).rev() {
            ends[node] = ends[2 * node].max(ends[2 * node + 1]);
        }
        Self {
            layers,
            by_start,
            starts,
            ends,
            width,
        }
    }

    /// The slots whose first byte is below `below` and whose last one
    /// is at `reach` or past it.
    fn over(&self, below: usize, reach: usize, out: &mut Vec<usize>) {
        let count = self.starts.partition_point(|&start| start < below);
        let mut stack = vec![(1, 0, self.width)];
        while let Some((node, from, to)) = stack.pop() {
            if from >= count || self.ends[node] <= reach {
                continue;
            }
            if node >= self.width {
                out.push(self.by_start[node - self.width]);
                continue;
            }
            let middle = from.midpoint(to);
            stack.push((2 * node + 1, middle, to));
            stack.push((2 * node, from, middle));
        }
    }
}

impl Inner {
    fn new(layers: Vec<Arc<Layer>>) -> Self {
        let count = layers.len();
        Self {
            base: Arc::new(Base::new(layers)),
            pending: Arc::default(),
            cells: Arc::new(Cells::new(0, count)),
            prev: None,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.base.layers.len()
    }

    /// The layer in `slot` as parsed, not brought up: for what no edit
    /// changes.
    pub(crate) fn parsed(&self, slot: usize) -> &Layer {
        &self.base.layers[slot]
    }

    fn moved_at(&self, slot: usize) -> Option<&Moved> {
        self.pending
            .moved
            .binary_search_by_key(&slot, |moved| moved.slot)
            .ok()
            .map(|at| &self.pending.moved[at])
    }

    /// The layer in `slot`, brought up to every edit.
    pub(crate) fn get(&self, slot: usize) -> &Arc<Layer> {
        let moved = self.moved_at(slot);
        let at = self.pending.log.len();
        match moved {
            Some(moved) if moved.at == at => &moved.layer,
            None if at == 0 => &self.base.layers[slot],
            _ => self.cells.cell(slot).get_or_init(|| {
                self.cells.used.store(true, Ordering::Relaxed);
                self.replay(slot, at)
            }),
        }
    }

    /// Every layer brought up, shallow ones first.
    pub(crate) fn settled(&self) -> Vec<Arc<Layer>> {
        (0..self.len())
            .map(|slot| Arc::clone(self.get(slot)))
            .collect()
    }

    /// The layer in `slot` moved to `upto` entries of the log, from the
    /// latest copy of it at or before them.
    fn replay(&self, slot: usize, upto: usize) -> Arc<Layer> {
        let mut from = (&self.base.layers[slot], 0);
        if let Some(moved) = self.moved_at(slot)
            && moved.at <= upto
        {
            from = (&moved.layer, moved.at);
        }
        for cells in std::iter::once(&self.cells).chain(&self.prev) {
            if cells.at <= upto
                && cells.at > from.1
                && let Some(layer) = cells.peek(slot)
            {
                from = (layer, cells.at);
            }
        }
        let (layer, at) = from;
        if at == upto {
            return Arc::clone(layer);
        }
        let mut layer = Layer::clone(layer);
        for edit in &self.pending.log[at..upto] {
            if layer.moves(edit) {
                layer.edit(edit);
            }
        }
        Arc::new(layer)
    }

    /// The slots, in order, of the layers whose first byte is below
    /// `below` and whose last one any edit could change is at `reach` or
    /// past it, now: every layer one of whose ranges reaches past
    /// `reach` and starts below `below`, maybe a few more.
    pub(crate) fn over(&self, below: usize, reach: usize) -> Vec<usize> {
        let (mut old_below, mut old_reach) = (below, reach);
        for edit in self.pending.log.iter().rev() {
            old_below = unmoved_byte(edit, old_below);
            old_reach = unmoved_byte(edit, old_reach);
        }
        let mut found = Vec::new();
        self.base.over(old_below, old_reach, &mut found);
        if !self.pending.moved.is_empty() {
            found.retain(|&slot| self.moved_at(slot).is_none());
            found.extend(
                self.pending
                    .moved
                    .iter()
                    .filter(|moved| moved.bounds.0 < below && moved.bounds.1 >= reach)
                    .map(|moved| moved.slot),
            );
        }
        found.sort_unstable();
        found
    }

    fn edit(&mut self, edits: &[InputEdit]) {
        for edit in edits {
            let at = self.pending.log.len();
            let reached: Vec<Moved> = self
                .over(edit.old_end_byte, edit.start_byte)
                .into_iter()
                .map(|slot| {
                    let mut layer = Arc::unwrap_or_clone(self.replay(slot, at));
                    if layer.moves(edit) {
                        layer.edit(edit);
                    }
                    Moved {
                        slot,
                        bounds: bounds(&layer),
                        layer: Arc::new(layer),
                        at: at + 1,
                    }
                })
                .collect();
            let pending = Arc::make_mut(&mut self.pending);
            let moved = &mut pending.moved;
            for entry in moved.iter_mut() {
                if entry.bounds.0 >= edit.old_end_byte {
                    entry.bounds = (
                        moved_byte(edit, entry.bounds.0),
                        moved_byte(edit, entry.bounds.1),
                    );
                }
            }
            for entry in reached {
                match moved.binary_search_by_key(&entry.slot, |moved| moved.slot) {
                    Ok(at) => moved[at] = entry,
                    Err(at) => moved.insert(at, entry),
                }
            }
            pending.log.push(*edit);
        }
        let cells = Arc::new(Cells::new(self.pending.log.len(), self.len()));
        let old = std::mem::replace(&mut self.cells, cells);
        if old.used.load(Ordering::Relaxed) {
            self.prev = Some(old);
        }
    }

    /// How many layers were brought up or moved since the parse.
    #[cfg(test)]
    pub(crate) fn touched(&self) -> usize {
        self.pending.moved.len() + self.cells.filled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(start: usize, old_end: usize, new_end: usize) -> InputEdit {
        let zero = tree_sitter::Point::new(0, 0);
        InputEdit {
            start_byte: start,
            old_end_byte: old_end,
            new_end_byte: new_end,
            start_position: zero,
            old_end_position: zero,
            new_end_position: zero,
        }
    }

    #[test]
    fn unmoved_byte_is_the_least_byte_moved_to_or_past() {
        for edit in [
            edit(5, 5, 8),
            edit(5, 9, 5),
            edit(5, 9, 7),
            edit(5, 7, 12),
            edit(0, 0, 3),
        ] {
            for byte in 0..20 {
                let least = (0..40).find(|&x| moved_byte(&edit, x) >= byte);
                assert_eq!(Some(unmoved_byte(&edit, byte)), least, "{edit:?} {byte}");
            }
        }
    }
}

//! Bench-only stand-ins for the candidates of changes 098 and 164;
//! none of this is product code.

pub(crate) mod fill;

use std::ops;
use std::sync::Arc;

use glyph_core::{Assoc, ChangeSet, Operation, Range};
use glyph_syntax::Span;

/// `hits` after `changes` as the editor maps them now: those an edit
/// deleted from or inserted into dropped, the others moved.
pub(crate) fn map_now(ranges: &[Range], changes: &ChangeSet) -> Vec<Range> {
    let touched = touched(changes);
    let mut next = 0;
    let kept: Vec<Range> = ranges
        .iter()
        .filter(|hit| {
            while touched.get(next).is_some_and(|&(_, end)| end <= hit.from()) {
                next += 1;
            }
            touched
                .get(next)
                .is_none_or(|&(start, _)| start >= hit.to())
        })
        .copied()
        .collect();
    let mut positions: Vec<(usize, Assoc)> = kept
        .iter()
        .flat_map(|hit| [(hit.from(), Assoc::After), (hit.to(), Assoc::Before)])
        .collect();
    changes.map_positions(&mut positions);
    positions
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[(from, _), (to, _)]| Range::new(*from, *to))
        .collect()
}

fn touched(changes: &ChangeSet) -> Vec<(usize, usize)> {
    let mut touched = Vec::new();
    let mut pos = 0;
    for op in changes.ops() {
        match op {
            Operation::Retain(n) => pos += n,
            Operation::Delete(n) => {
                touched.push((pos, pos + n));
                pos += n;
            }
            Operation::Insert(_) => touched.push((pos, pos)),
        }
    }
    touched
}

/// The chars before and after the one changed region of `changes` and
/// how far the text after it moves; `None` for several regions.
fn one_region(changes: &ChangeSet) -> Option<(usize, usize, isize)> {
    let mut pos = 0;
    let mut start = None;
    let mut end = 0;
    let mut delta = 0isize;
    let mut closed = false;
    for op in changes.ops() {
        match op {
            Operation::Retain(n) => {
                if start.is_some() {
                    closed = true;
                }
                pos += n;
            }
            Operation::Delete(_) | Operation::Insert(_) if closed => return None,
            Operation::Delete(n) => {
                start.get_or_insert(pos);
                pos += n;
                end = pos;
                delta -= n.cast_signed();
            }
            Operation::Insert(text) => {
                start.get_or_insert(pos);
                end = end.max(pos);
                delta += text.chars().count().cast_signed();
            }
        }
    }
    start.map(|start| (start, end, delta))
}

/// Hits in chunks so a map shares the chunks before the edit.
#[derive(Debug, Clone)]
pub(crate) struct Chunked {
    chunks: Vec<Arc<[Range]>>,
}

pub(crate) const CHUNK: usize = 1024;

impl Chunked {
    pub(crate) fn new(ranges: &[Range]) -> Self {
        Self {
            chunks: ranges.chunks(CHUNK).map(Arc::from).collect(),
        }
    }

    pub(crate) fn ranges(&self) -> Vec<Range> {
        self.chunks
            .iter()
            .flat_map(|chunk| chunk.iter())
            .copied()
            .collect()
    }

    /// Chunks wholly before the edit shared, the chunk with it mapped,
    /// the chunks after it shifted when the edit is one region.
    pub(crate) fn map(&self, changes: &ChangeSet) -> Self {
        let Some((start, end, delta)) = one_region(changes) else {
            return Self::new(&map_now(&self.ranges(), changes));
        };
        let mut chunks = Vec::with_capacity(self.chunks.len());
        for chunk in &self.chunks {
            let (Some(first), Some(last)) = (chunk.first(), chunk.last()) else {
                continue;
            };
            if last.to() <= start && last.from() < start {
                chunks.push(Arc::clone(chunk));
            } else if first.from() >= end && first.from() > start {
                chunks.push(
                    chunk
                        .iter()
                        .map(|hit| {
                            Range::new(
                                hit.from().saturating_add_signed(delta),
                                hit.to().saturating_add_signed(delta),
                            )
                        })
                        .collect(),
                );
            } else {
                let mapped = map_now(chunk, changes);
                if !mapped.is_empty() {
                    chunks.push(mapped.into());
                }
            }
        }
        Self { chunks }
    }
}

/// The hits overlapping `chars` mapped; the rest wait for the worker.
pub(crate) fn map_window(
    ranges: &[Range],
    chars: ops::Range<usize>,
    changes: &ChangeSet,
) -> Vec<Range> {
    map_now(overlapping(ranges, chars), changes)
}

pub(crate) fn overlapping(ranges: &[Range], chars: ops::Range<usize>) -> &[Range] {
    let start = ranges.partition_point(|hit| hit.to() <= chars.start);
    let end = ranges.partition_point(|hit| hit.from() < chars.end);
    &ranges[start..end.max(start)]
}

/// The hits of the last search and the edits since, applied on read.
#[derive(Debug, Clone)]
pub(crate) struct Pending {
    base: Arc<[Range]>,
    edits: Vec<ChangeSet>,
}

impl Pending {
    pub(crate) fn new(ranges: &[Range]) -> Self {
        Self {
            base: ranges.into(),
            edits: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, changes: &ChangeSet) {
        self.edits.push(changes.clone());
    }

    /// The hits overlapping `chars` of the current text: the window
    /// taken back through the edits, widened over what they replaced,
    /// then the base hits in it mapped forward.
    pub(crate) fn overlapping(&self, chars: ops::Range<usize>) -> Vec<Range> {
        let (mut from, mut to) = (chars.start, chars.end);
        for changes in self.edits.iter().rev() {
            from = back(changes, from, true);
            to = back(changes, to, false);
        }
        let mut hits = overlapping(&self.base, from..to).to_vec();
        for changes in &self.edits {
            hits = map_now(&hits, changes);
        }
        let start = hits.partition_point(|hit| hit.to() <= chars.start);
        let end = hits.partition_point(|hit| hit.from() < chars.end);
        hits.truncate(end.max(start));
        hits.drain(..start);
        hits
    }
}

/// The position before `changes` that `pos` after them came from; a
/// position in replaced text goes to the start of what it replaced, or
/// the end when `!start`.
fn back(changes: &ChangeSet, pos: usize, start: bool) -> usize {
    let (mut old, mut new) = (0usize, 0usize);
    let mut ops = changes.ops().peekable();
    while let Some(op) = ops.next() {
        match op {
            Operation::Retain(n) => {
                if pos < new + n {
                    return old + (pos - new);
                }
                old += n;
                new += n;
            }
            Operation::Insert(text) => {
                let chars = text.chars().count();
                let mut deleted = 0;
                if let Some(&Operation::Delete(n)) = ops.peek() {
                    deleted = n;
                    ops.next();
                }
                if pos <= new + chars {
                    return if start { old } else { old + deleted };
                }
                old += deleted;
                new += chars;
            }
            Operation::Delete(n) => {
                if pos == new && !start {
                    return old + n;
                }
                old += n;
            }
        }
    }
    old + pos.saturating_sub(new)
}

/// Spans moved through one edit as a worker-side query would leave the
/// shown ones until its answer: the span an insert lands in grows, the
/// ones after it move. Bytes, as spans are.
pub(crate) fn shift_spans(spans: &[Span], at: usize, inserted: usize) -> Vec<Span> {
    spans
        .iter()
        .map(|span| {
            let mut bytes = span.bytes.clone();
            if bytes.start > at {
                bytes.start += inserted;
            }
            if bytes.end >= at {
                bytes.end += inserted;
            }
            Span {
                bytes,
                highlight: span.highlight,
            }
        })
        .collect()
}

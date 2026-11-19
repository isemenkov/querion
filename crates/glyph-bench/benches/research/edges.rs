//! Bench-only stand-ins for the candidates of change 163: a document's
//! code block edges kept across edits instead of dropped on each one;
//! none of this is product code. The block scans and the chunk sums are
//! copies of `glyph-editor`'s `code_block.rs`, held to it by
//! `tests/edges.rs`.

use std::ops::{Range, RangeInclusive};

use glyph_core::{Edit, Rope, RopeSlice};
use glyph_syntax::Syntax;

pub(crate) const EDGE_CHUNK: usize = 64;
const EDGE_CHUNKS_KEPT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Candidate {
    /// (a) Every chunk dropped on an edit or a new tree.
    Now,
    /// (b) Chunks mapped through the edit, the ones it may change
    /// dropped; with a tree, the ones the new tree changes dropped again.
    Mapped,
    /// (c) As (b), each line's indent and closing kept for the scan.
    Indents,
    /// (d) As (b), but the chunk the edit lands in kept shifted, stale,
    /// until the new tree.
    TreeKept,
}

/// A document as the edges read it.
#[derive(Debug, Clone)]
pub(crate) struct Doc {
    pub(crate) text: Rope,
    pub(crate) syntax: Option<Syntax>,
    pub(crate) tab_width: usize,
}

impl Doc {
    fn by_tree(&self) -> bool {
        self.syntax
            .as_ref()
            .is_some_and(|syntax| syntax.grammar().has_blocks())
    }
}

/// The lines one edit replaced: `start..=old_end` before it,
/// `start..=new_end` after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lines {
    pub(crate) start: usize,
    pub(crate) old_end: usize,
    pub(crate) new_end: usize,
}

impl Lines {
    #[must_use]
    pub(crate) fn of(edit: &Edit, before: &Rope) -> Self {
        let start = before.char_to_line(edit.from);
        let old_end = before.char_to_line(edit.to);
        let added = edit
            .text
            .as_deref()
            .map_or(0, |text| text.matches('\n').count());
        Self {
            start,
            old_end,
            new_end: start + added,
        }
    }

    const fn delta(self) -> isize {
        self.new_end.cast_signed() - self.old_end.cast_signed()
    }

    const fn shift(self, line: usize) -> usize {
        line.saturating_add_signed(self.delta())
    }

    /// `line` before the edit after it, a line in the edit kept in it.
    fn squeeze(self, line: usize) -> usize {
        if line > self.old_end {
            self.shift(line)
        } else if line >= self.start {
            line.min(self.new_end)
        } else {
            line
        }
    }
}

/// What the indentation scan reads of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sig {
    indent: Option<usize>,
    closes: bool,
}

const UNKNOWN: u32 = u32::MAX;
const BLANK: u32 = u32::MAX - 1;

impl Sig {
    fn of(text: RopeSlice<'_>, line: usize, tab_width: usize) -> Self {
        let indent = indent_width(text, line, tab_width);
        Self {
            indent,
            closes: indent.is_some() && closes(text, line),
        }
    }

    fn packed(self) -> u32 {
        self.indent.map_or(BLANK, |indent| {
            u32::try_from(indent << 1).unwrap_or(BLANK - 1) | u32::from(self.closes)
        })
    }

    fn unpacked(packed: u32) -> Self {
        if packed == BLANK {
            return Self {
                indent: None,
                closes: false,
            };
        }
        Self {
            indent: Some((packed >> 1) as usize),
            closes: packed & 1 == 1,
        }
    }
}

/// Reads lines for the indentation scan: from the text, or from the
/// kept signatures, measuring the unknown ones.
struct Reader<'a> {
    text: RopeSlice<'a>,
    tab_width: usize,
    sigs: Option<&'a mut Vec<u32>>,
}

impl Reader<'_> {
    fn sig(&mut self, line: usize) -> Sig {
        let Some(sigs) = self.sigs.as_deref_mut() else {
            return Sig::of(self.text, line, self.tab_width);
        };
        match sigs.get(line) {
            Some(&packed) if packed != UNKNOWN => Sig::unpacked(packed),
            _ => {
                let sig = Sig::of(self.text, line, self.tab_width);
                if let Some(slot) = sigs.get_mut(line) {
                    *slot = sig.packed();
                }
                sig
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Chunk {
    lines: Range<usize>,
    ranges: Vec<RangeInclusive<usize>>,
    starts: Vec<usize>,
    ends: Vec<usize>,
    siblings: Vec<usize>,
    stale: bool,
}

impl Chunk {
    fn new(lines: Range<usize>, mut ranges: Vec<RangeInclusive<usize>>) -> Self {
        ranges.sort_unstable_by(|a, b| a.start().cmp(b.start()).then(b.end().cmp(a.end())));
        ranges.dedup();
        let depths = depths(&ranges);
        let mut opening: Vec<(usize, usize)> = ranges
            .iter()
            .zip(&depths)
            .map(|(lines, &depth)| (*lines.start(), depth))
            .collect();
        opening.sort_unstable();
        let starts: Vec<usize> = opening.iter().map(|&(line, _)| line).collect();
        let outermost = |line: usize| {
            let at = opening.partition_point(|&(start, _)| start < line);
            opening
                .get(at)
                .filter(|&&(start, _)| start == line)
                .map(|&(_, depth)| depth)
        };
        let mut closing: Vec<(usize, usize)> = ranges
            .iter()
            .zip(&depths)
            .filter_map(|(lines, &depth)| {
                drawn_end(lines, depth, outermost(*lines.end())).map(|end| (end, depth))
            })
            .collect();
        closing.sort_unstable();
        let ends: Vec<usize> = closing.iter().map(|&(line, _)| line).collect();
        let siblings: Vec<usize> = closing
            .chunk_by(|a, b| a.0 == b.0)
            .filter_map(|run| {
                let (end, depth) = run[0];
                (outermost(end + 1) == Some(depth)).then_some(end + 1)
            })
            .collect();
        Self {
            lines,
            ranges,
            starts,
            ends,
            siblings,
            stale: false,
        }
    }

    fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.ranges.capacity() * size_of::<RangeInclusive<usize>>()
            + (self.starts.capacity() + self.ends.capacity() + self.siblings.capacity())
                * size_of::<usize>()
    }

    /// Whether `lines` meet the lines the chunk read: its own and the
    /// one above.
    fn overlaps(&self, lines: &RangeInclusive<usize>) -> bool {
        self.lines.start.saturating_sub(1) <= *lines.end() && *lines.start() < self.lines.end
    }
}

/// A block of a frame: lines, depth and indent, as `CodeBlock`.
pub(crate) type Block = (RangeInclusive<usize>, usize, usize);

/// One document's block edges as a candidate keeps them.
#[derive(Debug, Clone)]
pub(crate) struct Edges {
    candidate: Candidate,
    /// Oldest first, apart.
    chunks: Vec<Chunk>,
    /// Each line's packed `Sig`, for `Indents` without a tree.
    sigs: Vec<u32>,
}

impl Edges {
    #[must_use]
    pub(crate) const fn new(candidate: Candidate) -> Self {
        Self {
            candidate,
            chunks: Vec::new(),
            sigs: Vec::new(),
        }
    }

    fn keeps_sigs(&self, doc: &Doc) -> bool {
        self.candidate == Candidate::Indents && !doc.by_tree()
    }

    fn reader<'a>(&'a mut self, doc: &'a Doc) -> Reader<'a> {
        let keeps = self.keeps_sigs(doc);
        if keeps && self.sigs.is_empty() {
            self.sigs = vec![UNKNOWN; doc.text.len_lines()];
        }
        Reader {
            text: doc.text.slice(..),
            tab_width: doc.tab_width,
            sigs: keeps.then_some(&mut self.sigs),
        }
    }

    /// The blocks whose last drawn line is the one before `line`, those
    /// whose first line is `line`, and whether the outermost of each
    /// are siblings, as `BlockEdges::at`.
    pub(crate) fn at(&mut self, doc: &Doc, line: usize) -> (usize, bool, usize) {
        let count = |sorted: &[usize], at: usize| {
            sorted.partition_point(|&n| n <= at) - sorted.partition_point(|&n| n < at)
        };
        let found = self.chunk(doc, line);
        let chunk = &self.chunks[found];
        let ends = line
            .checked_sub(1)
            .map_or(0, |above| count(&chunk.ends, above));
        let siblings = chunk.siblings.binary_search(&line).is_ok();
        (ends, siblings, count(&chunk.starts, line))
    }

    /// The blocks a frame over `lines` tints, as `Editor::code_blocks`:
    /// from the chunks with a tree, from a scan of the window without.
    pub(crate) fn blocks(&mut self, doc: &Doc, lines: Range<usize>) -> Vec<Block> {
        let ranges = if doc.by_tree() {
            self.ranges(doc, lines)
        } else {
            block_lines(doc, &mut self.reader(doc), lines)
        };
        levels(ranges, &mut self.reader(doc))
    }

    fn ranges(&mut self, doc: &Doc, lines: Range<usize>) -> Vec<RangeInclusive<usize>> {
        let end = lines.end.min(doc.text.len_lines());
        let mut out: Vec<RangeInclusive<usize>> = Vec::new();
        let mut line = lines.start;
        while line < end {
            let found = self.chunk(doc, line);
            let chunk = &self.chunks[found];
            out.extend(
                chunk
                    .ranges
                    .iter()
                    .filter(|range| *range.start() < end && *range.end() >= lines.start)
                    .cloned(),
            );
            line = chunk.lines.end;
        }
        out.sort_unstable_by(|a, b| a.start().cmp(b.start()).then(b.end().cmp(a.end())));
        out.dedup();
        out
    }

    /// The chunk holding `line`, built over the lines between its
    /// neighbours when missing.
    fn chunk(&mut self, doc: &Doc, line: usize) -> usize {
        if let Some(found) = self
            .chunks
            .iter()
            .position(|chunk| chunk.lines.contains(&line))
        {
            return found;
        }
        let grid = line - line % EDGE_CHUNK;
        let start = self
            .chunks
            .iter()
            .map(|chunk| chunk.lines.end)
            .filter(|&end| end <= line)
            .max()
            .map_or(grid, |end| end.max(grid));
        let end = self
            .chunks
            .iter()
            .map(|chunk| chunk.lines.start)
            .filter(|&start| start > line)
            .min()
            .map_or(grid + EDGE_CHUNK, |start| start.min(grid + EDGE_CHUNK));
        if self.chunks.len() >= EDGE_CHUNKS_KEPT {
            self.chunks.remove(0);
        }
        let window = start.saturating_sub(1)..end;
        let ranges = block_lines(doc, &mut self.reader(doc), window);
        self.chunks.push(Chunk::new(start..end, ranges));
        self.chunks.len() - 1
    }

    /// Follows one edit: `before` is the text it was made to, `doc` the
    /// document after it with its tree edited.
    pub(crate) fn edited(&mut self, before: &Rope, doc: &Doc, lines: Lines) {
        if self.keeps_sigs(doc) && !self.sigs.is_empty() {
            let after = doc.text.slice(..);
            let new: Vec<u32> = (lines.start..=lines.new_end)
                .map(|line| Sig::of(after, line, doc.tab_width).packed())
                .collect();
            let keep = self.edit_by_indent(before, doc, lines);
            self.sigs.splice(lines.start..=lines.old_end, new);
            if !keep {
                self.chunks.clear();
            }
            return;
        }
        match self.candidate {
            Candidate::Now => self.chunks.clear(),
            Candidate::TreeKept if !doc.by_tree() => self.chunks.clear(),
            _ if doc.by_tree() => self.edit_by_tree(lines),
            _ => {
                if !self.edit_by_indent(before, doc, lines) {
                    self.chunks.clear();
                }
            }
        }
    }

    /// Chunks the edit's lines hold dropped, or kept shifted and stale
    /// for `TreeKept`; ranges past it moved, ranges around it grown.
    fn edit_by_tree(&mut self, lines: Lines) {
        let edited = lines.start..=lines.old_end;
        let keep_stale = self.candidate == Candidate::TreeKept
            && self
                .chunks
                .iter()
                .filter(|chunk| chunk.overlaps(&edited))
                .count()
                <= 1;
        let delta = lines.delta();
        let chunks = std::mem::take(&mut self.chunks);
        for mut chunk in chunks {
            let mut stale = chunk.stale || chunk.overlaps(&edited);
            stale |= chunk
                .ranges
                .iter()
                .any(|range| edited.contains(range.start()) || edited.contains(range.end()));
            if stale && !keep_stale {
                continue;
            }
            let moved = delta != 0 || stale;
            let at = if chunk.lines.start > lines.old_end {
                lines.shift(chunk.lines.start)..lines.shift(chunk.lines.end)
            } else if chunk.lines.end > lines.old_end + 1 {
                chunk.lines.start..lines.shift(chunk.lines.end)
            } else {
                chunk.lines.start..chunk.lines.end.min(lines.new_end + 1)
            };
            if at.is_empty() {
                continue;
            }
            chunk.lines = at;
            if moved {
                let ranges = chunk
                    .ranges
                    .iter()
                    .map(|range| lines.squeeze(*range.start())..=lines.squeeze(*range.end()))
                    .collect();
                chunk = Chunk::new(chunk.lines, ranges);
            }
            chunk.stale = stale;
            self.chunks.push(chunk);
        }
    }

    /// Chunks mapped through an edit to a document blocked by
    /// indentation; false when the edit may change blocks no chunk
    /// shows it touching, and every chunk must go.
    fn edit_by_indent(&mut self, before: &Rope, doc: &Doc, lines: Lines) -> bool {
        let tab_width = doc.tab_width;
        let old_text = before.slice(..);
        let new_text = doc.text.slice(..);
        let old_sig = |line: usize| match self.sigs.get(line) {
            Some(&packed) if packed != UNKNOWN => Sig::unpacked(packed),
            _ => Sig::of(old_text, line, tab_width),
        };
        let old: Vec<Sig> = (lines.start..=lines.old_end).map(old_sig).collect();
        let new: Vec<Sig> = (lines.start..=lines.new_end)
            .map(|line| Sig::of(new_text, line, tab_width))
            .collect();
        if old == new {
            return true;
        }
        let low = (0..lines.start)
            .rev()
            .find(|&line| old_sig(line).indent.is_some())
            .unwrap_or(0);
        let high = (lines.old_end + 1..before.len_lines())
            .find(|&line| old_sig(line).indent.is_some())
            .unwrap_or(before.len_lines());
        let after = (high < before.len_lines())
            .then(|| old_sig(high).indent)
            .flatten();
        let least = |sigs: &[Sig]| sigs.iter().filter_map(|sig| sig.indent).min();
        let (old_least, new_least) = (least(&old), least(&new));
        if after.is_some_and(|after| {
            old_least.is_some_and(|least| least < after)
                || new_least.is_some_and(|least| least < after)
        }) {
            return false;
        }
        let Some(floor) = [old_least, new_least, after].into_iter().flatten().min() else {
            return false;
        };
        let edited = lines.start..=lines.old_end;
        let delta = lines.delta();
        let chunks = std::mem::take(&mut self.chunks);
        'chunks: for chunk in chunks {
            if chunk.overlaps(&edited) {
                continue;
            }
            let mut ranges = Vec::with_capacity(chunk.ranges.len());
            for range in &chunk.ranges {
                let (start, end) = (*range.start(), *range.end());
                if end < low {
                    ranges.push(range.clone());
                } else if start > high {
                    ranges.push(lines.shift(start)..=lines.shift(end));
                } else if start < low
                    && end > high
                    && old_sig(start).indent.is_some_and(|indent| indent < floor)
                {
                    ranges.push(start..=lines.shift(end));
                } else {
                    continue 'chunks;
                }
            }
            let at = if chunk.lines.start > lines.old_end {
                lines.shift(chunk.lines.start)..lines.shift(chunk.lines.end)
            } else {
                chunk.lines.clone()
            };
            self.chunks.push(if delta == 0 {
                Chunk { lines: at, ..chunk }
            } else {
                Chunk::new(at, ranges)
            });
        }
        true
    }

    /// Follows a new tree, `changed` its byte ranges in `doc`'s text:
    /// the chunks it changed dropped. Tree-sitter's changed ranges can
    /// leave out a block whose end moved, so the blocks around each
    /// changed range are compared too, old against new, and the ends of
    /// the ones that differ count as changed.
    pub(crate) fn reparsed(&mut self, doc: &Doc, changed: &[Range<usize>]) {
        if self.candidate == Candidate::Now {
            self.chunks.clear();
            return;
        }
        let text = &doc.text;
        let changed: Vec<RangeInclusive<usize>> = changed
            .iter()
            .map(|bytes| {
                let end = bytes.end.min(text.len_bytes());
                text.byte_to_line(bytes.start)
                    ..=text.byte_to_line(end.saturating_sub(1).max(bytes.start))
            })
            .collect();
        let mut dirty = changed.clone();
        for lines in &changed {
            let mut new = block_lines(doc, &mut self.reader(doc), *lines.start()..lines.end() + 1);
            new.sort_unstable_by(|a, b| a.start().cmp(b.start()).then(b.end().cmp(a.end())));
            new.dedup();
            let mut old: Vec<RangeInclusive<usize>> = self
                .chunks
                .iter()
                .flat_map(|chunk| chunk.ranges.iter())
                .filter(|range| range.start() <= lines.end() && range.end() >= lines.start())
                .cloned()
                .collect();
            old.sort_unstable_by(|a, b| a.start().cmp(b.start()).then(b.end().cmp(a.end())));
            old.dedup();
            for range in old
                .iter()
                .filter(|range| !new.contains(range))
                .chain(new.iter().filter(|range| !old.contains(range)))
            {
                dirty.push(*range.start()..=*range.start());
                dirty.push(*range.end()..=*range.end());
            }
        }
        self.chunks.retain(|chunk| {
            !chunk.stale
                && dirty.iter().all(|lines| {
                    !chunk.overlaps(lines)
                        && !chunk.ranges.iter().any(|range| {
                            lines.contains(range.start()) || lines.contains(range.end())
                        })
                })
        });
    }

    /// Bytes the chunks and kept signatures take.
    #[must_use]
    pub(crate) fn bytes(&self) -> usize {
        self.chunks.iter().map(Chunk::bytes).sum::<usize>()
            + self.sigs.capacity() * size_of::<u32>()
    }
}

fn block_lines(
    doc: &Doc,
    reader: &mut Reader<'_>,
    window: Range<usize>,
) -> Vec<RangeInclusive<usize>> {
    let text = &doc.text;
    let end = window.end.min(text.len_lines());
    let window = window.start.min(end)..end;
    match &doc.syntax {
        Some(syntax) if syntax.grammar().has_blocks() => {
            if syntax.tree().is_none() {
                return Vec::new();
            }
            let bytes = text.line_to_byte(window.start)..text.line_to_byte(window.end);
            let mut lines: Vec<RangeInclusive<usize>> =
                glyph_syntax::code_blocks(syntax, text, bytes)
                    .into_iter()
                    .map(|range| text.byte_to_line(range.start)..=text.byte_to_line(range.end - 1))
                    .collect();
            lines.dedup();
            lines
        }
        _ => indent_blocks(reader, window),
    }
}

fn drawn_end(
    lines: &RangeInclusive<usize>,
    depth: usize,
    starting: Option<usize>,
) -> Option<usize> {
    match starting {
        _ if lines.start() == lines.end() => Some(*lines.end()),
        Some(other) if other <= depth => Some(lines.end() - 1),
        Some(_) => None,
        None => Some(*lines.end()),
    }
}

fn depths(ranges: &[RangeInclusive<usize>]) -> Vec<usize> {
    let mut open: Vec<&RangeInclusive<usize>> = Vec::new();
    ranges
        .iter()
        .map(|lines| {
            while open
                .last()
                .is_some_and(|outer| outer.end() < lines.end() || outer.start() > lines.start())
            {
                open.pop();
            }
            open.push(lines);
            open.len()
        })
        .collect()
}

fn levels(mut ranges: Vec<RangeInclusive<usize>>, reader: &mut Reader<'_>) -> Vec<Block> {
    ranges.sort_unstable_by(|a, b| a.start().cmp(b.start()).then(b.end().cmp(a.end())));
    ranges.dedup();
    let depths = depths(&ranges);
    ranges
        .into_iter()
        .zip(depths)
        .map(|(lines, depth)| {
            let indent = if *lines.start() < reader.text.len_lines() {
                reader.sig(*lines.start()).indent.unwrap_or(0)
            } else {
                0
            };
            (lines, depth, indent)
        })
        .collect()
}

fn indent_width(text: RopeSlice<'_>, line: usize, tab_width: usize) -> Option<usize> {
    if line >= text.len_lines() {
        return None;
    }
    let tab_width = tab_width.max(1);
    let mut width = 0;
    for c in text.line(line).chars() {
        match c {
            ' ' => width += 1,
            '\t' => width = (width / tab_width + 1) * tab_width,
            '\n' | '\r' => return None,
            _ => return Some(width),
        }
    }
    None
}

fn closes(text: RopeSlice<'_>, line: usize) -> bool {
    let mut chars = text
        .line(line)
        .chars()
        .skip_while(|&c| matches!(c, ' ' | '\t'));
    match chars.next() {
        Some('}' | ')' | ']') => true,
        Some('e') => {
            chars.next() == Some('n')
                && chars.next() == Some('d')
                && chars
                    .next()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        }
        _ => false,
    }
}

struct Open {
    line: usize,
    indent: usize,
}

fn indent_blocks(reader: &mut Reader<'_>, window: Range<usize>) -> Vec<RangeInclusive<usize>> {
    let len = reader.text.len_lines();
    if window.start >= len {
        return Vec::new();
    }
    let start = (0..=window.start)
        .rev()
        .find(|&at| {
            let sig = reader.sig(at);
            sig.indent == Some(0) && !sig.closes
        })
        .unwrap_or(0);
    let mut blocks = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    let mut previous = start;
    let emit = |block: Open, last: usize, blocks: &mut Vec<RangeInclusive<usize>>| {
        if last > block.line && last >= window.start {
            blocks.push(block.line..=last);
        }
    };
    let mut line = start;
    while line < len {
        let sig = reader.sig(line);
        let Some(indent) = sig.indent else {
            line += 1;
            continue;
        };
        while open.last().is_some_and(|top| top.indent > indent) {
            if let Some(top) = open.pop() {
                emit(top, previous, &mut blocks);
            }
        }
        if open.last().is_some_and(|top| top.indent == indent)
            && let Some(top) = open.pop()
        {
            let last = if previous > top.line && sig.closes {
                line
            } else {
                previous
            };
            emit(top, last, &mut blocks);
        }
        if line >= window.end {
            for top in open.drain(..).rev() {
                emit(top, line, &mut blocks);
            }
            return blocks;
        }
        open.push(Open { line, indent });
        previous = line;
        line += 1;
    }
    for top in open.drain(..).rev() {
        emit(top, previous, &mut blocks);
    }
    blocks
}

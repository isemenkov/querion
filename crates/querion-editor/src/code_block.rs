//! Code blocks: the multi-line blocks around a view's lines, from the
//! grammar's `blocks.scm` or, without one, from indentation, each with
//! its nesting depth and the indentation of its first line.

use std::cell::{RefCell, RefMut};
use std::ops::{Range, RangeInclusive};
use std::sync::Arc;

use querion_core::{ChangeSet, Operation, Rope, RopeSlice};
use querion_syntax::{Grammar, Syntax, Tree};

use crate::cursor::cursor_position;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::view::{View, ViewId};

/// The blocks a view was given last, for frames over the same lines of
/// the same text and tree.
#[derive(Debug)]
pub(crate) struct Blocked {
    document: DocumentId,
    version: u64,
    grammar: Option<Grammar>,
    tree: Option<u64>,
    lines: Range<usize>,
    tab_width: usize,
    /// The cursor's line when it is outside `lines`, with its block.
    away: Option<(usize, Option<CodeBlock>)>,
    blocks: Arc<[CodeBlock]>,
}

/// A block of two or more lines.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CodeBlock {
    pub lines: RangeInclusive<usize>,
    /// 1 for the outermost; blocks on the same lines are one level.
    pub depth: usize,
    /// The first line's leading whitespace in cells, tabs expanded.
    pub indent: usize,
}

impl CodeBlock {
    #[must_use]
    pub fn contains(&self, line: usize) -> bool {
        self.lines.contains(&line)
    }
}

/// The blocks a view draws and the one holding its primary cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeBlocks {
    /// The blocks overlapping the asked lines, sorted by first line, the
    /// longer first on one line.
    pub blocks: Arc<[CodeBlock]>,
    /// The innermost block holding the cursor's line; on a line that
    /// closes one block and opens another, the one it opens.
    pub cursor: Option<CodeBlock>,
}

impl Editor {
    /// Whether document views tint their blocks; off drops the edges
    /// documents keep for them.
    pub fn set_code_blocks(&mut self, on: bool) {
        if !on {
            self.drop_block_edges();
        }
        self.code_blocks = on;
    }

    #[must_use]
    pub const fn code_blocks_on(&self) -> bool {
        self.code_blocks
    }

    /// The cells between tab stops, for the indent of blocks.
    pub fn set_tab_width(&mut self, cells: u16) {
        let cells = usize::from(cells.max(1));
        if cells != self.tab_width {
            self.drop_block_edges();
        }
        self.tab_width = cells;
    }

    fn drop_block_edges(&mut self) {
        for doc in self.documents.values_mut() {
            doc.block_edges.get_mut().clear();
        }
    }

    /// The blocks of the view's document overlapping `lines` and the
    /// block holding its primary cursor; none with code blocks off, in
    /// the git log or before a grammar's first tree. Each view's last
    /// blocks are kept while its document, version, tree and lines stay
    /// the same, so moving the cursor on screen finds them again; a
    /// cursor off `lines` looks its block up on its own line.
    #[must_use]
    pub fn code_blocks(&self, view: ViewId, lines: Range<usize>) -> CodeBlocks {
        let Some((v, doc)) = self
            .views
            .get(&view)
            .and_then(|v| self.documents.get(&v.document).map(|doc| (v, doc)))
        else {
            return CodeBlocks::default();
        };
        let Some(edges) = self.block_edges(v) else {
            return CodeBlocks::default();
        };
        let text = &doc.rope;
        let line = text.char_to_line(cursor_position(text.slice(..), v.selection.primary()));
        let away = (!lines.contains(&line)).then_some(line);
        let syntax = doc.syntax.as_ref();
        let grammar = syntax.map(Syntax::grammar);
        let tree = syntax.and_then(|syntax| syntax.tree().map(Tree::id));
        let mut blocked = self.blocked.borrow_mut();
        let kept = blocked.get(&view).filter(|last| {
            last.document == v.document
                && last.version == doc.version
                && last.grammar == grammar
                && last.tree == tree
                && last.lines == lines
                && last.tab_width == self.tab_width
                && last.away.as_ref().map(|(at, _)| *at) == away
        });
        if let Some(last) = kept {
            let cursor = match &last.away {
                Some((_, block)) => block.clone(),
                None => innermost(last.blocks.iter(), line).cloned(),
            };
            return CodeBlocks {
                blocks: Arc::clone(&last.blocks),
                cursor,
            };
        }
        let blocks: Arc<[CodeBlock]> = edges.blocks(lines.clone()).into();
        let away = away.map(|at| (at, innermost(&edges.blocks(at..at + 1), at).cloned()));
        let cursor = match &away {
            Some((_, block)) => block.clone(),
            None => innermost(blocks.iter(), line).cloned(),
        };
        blocked.retain(|id, _| self.views.contains_key(id));
        blocked.insert(
            view,
            Blocked {
                document: v.document,
                version: doc.version,
                grammar,
                tree,
                lines,
                tab_width: self.tab_width,
                away,
                blocks: Arc::clone(&blocks),
            },
        );
        CodeBlocks { blocks, cursor }
    }

    /// Where the view's code blocks start and end, for the gaps it
    /// leaves there and the blocks it tints; `None` when it draws no
    /// blocks.
    pub(crate) fn block_edges<'a>(&'a self, view: &View) -> Option<BlockEdges<'a>> {
        if !self.code_blocks || self.git_log_document() == Some(view.document) {
            return None;
        }
        let doc = self.documents.get(&view.document)?;
        let syntax = doc.syntax.as_ref();
        if syntax.is_some_and(|syntax| syntax.grammar().has_blocks() && syntax.tree().is_none()) {
            return None;
        }
        Some(BlockEdges {
            edges: &doc.block_edges,
            syntax,
            text: &doc.rope,
            tab_width: self.tab_width,
            version: doc.version,
        })
    }
}

/// Lines a chunk of block edges covers when built, from a multiple of
/// it or the end of the chunk before.
const EDGE_CHUNK: usize = 64;

/// The chunks kept, the oldest dropped first.
const EDGE_CHUNKS_KEPT: usize = 8;

/// The most regions an edit may have for its chunks to be mapped; past
/// it, a rebuild costs no more than mapping.
const MAPPED_REGIONS: usize = 16;

/// The most lines a new tree's changed ranges may cover for its chunks
/// to be compared: the lines the chunks kept can cover. Past it the
/// comparison would cost more than the rebuild.
const COMPARED_LINES: usize = EDGE_CHUNK * EDGE_CHUNKS_KEPT;

/// What block edges are found from besides the text: grammar and tab
/// width.
type EdgesKey = (Option<Grammar>, usize);

/// A document's text, tree and tab width as its block edges read them.
#[derive(Clone, Copy)]
struct Source<'a> {
    syntax: Option<&'a Syntax>,
    text: &'a Rope,
    tab_width: usize,
}

impl Source<'_> {
    fn by_tree(self) -> bool {
        self.syntax
            .is_some_and(|syntax| syntax.grammar().has_blocks())
    }

    fn key(self) -> EdgesKey {
        (self.syntax.map(Syntax::grammar), self.tab_width)
    }

    /// The tree the blocks come from; `None` by indentation.
    fn tree(self) -> Option<u64> {
        self.syntax
            .filter(|_| self.by_tree())
            .and_then(|syntax| syntax.tree().map(Tree::id))
    }
}

/// The first and last lines of a document's blocks, found a chunk of
/// lines at a time and kept across edits: each edit maps the chunks
/// through it and drops those it may change, and each new tree drops
/// those it changed. For each chunk, the sorted first lines of the
/// blocks overlapping it and their sorted last drawn lines. A block
/// whose last line is the first line of a block no deeper (`} else {`)
/// is drawn down to the line above, as that row is the later block's;
/// one whose last line is a deeper block's first is left out, its end
/// hidden under that block. Documents blocked by indentation also keep
/// what the scan reads of each line.
#[derive(Debug, Clone, Default)]
pub(crate) struct Edges {
    key: Option<EdgesKey>,
    /// The document version the chunks are for.
    version: u64,
    /// Whether the chunks follow an edit whose version is not raised
    /// yet: the editor maps an edit, then moves its views (reading
    /// the edges), then raises the version, so both versions are the
    /// edited text's.
    raised: bool,
    tree: Option<u64>,
    /// Oldest first, apart; a frame and its scrolling touch a few.
    chunks: Vec<Chunk>,
    sigs: Option<Sigs>,
    #[cfg(test)]
    built: usize,
}

/// The blocks overlapping a chunk's lines and the line before them:
/// their line ranges, sorted first lines, sorted last drawn lines, and
/// the sorted lines where the outermost block ending above and the
/// outermost one starting there have one depth.
#[derive(Debug, Clone, Default)]
struct Chunk {
    lines: Range<usize>,
    ranges: Vec<RangeInclusive<usize>>,
    starts: Vec<usize>,
    ends: Vec<usize>,
    siblings: Vec<usize>,
}

impl Chunk {
    fn new(lines: Range<usize>, mut ranges: Vec<RangeInclusive<usize>>) -> Self {
        sort_ranges(&mut ranges);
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
        }
    }

    /// Whether `lines` meet the lines the chunk read: its own and the
    /// one above.
    fn reads(&self, lines: &RangeInclusive<usize>) -> bool {
        self.lines.start.saturating_sub(1) <= *lines.end() && *lines.start() < self.lines.end
    }

    /// Whether one of its blocks starts or ends on one of `lines`.
    fn ends_in(&self, lines: &RangeInclusive<usize>) -> bool {
        self.ranges
            .iter()
            .any(|range| lines.contains(range.start()) || lines.contains(range.end()))
    }
}

/// Where a view's code blocks start and end, from the edges its
/// document keeps.
#[derive(Debug, Clone, Copy)]
pub struct BlockEdges<'a> {
    pub(crate) edges: &'a RefCell<Edges>,
    pub(crate) syntax: Option<&'a Syntax>,
    pub(crate) text: &'a Rope,
    pub(crate) tab_width: usize,
    pub(crate) version: u64,
}

impl<'a> BlockEdges<'a> {
    const fn source(&self) -> Source<'a> {
        Source {
            syntax: self.syntax,
            text: self.text,
            tab_width: self.tab_width,
        }
    }

    fn edges(&self) -> RefMut<'a, Edges> {
        let source = self.source();
        let mut edges = self.edges.borrow_mut();
        edges.follow(source.key(), self.version, source.tree());
        edges
    }

    /// The blocks whose last drawn line is the one before `line`, those
    /// whose first line is `line`, and whether the outermost of each
    /// have one depth: siblings.
    pub(crate) fn at(&self, line: usize) -> (usize, bool, usize) {
        self.edges().at(self.source(), line)
    }

    /// The blocks overlapping `lines` with their depths and indents, as
    /// `Editor::code_blocks` gives them: from the chunks with a tree, as
    /// those do not depend on the lines asked, from a scan of the lines
    /// by indentation.
    pub(crate) fn blocks(&self, lines: Range<usize>) -> Vec<CodeBlock> {
        self.edges().blocks(self.source(), lines)
    }
}

impl Edges {
    /// Starts over when what the chunks were found from changed; the
    /// line signatures stay with a new tree.
    fn follow(&mut self, key: EdgesKey, version: u64, tree: Option<u64>) {
        if self.key != Some(key) || !self.is_for(version) {
            self.chunks.clear();
            self.sigs = None;
        } else if self.tree != tree {
            self.chunks.clear();
        }
        self.key = Some(key);
        self.raised &= version == self.version;
        self.version = version;
        self.tree = tree;
    }

    /// Whether the chunks are for the text at `version`.
    const fn is_for(&self, version: u64) -> bool {
        version == self.version || (self.raised && version == self.version + 1)
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether there is anything to keep across an edit.
    pub(crate) fn holds(&self) -> bool {
        !self.chunks.is_empty() || self.sigs.is_some()
    }

    fn reader<'s>(&'s mut self, source: Source<'s>) -> Reader<'s> {
        let sigs = if source.by_tree() {
            None
        } else {
            let len = source.text.len_lines();
            if self.sigs.as_ref().is_none_or(|sigs| sigs.len() != len) {
                self.sigs = Some(Sigs::new(len));
            }
            self.sigs.as_mut()
        };
        Reader {
            text: source.text.slice(..),
            tab_width: source.tab_width,
            sigs,
        }
    }

    fn at(&mut self, source: Source<'_>, line: usize) -> (usize, bool, usize) {
        let count = |sorted: &[usize], at: usize| {
            sorted.partition_point(|&n| n <= at) - sorted.partition_point(|&n| n < at)
        };
        let found = self.chunk(source, line);
        let chunk = &self.chunks[found];
        let ends = line
            .checked_sub(1)
            .map_or(0, |above| count(&chunk.ends, above));
        let siblings = chunk.siblings.binary_search(&line).is_ok();
        (ends, siblings, count(&chunk.starts, line))
    }

    fn blocks(&mut self, source: Source<'_>, lines: Range<usize>) -> Vec<CodeBlock> {
        let ranges = if source.by_tree() {
            self.ranges(source, lines)
        } else {
            scan(source, &mut self.reader(source), lines)
        };
        levels(ranges, &mut self.reader(source))
    }

    fn ranges(&mut self, source: Source<'_>, lines: Range<usize>) -> Vec<RangeInclusive<usize>> {
        let end = lines.end.min(source.text.len_lines());
        let mut out: Vec<RangeInclusive<usize>> = Vec::new();
        let mut line = lines.start;
        while line < end {
            let found = self.chunk(source, line);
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
        sort_ranges(&mut out);
        out
    }

    /// The chunk holding `line`, built over the lines between its
    /// neighbours, at most [`EDGE_CHUNK`] from a multiple of it, when
    /// missing.
    fn chunk(&mut self, source: Source<'_>, line: usize) -> usize {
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
        let ranges = scan(
            source,
            &mut self.reader(source),
            start.saturating_sub(1)..end,
        );
        if self.chunks.len() >= EDGE_CHUNKS_KEPT {
            self.chunks.remove(0);
        }
        #[cfg(test)]
        {
            self.built += 1;
        }
        self.chunks.push(Chunk::new(start..end, ranges));
        self.chunks.len() - 1
    }

    /// Follows `changes`, which turned `before` into `after`: `version`
    /// and `tree` are the document's before them, `syntax` its tree
    /// edited by them. Several regions are mapped one at a time from the
    /// last, so each one's lines stay those of the text it was made to.
    pub(crate) fn edited(
        &mut self,
        before: &Rope,
        after: &Rope,
        changes: &ChangeSet,
        syntax: Option<&Syntax>,
        version: u64,
        tree: Option<u64>,
    ) {
        if changes.is_identity() || !self.holds() {
            return;
        }
        let Some(key) = self.key else {
            return;
        };
        let source = Source {
            syntax,
            text: after,
            tab_width: key.1,
        };
        let by_tree = source.by_tree();
        if key != source.key() || !self.is_for(version) || (by_tree && self.tree != tree) {
            self.clear();
            return;
        }
        self.version = version;
        self.raised = true;
        self.tree = source.tree();
        let regions = regions(changes);
        if regions.len() > MAPPED_REGIONS {
            self.chunks.clear();
            self.sigs = None;
            return;
        }
        let mut current = before.clone();
        for region in regions.iter().rev() {
            let previous = current.clone();
            if regions.len() == 1 {
                current = after.clone();
            } else {
                current.remove(region.from..region.to);
                current.insert(region.from, &region.text);
            }
            let Some(lines) = Lines::of(region, &previous, &current) else {
                self.chunks.clear();
                self.sigs = None;
                return;
            };
            if by_tree {
                self.edit_by_tree(lines);
            } else {
                self.edit_by_indent(&previous, &current, lines, key.1);
            }
        }
    }

    /// Drops the chunks that read an edited line or have a block
    /// starting or ending on one; moves the ones after the edit and the
    /// blocks ending after it.
    fn edit_by_tree(&mut self, lines: Lines) {
        let edited = lines.start..=lines.old_end;
        let delta = lines.delta();
        let chunks = std::mem::take(&mut self.chunks);
        for chunk in chunks {
            if chunk.reads(&edited) || chunk.ends_in(&edited) {
                continue;
            }
            if delta == 0 {
                self.chunks.push(chunk);
                continue;
            }
            let at = lines.moved(chunk.lines.start)..lines.moved(chunk.lines.end);
            let ranges = chunk
                .ranges
                .iter()
                .map(|range| lines.moved(*range.start())..=lines.moved(*range.end()))
                .collect();
            self.chunks.push(Chunk::new(at, ranges));
        }
    }

    /// Follows one region in a document blocked by indentation: the
    /// chunks mapped, all of them dropped when the region may change
    /// blocks no chunk shows it touching, and the line signatures
    /// spliced.
    fn edit_by_indent(&mut self, before: &Rope, after: &Rope, lines: Lines, tab_width: usize) {
        let new: Vec<Sig> = (lines.start..=lines.new_end)
            .map(|line| Sig::of(after.slice(..), line, tab_width))
            .collect();
        if self
            .sigs
            .as_ref()
            .is_some_and(|sigs| sigs.len() != before.len_lines())
        {
            self.sigs = None;
        }
        let keep = self.map_by_indent(before, lines, &new, tab_width);
        if let Some(sigs) = &mut self.sigs {
            let packed: Vec<u32> = new.iter().map(|sig| sig.packed()).collect();
            if !sigs.splice(lines.start..=lines.old_end, &packed) {
                self.sigs = None;
            }
        }
        if !keep {
            self.chunks.clear();
        }
    }

    /// Chunks mapped through a region of a document blocked by
    /// indentation, `new` the signatures of its lines after it; false
    /// when the region may change blocks no chunk shows it touching, and
    /// every chunk must go. An edit that keeps its lines' indents and
    /// closings keeps every chunk.
    fn map_by_indent(
        &mut self,
        before: &Rope,
        lines: Lines,
        new: &[Sig],
        tab_width: usize,
    ) -> bool {
        let old_text = before.slice(..);
        let old_sig = |line: usize| match self.sigs.as_ref().and_then(|sigs| sigs.get(line)) {
            Some(packed) if packed != UNKNOWN => Sig::unpacked(packed),
            _ => Sig::of(old_text, line, tab_width),
        };
        let old: Vec<Sig> = (lines.start..=lines.old_end).map(old_sig).collect();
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
        let (old_least, new_least) = (least(&old), least(new));
        if after.is_some_and(|after| {
            old_least.is_some_and(|least| least < after)
                || new_least.is_some_and(|least| least < after)
        }) {
            return false;
        }
        let Some(floor) = [old_least, new_least, after].into_iter().flatten().min() else {
            return false;
        };
        // Deeper lines in the region can make `low` open a block, so a
        // chunk reading `low` changes though it reads no edited line.
        let read = low.min(lines.start)..=lines.old_end;
        let delta = lines.delta();
        let chunks = std::mem::take(&mut self.chunks);
        'chunks: for chunk in chunks {
            if chunk.reads(&read) {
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
            self.chunks.push(if delta == 0 {
                chunk
            } else {
                Chunk::new(
                    lines.moved(chunk.lines.start)..lines.moved(chunk.lines.end),
                    ranges,
                )
            });
        }
        true
    }

    /// Follows a new tree in `syntax`, `changed` its byte ranges in
    /// `text` that differ from the tree before, `tree`; `None` drops
    /// every chunk. The chunks the changed ranges meet are dropped.
    /// Tree-sitter's changed ranges can leave out a block whose end
    /// moved, so the blocks over each changed range are compared too,
    /// old against new, and the ends of the ones that differ count as
    /// changed.
    pub(crate) fn reparsed(
        &mut self,
        syntax: &Syntax,
        text: &Rope,
        tab_width: usize,
        version: u64,
        tree: Option<u64>,
        changed: Option<&[Range<usize>]>,
    ) {
        let source = Source {
            syntax: Some(syntax),
            text,
            tab_width,
        };
        if !source.by_tree() {
            return;
        }
        let current = self.key == Some(source.key())
            && self.is_for(version)
            && tree.is_some()
            && self.tree == tree;
        match changed {
            Some(changed) if current && !self.chunks.is_empty() => {
                self.drop_changed(source, changed);
            }
            _ => self.chunks.clear(),
        }
        self.tree = source.tree();
    }

    fn drop_changed(&mut self, source: Source<'_>, changed: &[Range<usize>]) {
        let text = source.text;
        let mut changed: Vec<RangeInclusive<usize>> = changed
            .iter()
            .map(|bytes| {
                let start = bytes.start.min(text.len_bytes());
                let end = bytes.end.min(text.len_bytes());
                text.byte_to_line(start)..=text.byte_to_line(end.saturating_sub(1).max(start))
            })
            .collect();
        changed.sort_unstable_by_key(|lines| *lines.start());
        let mut merged: Vec<RangeInclusive<usize>> = Vec::with_capacity(changed.len());
        for lines in changed {
            match merged.last_mut() {
                Some(last) if *lines.start() <= last.end() + 1 => {
                    *last = *last.start()..=*last.end().max(lines.end());
                }
                _ => merged.push(lines),
            }
        }
        let covered: usize = merged
            .iter()
            .map(|lines| lines.end() - lines.start() + 1)
            .sum();
        if covered > COMPARED_LINES {
            self.chunks.clear();
            return;
        }
        let mut dirty = merged.clone();
        for lines in &merged {
            let window = *lines.start()..lines.end() + 1;
            let mut new = scan(
                source,
                &mut Reader::plain(text.slice(..), source.tab_width),
                window,
            );
            sort_ranges(&mut new);
            let mut old: Vec<RangeInclusive<usize>> = self
                .chunks
                .iter()
                .flat_map(|chunk| chunk.ranges.iter())
                .filter(|range| range.start() <= lines.end() && range.end() >= lines.start())
                .cloned()
                .collect();
            sort_ranges(&mut old);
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
            dirty
                .iter()
                .all(|lines| !chunk.reads(lines) && !chunk.ends_in(lines))
        });
    }
}

/// One region of an edit: chars `from..to` of the text it was made to
/// replaced by `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Region {
    from: usize,
    to: usize,
    text: String,
}

/// The regions of `changes`, in order.
fn regions(changes: &ChangeSet) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::new();
    let mut pos = 0;
    let mut open = false;
    for op in changes.ops() {
        if !open && !matches!(op, Operation::Retain(_)) {
            out.push(Region {
                from: pos,
                to: pos,
                text: String::new(),
            });
            open = true;
        }
        match op {
            Operation::Retain(n) => {
                open = false;
                pos += n;
            }
            Operation::Delete(n) => {
                pos += n;
                if let Some(region) = out.last_mut() {
                    region.to = pos;
                }
            }
            Operation::Insert(text) => {
                if let Some(region) = out.last_mut() {
                    region.text.push_str(text);
                }
            }
        }
    }
    out
}

/// The lines one region replaced: `start..=old_end` before it,
/// `start..=new_end` after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lines {
    start: usize,
    old_end: usize,
    new_end: usize,
}

impl Lines {
    /// The lines of `region`, which turned `before` into `after`; a line
    /// break joined with one beside the region (`\r` and `\n`) counts
    /// its line as edited. `None` when the lines after the region do not
    /// match up.
    fn of(region: &Region, before: &Rope, after: &Rope) -> Option<Self> {
        let inserted = region.text.chars().count();
        let start = before
            .char_to_line(region.from)
            .min(after.char_to_line(region.from));
        let old_end = before.char_to_line(region.to);
        let new_end = after.char_to_line(region.from + inserted);
        (before.len_lines() - old_end == after.len_lines() - new_end).then_some(Self {
            start,
            old_end,
            new_end,
        })
    }

    const fn delta(self) -> isize {
        self.new_end.cast_signed() - self.old_end.cast_signed()
    }

    const fn shift(self, line: usize) -> usize {
        line.saturating_add_signed(self.delta())
    }

    /// `line` before the region after it, for a line outside it.
    const fn moved(self, line: usize) -> usize {
        if line > self.old_end {
            self.shift(line)
        } else {
            line
        }
    }
}

/// What the indentation scan reads of a line: its indent, `None` when
/// blank, and whether it closes a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sig {
    indent: Option<usize>,
    closes: bool,
}

/// A line not measured yet.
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

    /// The indent shifted up one bit, the closing in the lowest; a
    /// width past `u32` saturates.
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

/// The lines a leaf of line signatures holds at most.
const SIG_LEAF: usize = 1024;

/// Each line's packed [`Sig`], in leaves so an edit that adds or
/// removes lines moves one leaf, not every line after it.
#[derive(Debug, Clone)]
struct Sigs {
    leaves: Vec<Vec<u32>>,
    /// The first line of each leaf.
    starts: Vec<usize>,
    len: usize,
}

impl Sigs {
    fn new(len: usize) -> Self {
        let leaves = (0..len)
            .step_by(SIG_LEAF)
            .map(|start| vec![UNKNOWN; (len - start).min(SIG_LEAF)])
            .collect();
        let mut sigs = Self {
            leaves,
            starts: Vec::new(),
            len,
        };
        sigs.restart();
        sigs
    }

    fn restart(&mut self) {
        self.starts.clear();
        let mut at = 0;
        for leaf in &self.leaves {
            self.starts.push(at);
            at += leaf.len();
        }
        self.len = at;
    }

    const fn len(&self) -> usize {
        self.len
    }

    fn find(&self, line: usize) -> Option<(usize, usize)> {
        (line < self.len).then(|| {
            let leaf = self.starts.partition_point(|&start| start <= line) - 1;
            (leaf, line - self.starts[leaf])
        })
    }

    fn get(&self, line: usize) -> Option<u32> {
        let (leaf, at) = self.find(line)?;
        Some(self.leaves[leaf][at])
    }

    fn set(&mut self, line: usize, packed: u32) {
        if let Some((leaf, at)) = self.find(line) {
            self.leaves[leaf][at] = packed;
        }
    }

    /// Replaces the signatures of `lines` with `new`; false when the
    /// lines are not all there.
    fn splice(&mut self, lines: RangeInclusive<usize>, new: &[u32]) -> bool {
        let (start, end) = (*lines.start(), *lines.end());
        let (Some((mut first, from)), Some((mut last, to))) = (self.find(start), self.find(end))
        else {
            return false;
        };
        if end + 1 - start == new.len() {
            for (line, &packed) in (start..).zip(new) {
                self.set(line, packed);
            }
            return true;
        }
        let mut merged = Vec::with_capacity(from + new.len() + self.leaves[last].len() - to);
        merged.extend_from_slice(&self.leaves[first][..from]);
        merged.extend_from_slice(new);
        merged.extend_from_slice(&self.leaves[last][to + 1..]);
        if merged.len() < SIG_LEAF / 2 {
            if last + 1 < self.leaves.len() {
                last += 1;
                merged.extend_from_slice(&self.leaves[last]);
            } else if first > 0 {
                first -= 1;
                merged.splice(0..0, self.leaves[first].iter().copied());
            }
        }
        let pieces = merged.len().div_ceil(SIG_LEAF).max(1);
        let size = merged.len().div_ceil(pieces).max(1);
        let leaves: Vec<Vec<u32>> = merged.chunks(size).map(<[u32]>::to_vec).collect();
        self.leaves.splice(first..=last, leaves);
        self.restart();
        true
    }
}

/// Reads lines for the indentation scan: from the text, or from a
/// document's kept signatures, measuring and keeping the unknown ones.
#[derive(Debug)]
pub(crate) struct Reader<'a> {
    text: RopeSlice<'a>,
    tab_width: usize,
    sigs: Option<&'a mut Sigs>,
}

impl<'a> Reader<'a> {
    /// A reader of the text alone.
    pub(crate) const fn plain(text: RopeSlice<'a>, tab_width: usize) -> Self {
        Self {
            text,
            tab_width,
            sigs: None,
        }
    }

    fn sig(&mut self, line: usize) -> Sig {
        let Some(sigs) = self.sigs.as_deref_mut() else {
            return Sig::of(self.text, line, self.tab_width);
        };
        match sigs.get(line) {
            Some(packed) if packed != UNKNOWN => Sig::unpacked(packed),
            _ => {
                let sig = Sig::of(self.text, line, self.tab_width);
                sigs.set(line, sig.packed());
                sig
            }
        }
    }
}

/// The line ranges of the blocks overlapping `window`: from the tree
/// when the grammar has a blocks query, else from indentation.
fn scan(
    source: Source<'_>,
    reader: &mut Reader<'_>,
    window: Range<usize>,
) -> Vec<RangeInclusive<usize>> {
    let text = source.text;
    let end = window.end.min(text.len_lines());
    let window = window.start.min(end)..end;
    match source.syntax {
        Some(syntax) if syntax.grammar().has_blocks() => {
            let bytes = text.line_to_byte(window.start)..text.line_to_byte(window.end);
            let mut lines: Vec<RangeInclusive<usize>> =
                querion_syntax::code_blocks(syntax, text, bytes)
                    .into_iter()
                    .map(|range| text.byte_to_line(range.start)..=text.byte_to_line(range.end - 1))
                    .collect();
            lines.dedup();
            lines
        }
        _ => indent_blocks(reader, window),
    }
}

/// Sorted by first line, the longer first, without duplicates.
fn sort_ranges(ranges: &mut Vec<RangeInclusive<usize>>) {
    ranges.sort_unstable_by(|a, b| a.start().cmp(b.start()).then(b.end().cmp(a.end())));
    ranges.dedup();
}

/// The last line a block of `lines` and `depth` is drawn on, given the
/// depth of the outermost block starting on its last line: the line
/// above when that one is no deeper, as the row is the later block's;
/// `None` when it is deeper and covers the end.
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

/// The depth of each of `ranges`, sorted by first line, the longer
/// first, without duplicates.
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

/// The blocks of `ranges` with their depths and indents, sorted by first
/// line, the longer first, one per line range.
pub(crate) fn levels(
    mut ranges: Vec<RangeInclusive<usize>>,
    reader: &mut Reader<'_>,
) -> Vec<CodeBlock> {
    sort_ranges(&mut ranges);
    let depths = depths(&ranges);
    ranges
        .into_iter()
        .zip(depths)
        .map(|(lines, depth)| CodeBlock {
            indent: reader.sig(*lines.start()).indent.unwrap_or(0),
            depth,
            lines,
        })
        .collect()
}

/// The innermost of `blocks` holding `line`, the later one on a tie.
pub(crate) fn innermost<'a>(
    blocks: impl IntoIterator<Item = &'a CodeBlock>,
    line: usize,
) -> Option<&'a CodeBlock> {
    blocks
        .into_iter()
        .filter(|block| block.contains(line))
        .max_by_key(|block| (block.depth, *block.lines.start()))
}

/// The width in cells of the spaces and tabs `line` starts with, a tab
/// reaching the next multiple of `tab_width`; `None` for a line of
/// whitespace alone.
pub(crate) fn indent_width(text: RopeSlice<'_>, line: usize, tab_width: usize) -> Option<usize> {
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

/// Whether `line` starts, after its indentation, with a closing bracket
/// or the word `end`.
pub(crate) fn closes(text: RopeSlice<'_>, line: usize) -> bool {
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

/// A line that may open a block, with its indent.
struct Open {
    line: usize,
    indent: usize,
}

/// The blocks by indentation overlapping `window`: a line, the lines
/// after it indented deeper (blank lines among them count) and the next
/// line when it has the first one's indent and starts with a closing
/// bracket or `end`. Widths are compared with tabs expanded to the
/// reader's tab width. A block still open past the window ends at the
/// first non-blank line after it.
pub(crate) fn indent_blocks(
    reader: &mut Reader<'_>,
    window: Range<usize>,
) -> Vec<RangeInclusive<usize>> {
    let len = reader.text.len_lines();
    if window.start >= len {
        return Vec::new();
    }
    let start = anchor(reader, window.start);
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

/// The line the scan for blocks over `line` starts at: the last line at
/// or above it at indent zero that does not close a block, as no block
/// starting above that line reaches below it; the first line without
/// one.
fn anchor(reader: &mut Reader<'_>, line: usize) -> usize {
    (0..=line)
        .rev()
        .find(|&at| {
            let sig = reader.sig(at);
            sig.indent == Some(0) && !sig.closes
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(source: &str, tab_width: usize) -> Vec<(usize, usize)> {
        let text = Rope::from_str(source);
        indent_blocks(
            &mut Reader::plain(text.slice(..), tab_width),
            0..text.len_lines(),
        )
        .into_iter()
        .map(|lines| (*lines.start(), *lines.end()))
        .collect()
    }

    fn sorted(mut blocks: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
        blocks.sort_unstable();
        blocks
    }

    #[test]
    fn braces_close_on_the_line_after_their_body() {
        let source =
            "fn f() {\n    if a {\n        b();\n    } else {\n        c();\n    }\n}\nnext\n";
        assert_eq!(sorted(scan(source, 4)), [(0, 6), (1, 3), (3, 5)]);
    }

    #[test]
    fn lua_end_closes_and_words_starting_with_end_do_not() {
        let source = "function f()\n  if a then\n    b()\n  end\nend\nx = 1\n";
        assert_eq!(sorted(scan(source, 4)), [(0, 4), (1, 3)]);
        let source = "do\n  b()\nending()\n";
        assert_eq!(scan(source, 4), [(0, 1)]);
    }

    #[test]
    fn python_blocks_end_at_their_last_deeper_line() {
        let source = "class A:\n    def f(self):\n        return 1\n\n    def g(self):\n        pass\n\n\nx = A()\n";
        assert_eq!(sorted(scan(source, 4)), [(0, 5), (1, 2), (4, 5)]);
    }

    #[test]
    fn blank_lines_inside_count_and_trailing_ones_do_not() {
        let source = "a:\n  b\n\n  c\n\nd\n";
        assert_eq!(scan(source, 4), [(0, 3)]);
    }

    #[test]
    fn tabs_reach_the_next_tab_stop() {
        let text = Rope::from_str("\tx\n  \ty\n    z\n");
        let widths = |tab| {
            (0..3)
                .map(|line| indent_width(text.slice(..), line, tab))
                .collect::<Vec<_>>()
        };
        assert_eq!(widths(4), [Some(4), Some(4), Some(4)]);
        assert_eq!(widths(8), [Some(8), Some(8), Some(4)]);
        let source = "a\n    b\n\tc\n";
        assert_eq!(scan(source, 4), [(0, 2)]);
        assert_eq!(sorted(scan(source, 8)), [(0, 2), (1, 2)]);
    }

    #[test]
    fn a_window_in_the_middle_finds_the_blocks_around_it() {
        let body = "    x\n".repeat(50);
        let source = format!("top\nf {{\n  g {{\n{body}  }}\n}}\nafter\n");
        let text = Rope::from_str(&source);
        let window = indent_blocks(&mut Reader::plain(text.slice(..), 4), 20..30);
        assert_eq!(window, [2..=30, 1..=30]);
        let whole = indent_blocks(&mut Reader::plain(text.slice(..), 4), 0..text.len_lines());
        assert_eq!(
            sorted(whole.iter().map(|l| (*l.start(), *l.end())).collect()),
            [(1, 54), (2, 53)]
        );
    }

    #[test]
    fn depth_counts_distinct_line_ranges() {
        let text = Rope::from_str("a\n  b\n    c\n  d\ne\n");
        let blocks = levels(
            vec![1..=3, 0..=4, 1..=3, 0..=4, 2..=3],
            &mut Reader::plain(text.slice(..), 4),
        );
        let shown: Vec<_> = blocks
            .iter()
            .map(|block| {
                (
                    *block.lines.start(),
                    *block.lines.end(),
                    block.depth,
                    block.indent,
                )
            })
            .collect();
        assert_eq!(shown, [(0, 4, 1, 0), (1, 3, 2, 2), (2, 3, 3, 4)]);
    }

    #[test]
    fn siblings_meeting_on_one_line_share_a_depth() {
        let text = Rope::from_str("");
        let blocks = levels(
            vec![0..=6, 1..=3, 3..=5],
            &mut Reader::plain(text.slice(..), 4),
        );
        let depths: Vec<_> = blocks.iter().map(|block| block.depth).collect();
        assert_eq!(depths, [1, 2, 2]);
    }

    #[test]
    fn the_cursor_block_is_the_innermost_and_the_opened_one_on_a_shared_line() {
        let text = Rope::from_str("");
        let blocks = levels(
            vec![0..=6, 1..=3, 3..=5],
            &mut Reader::plain(text.slice(..), 4),
        );
        let at = |line| innermost(&blocks, line).map(|block| *block.lines.start());
        assert_eq!(at(0), Some(0));
        assert_eq!(at(1), Some(1));
        assert_eq!(at(2), Some(1));
        assert_eq!(at(3), Some(3));
        assert_eq!(at(6), Some(0));
        assert_eq!(at(7), None);
    }

    use std::fmt::Write as _;

    use querion_core::Edit;

    type Fresh = (Vec<(usize, bool, usize)>, Vec<Vec<CodeBlock>>);

    /// A document's text, tree and kept edges, edited as `Document`
    /// edits them.
    struct Fixture {
        text: Rope,
        syntax: Option<Syntax>,
        edges: RefCell<Edges>,
        version: u64,
    }

    impl Fixture {
        fn new(source: &str, tree: bool) -> Self {
            let text = Rope::from_str(source);
            let syntax = tree.then(|| {
                let mut syntax = Syntax::new(Grammar::Rust);
                syntax.set_tree(
                    querion_syntax::parse(Grammar::Rust, &text, None)
                        .unwrap_or_else(|| panic!("a tree")),
                );
                syntax
            });
            Self {
                text,
                syntax,
                edges: RefCell::default(),
                version: 0,
            }
        }

        fn edges(&self) -> BlockEdges<'_> {
            BlockEdges {
                edges: &self.edges,
                syntax: self.syntax.as_ref(),
                text: &self.text,
                tab_width: 4,
                version: self.version,
            }
        }

        fn kept(&self) -> usize {
            self.edges.borrow().chunks.len()
        }

        fn touch(&self, lines: Range<usize>) {
            for line in lines {
                self.edges().at(line);
            }
        }

        fn fresh(&self) -> Fresh {
            let cache = RefCell::default();
            let fresh = BlockEdges {
                edges: &cache,
                ..self.edges()
            };
            let len = self.text.len_lines();
            (
                (0..len).map(|line| fresh.at(line)).collect(),
                (0..len)
                    .step_by(23)
                    .map(|start| fresh.blocks(start..start + 40))
                    .collect(),
            )
        }

        fn assert_fresh(&self, at: &str) {
            let (lines, blocks) = self.fresh();
            for (line, want) in lines.iter().enumerate() {
                assert_eq!(self.edges().at(line), *want, "line {line}, {at}");
            }
            for (start, want) in (0..self.text.len_lines()).step_by(23).zip(&blocks) {
                assert_eq!(
                    &self.edges().blocks(start..start + 40),
                    want,
                    "from {start}, {at}"
                );
            }
        }

        fn edit(&mut self, edits: Vec<Edit>) {
            let before = self.text.clone();
            let changes = ChangeSet::from_edits(before.len_chars(), edits)
                .unwrap_or_else(|err| panic!("{err}"));
            let tree = self
                .syntax
                .as_ref()
                .and_then(|syntax| syntax.tree().map(Tree::id));
            if let Some(syntax) = &mut self.syntax {
                syntax.edit(&querion_syntax::input_edits(
                    &changes,
                    &before,
                    syntax.tree(),
                ));
            }
            changes
                .apply(&mut self.text)
                .unwrap_or_else(|err| panic!("{err}"));
            self.edges.get_mut().edited(
                &before,
                &self.text,
                &changes,
                self.syntax.as_ref(),
                self.version,
                tree,
            );
            self.version += 1;
        }

        fn reparse(&mut self) {
            let Some(syntax) = &mut self.syntax else {
                return;
            };
            let old = syntax.tree().cloned().unwrap_or_else(|| panic!("a tree"));
            let new = querion_syntax::parse(Grammar::Rust, &self.text, Some(&old))
                .unwrap_or_else(|| panic!("a tree"));
            let changed = querion_syntax::changed_bytes(&old, &new);
            syntax.set_tree(new);
            self.edges.get_mut().reparsed(
                syntax,
                &self.text,
                4,
                self.version,
                Some(old.id()),
                Some(&changed),
            );
        }

        fn line_end(&self, line: usize) -> usize {
            self.text.line_to_char(line + 1) - 1
        }
    }

    fn functions(count: usize) -> String {
        let body = "    call(1, 2);\n".repeat(20);
        let mut out = String::new();
        for n in 0..count {
            let _ = write!(out, "fn f{n}() {{\n{body}}}\n");
        }
        out
    }

    #[test]
    fn chunks_around_an_edit_are_kept_and_the_ones_it_reads_dropped() {
        let mut fixture = Fixture::new(&functions(14), true);
        fixture.touch(0..300);
        assert_eq!(fixture.kept(), 5);
        let at = fixture.line_end(130);
        fixture.edit(vec![Edit::insert(at, "x")]);
        assert_eq!(fixture.kept(), 4, "the chunk of line 130 dropped");
        fixture.assert_fresh("a char in line 130");
        let at = fixture.text.line_to_char(64);
        fixture.touch(0..300);
        fixture.edit(vec![Edit::insert(at, "    call(3);\n")]);
        assert_eq!(fixture.kept(), 4, "the chunk starting at line 64 dropped");
        fixture.assert_fresh("a line at line 64");
        fixture.reparse();
        fixture.assert_fresh("the new tree");
        let at = fixture.text.line_to_char(5);
        fixture.edit(vec![Edit::delete(at, fixture.text.line_to_char(6))]);
        fixture.assert_fresh("line 5 deleted");
        fixture.reparse();
        fixture.assert_fresh("the new tree");
    }

    #[test]
    fn a_new_tree_drops_the_chunks_whose_blocks_it_moved() {
        let mut fixture = Fixture::new(&functions(14), true);
        fixture.touch(0..300);
        let at = fixture.line_end(44);
        fixture.edit(vec![Edit::insert(at, " {")]);
        fixture.assert_fresh("an opening brace");
        fixture.reparse();
        fixture.assert_fresh("the tree of the opened block");
        let at = fixture.text.line_to_char(200);
        fixture.edit(vec![Edit::insert(at, "}\n")]);
        fixture.reparse();
        fixture.assert_fresh("the tree of the closed block");
    }

    #[test]
    fn a_dedent_cuts_a_block_far_below() {
        let source = format!("a:\n{}c\n", "    b\n".repeat(200));
        let mut fixture = Fixture::new(&source, false);
        fixture.touch(140..160);
        let at = fixture.text.line_to_char(10);
        fixture.edit(vec![Edit::delete(at, at + 4)]);
        fixture.assert_fresh("line 10 dedented");
        assert_eq!(fixture.edges().at(10), (1, true, 1));
    }

    #[test]
    fn a_line_past_the_edit_opens_a_block() {
        let source = format!("{}{}", "a\n".repeat(100), "    b\n".repeat(100));
        let mut fixture = Fixture::new(&source, false);
        fixture.touch(0..200);
        let at = fixture.text.line_to_char(99);
        fixture.edit(vec![Edit::insert(at, "    ")]);
        fixture.assert_fresh("line 99 indented");
        let at = fixture.text.line_to_char(150);
        fixture.edit(vec![Edit::insert(at, "c\n")]);
        fixture.assert_fresh("a line at indent zero inside the block");
        let at = fixture.line_end(20);
        fixture.edit(vec![Edit::insert(at, "\n        d")]);
        fixture.assert_fresh("a deeper line under line 20");
    }

    #[test]
    fn deeper_lines_make_the_line_above_the_edit_open_a_block() {
        let mut fixture = Fixture::new(&"a\n".repeat(200), false);
        fixture.touch(0..64);
        let at = fixture.text.line_to_char(64);
        fixture.edit(vec![Edit::insert(at, "\n    b\n")]);
        fixture.assert_fresh("deeper lines under line 63");
        assert_eq!(fixture.edges().at(63), (0, false, 1));
    }

    #[test]
    fn an_edit_keeping_indents_keeps_every_chunk() {
        let source = format!("a:\n{}c\n", "    b\n".repeat(200));
        let mut fixture = Fixture::new(&source, false);
        fixture.touch(0..201);
        let kept = fixture.kept();
        let at = fixture.line_end(100);
        fixture.edit(vec![Edit::insert(at, "x")]);
        assert_eq!(fixture.kept(), kept);
        fixture.assert_fresh("a char");
    }

    #[test]
    fn else_siblings_across_a_chunk_edge_stay_siblings() {
        let source = format!(
            "fn f() {{\n    if a {{\n{}    }} else {{\n{}    }}\n}}\n",
            "        x();\n".repeat(62),
            "        y();\n".repeat(6)
        );
        for tree in [true, false] {
            let mut fixture = Fixture::new(&source, tree);
            fixture.touch(60..70);
            assert!(fixture.edges().at(64).1, "siblings at line 64, tree {tree}");
            let at = fixture.line_end(66);
            fixture.edit(vec![Edit::insert(at, "x")]);
            fixture.reparse();
            fixture.assert_fresh("a char below the else");
            let at = fixture.line_end(10);
            fixture.edit(vec![Edit::insert(at, "\n        z();")]);
            fixture.reparse();
            fixture.assert_fresh("a line above the else");
            assert!(fixture.edges().at(65).1, "siblings at line 65, tree {tree}");
        }
    }

    #[test]
    fn several_regions_map_from_the_last() {
        for tree in [true, false] {
            let mut fixture = Fixture::new(&functions(14), tree);
            fixture.touch(0..300);
            let edits = vec![
                Edit::insert(fixture.line_end(30), "\n    call(4);"),
                Edit::insert(fixture.line_end(130), "x"),
                Edit::insert(
                    fixture.text.line_to_char(250),
                    "    call(5);\n    call(6);\n",
                ),
            ];
            fixture.edit(edits);
            fixture.assert_fresh("three cursors");
            fixture.reparse();
            fixture.assert_fresh("the new tree");
        }
    }

    #[test]
    fn a_version_change_outside_edited_starts_over() {
        let source = format!("a:\n{}c\n", "    b\n".repeat(200));
        let mut fixture = Fixture::new(&source, false);
        fixture.touch(0..201);
        assert!(fixture.edges.borrow().holds());
        fixture.text = Rope::from_str(&format!("a:\n{}c\n", "  b\n".repeat(150)));
        fixture.version += 1;
        fixture.assert_fresh("the text replaced");
        fixture.version += 1;
        let at = fixture.text.line_to_char(3);
        fixture.edit(vec![Edit::insert(at, "x")]);
        assert!(
            !fixture.edges.borrow().holds(),
            "an edit at another version"
        );
        fixture.assert_fresh("an edit at another version");
    }

    #[test]
    fn chunks_read_before_the_version_is_raised_are_kept() {
        let source = format!("a:\n{}c\n", "    b\n".repeat(200));
        let mut fixture = Fixture::new(&source, false);
        fixture.touch(100..110);
        let at = fixture.line_end(105);
        fixture.edit(vec![Edit::insert(at, "x")]);
        fixture.version -= 1;
        fixture.touch(100..110);
        fixture.version += 1;
        fixture.touch(100..110);
        assert_eq!(fixture.kept(), 1);
        fixture.assert_fresh("read before and after the raise");
        fixture.version += 1;
        fixture.touch(100..110);
        assert!(
            fixture.edges.borrow().sigs.is_none() || fixture.kept() == 1,
            "a second raise without an edit starts over"
        );
    }

    #[test]
    fn edges_survive_a_key_through_the_editor() {
        let text = format!("a:\n{}c\n", "    b\n".repeat(2000));
        for path in ["/p/a.txt", "/p/a.rs"] {
            let mut editor = Editor::new();
            let doc = editor.open_document(Rope::from_str(&text), Some(path.into()));
            let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
            for request in editor.take_requests() {
                if let crate::Request::Parse {
                    document,
                    version,
                    grammar,
                    text,
                    old,
                } = request
                {
                    let tree = querion_syntax::parse(grammar, &text, old.as_ref())
                        .unwrap_or_else(|| panic!("a tree"));
                    assert!(editor.parse_result(document, version, tree, None).is_ok());
                }
            }
            assert!(editor.set_view_size(view, 60, 120).is_ok());
            let at = editor.documents[&doc].rope.line_to_char(1051) - 1;
            assert_eq!(
                editor.set_selection(view, querion_core::Selection::point(at)),
                Ok(())
            );
            let read = |editor: &Editor| {
                let edges = editor
                    .block_edges(&editor.views[&view])
                    .unwrap_or_else(|| panic!("edges"));
                for line in 1000..1100 {
                    edges.at(line);
                }
                editor.documents[&doc].block_edges.borrow().built
            };
            let before = read(&editor);
            let len = editor.documents[&doc].rope.len_chars();
            let changes = ChangeSet::from_edits(len, [Edit::insert(at, "x")])
                .unwrap_or_else(|err| panic!("{err}"));
            assert!(
                editor
                    .apply(
                        view,
                        &querion_core::Transaction::new(changes),
                        std::time::Instant::now()
                    )
                    .is_ok()
            );
            assert!(
                read(&editor) <= before + 1,
                "{path}: the key and its scroll rebuild the edited chunk at most"
            );
        }
    }

    #[test]
    fn a_line_break_joined_across_a_region_counts_its_line() {
        let before = Rope::from_str("a\rX\nb");
        let after = Rope::from_str("a\r\nb");
        let region = Region {
            from: 2,
            to: 3,
            text: String::new(),
        };
        assert_eq!(
            Lines::of(&region, &before, &after),
            Some(Lines {
                start: 0,
                old_end: 1,
                new_end: 0
            })
        );
    }

    #[test]
    fn a_signature_splice_across_a_leaf_boundary() {
        let mut sigs = Sigs::new(3000);
        let mut want: Vec<u32> = (0..3000).collect();
        for (line, &packed) in want.iter().enumerate() {
            sigs.set(line, packed);
        }
        let mut check = |sigs: &mut Sigs, lines: RangeInclusive<usize>, new: Vec<u32>| {
            assert!(sigs.splice(lines.clone(), &new));
            want.splice(lines, new);
            assert_eq!(sigs.len(), want.len());
            let all: Vec<u32> = (0..sigs.len()).filter_map(|line| sigs.get(line)).collect();
            assert_eq!(all, want);
            assert!(sigs.leaves.iter().all(|leaf| leaf.len() <= SIG_LEAF));
        };
        check(&mut sigs, 1020..=1030, vec![7, 8, 9]);
        check(&mut sigs, 1000..=1000, (0..2500).collect());
        check(&mut sigs, 10..=4000, vec![1]);
        check(&mut sigs, 0..=0, vec![5]);
        assert!(!sigs.splice(0..=sigs.len(), &[]));
        assert!(sigs.leaves.len() <= 2);
    }

    #[test]
    fn a_splice_merges_a_small_leaf_with_a_neighbour() {
        let filled = |len: usize| {
            let mut sigs = Sigs::new(len);
            for line in 0..len {
                sigs.set(line, u32::try_from(line).unwrap_or(0));
            }
            sigs
        };
        let all = |sigs: &Sigs| -> Vec<u32> {
            (0..sigs.len()).filter_map(|line| sigs.get(line)).collect()
        };
        let mut sigs = filled(1500);
        assert!(sigs.splice(0..=1023, &[7; 10]));
        let mut want = vec![7; 10];
        want.extend(1024..1500);
        assert_eq!(all(&sigs), want);
        assert_eq!(sigs.leaves.len(), 1, "merged with the next leaf");
        let mut sigs = filled(1500);
        assert!(sigs.splice(1024..=1499, &[7; 10]));
        let mut want: Vec<u32> = (0..1024).collect();
        want.extend([7; 10]);
        assert_eq!(all(&sigs), want, "merged with the leaf before");
        let mut sigs = filled(1536);
        assert!(sigs.splice(0..=1023, &[7; 512]));
        assert_eq!(sigs.leaves.len(), 2, "half a leaf stays its own");
        let mut sigs = filled(1500);
        assert!(sigs.splice(5..=6, &[1]));
        let mut want: Vec<u32> = (0..1500).collect();
        want.splice(5..=6, [1]);
        assert_eq!(all(&sigs), want);
    }

    #[test]
    fn a_chunk_is_built_once() {
        let fixture = Fixture::new(&functions(14), true);
        fixture.touch(0..64);
        assert_eq!(fixture.edges.borrow().built, 1);
        fixture.touch(0..64);
        assert_eq!(fixture.edges.borrow().built, 1);
        fixture.touch(64..65);
        assert_eq!(fixture.edges.borrow().built, 2);
    }

    #[test]
    fn turning_blocks_off_or_a_new_tab_width_drops_the_edges() {
        let mut editor = Editor::new();
        let doc = editor.open_document(Rope::from_str(&"a\n    b\n".repeat(50)), None);
        let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        let holds = |editor: &Editor| {
            if let Some(edges) = editor.block_edges(&editor.views[&view]) {
                edges.at(10);
            }
            editor.documents[&doc].block_edges.borrow().holds()
        };
        assert!(holds(&editor));
        editor.set_code_blocks(false);
        assert!(!editor.documents[&doc].block_edges.borrow().holds());
        editor.set_code_blocks(true);
        assert!(holds(&editor));
        editor.set_tab_width(4);
        assert!(editor.documents[&doc].block_edges.borrow().holds());
        editor.set_tab_width(8);
        assert!(!editor.documents[&doc].block_edges.borrow().holds());
    }

    fn chunk_lines(fixture: &Fixture) -> Vec<Range<usize>> {
        let mut lines: Vec<Range<usize>> = fixture
            .edges
            .borrow()
            .chunks
            .iter()
            .map(|chunk| chunk.lines.clone())
            .collect();
        lines.sort_unstable_by_key(|lines| lines.start);
        lines
    }

    #[test]
    fn kept_chunks_move_with_added_lines_and_new_ones_fill_the_gaps() {
        let mut fixture = Fixture::new(&functions(14), true);
        fixture.touch(0..192);
        let at = fixture.text.line_to_char(64);
        fixture.edit(vec![Edit::insert(at, "    a();\n    b();\n    c();\n")]);
        assert_eq!(chunk_lines(&fixture), [0..64, 131..195]);
        fixture.touch(129..130);
        assert_eq!(chunk_lines(&fixture), [0..64, 128..131, 131..195]);
        fixture.assert_fresh("three lines at line 64");
    }

    #[test]
    fn same_start_blocks_nest() {
        let text = Rope::from_str("");
        let blocks = levels(vec![0..=4, 0..=2], &mut Reader::plain(text.slice(..), 4));
        let depths: Vec<_> = blocks.iter().map(|block| block.depth).collect();
        assert_eq!(depths, [1, 2]);
    }

    #[test]
    fn a_grammar_without_blocks_gets_them_by_indentation() {
        let text = Rope::from_str("a\n    b\n    c\nd\n");
        let mut syntax = Syntax::new(Grammar::MarkdownInline);
        syntax.set_tree(
            querion_syntax::parse(Grammar::MarkdownInline, &text, None)
                .unwrap_or_else(|| panic!("a tree")),
        );
        let cache = RefCell::default();
        let edges = BlockEdges {
            edges: &cache,
            syntax: Some(&syntax),
            text: &text,
            tab_width: 4,
            version: 0,
        };
        let lines: Vec<_> = edges
            .blocks(0..4)
            .into_iter()
            .map(|block| (*block.lines.start(), *block.lines.end()))
            .collect();
        assert_eq!(lines, [(0, 2)]);
    }

    /// Three functions, one of 700 lines from line 66 to 767, three more.
    fn long_between_short() -> String {
        let long = format!("fn long() {{\n{}}}\n", "    call(1, 2);\n".repeat(700));
        [functions(3), long, functions(3)].concat()
    }

    impl Fixture {
        /// A new tree of the same text whose changes from the last are
        /// the bytes of `lines`, each a first and last line.
        fn renew(&mut self, lines: &[(usize, usize)]) {
            let changed: Vec<Range<usize>> = lines
                .iter()
                .map(|&(first, last)| {
                    self.text.line_to_byte(first)..self.text.line_to_byte(last + 1)
                })
                .collect();
            let syntax = self.syntax.as_mut().unwrap_or_else(|| panic!("a tree"));
            let old = syntax.tree().map(Tree::id);
            syntax.set_tree(
                querion_syntax::parse(Grammar::Rust, &self.text, None)
                    .unwrap_or_else(|| panic!("a tree")),
            );
            self.edges
                .get_mut()
                .reparsed(syntax, &self.text, 4, self.version, old, Some(&changed));
        }
    }

    #[test]
    fn a_new_tree_drops_only_the_chunks_its_changes_meet() {
        let touched = |fixture: &Fixture| {
            for start in [0, 64, 384, 768] {
                fixture.touch(start..start + 64);
            }
        };
        let mut fixture = Fixture::new(&long_between_short(), true);
        touched(&fixture);
        fixture.renew(&[(400, 400)]);
        assert_eq!(chunk_lines(&fixture), [0..64, 64..128, 768..832]);
        fixture.assert_fresh("line 400 changed");
        let mut fixture = Fixture::new(&long_between_short(), true);
        touched(&fixture);
        fixture.renew(&[(700, 700)]);
        assert_eq!(chunk_lines(&fixture), [0..64, 64..128, 384..448, 768..832]);
        let mut fixture = Fixture::new(&long_between_short(), true);
        touched(&fixture);
        fixture.renew(&[(100, 400), (150, 450)]);
        assert_eq!(
            chunk_lines(&fixture),
            [0..64, 768..832],
            "overlapping changes"
        );
        let mut fixture = Fixture::new(&long_between_short(), true);
        touched(&fixture);
        fixture.renew(&[(130, 130), (700, 700)]);
        assert_eq!(
            chunk_lines(&fixture),
            [0..64, 64..128, 384..448, 768..832],
            "changes far apart"
        );
        let mut fixture = Fixture::new(&long_between_short(), true);
        touched(&fixture);
        fixture.renew(&[(100, 611)]);
        assert_eq!(
            chunk_lines(&fixture),
            [0..64, 768..832],
            "as many lines as are compared"
        );
        fixture.renew(&[(100, 612)]);
        assert!(
            chunk_lines(&fixture).is_empty(),
            "more lines than are compared"
        );
        let mut fixture = Fixture::new(&long_between_short(), true);
        touched(&fixture);
        fixture.renew(&[(0, 0), (0, 0)]);
        assert_eq!(chunk_lines(&fixture), [64..128, 384..448, 768..832]);
    }

    #[test]
    fn a_new_tree_after_one_the_edges_never_saw_drops_every_chunk() {
        let mut fixture = Fixture::new(&functions(14), true);
        fixture.touch(0..300);
        let (kept, built) = (fixture.kept(), fixture.edges.borrow().built);
        fixture.reparse();
        assert_eq!(fixture.kept(), kept, "the same text");
        fixture.touch(0..300);
        assert_eq!(fixture.edges.borrow().built, built);
        let syntax = fixture.syntax.as_ref().unwrap_or_else(|| panic!("a tree"));
        for (version, tree) in [
            (fixture.version, Some(u64::MAX)),
            (fixture.version + 5, syntax.tree().map(Tree::id)),
        ] {
            fixture.touch(0..300);
            fixture
                .edges
                .borrow_mut()
                .reparsed(syntax, &fixture.text, 4, version, tree, Some(&[]));
            assert_eq!(fixture.kept(), 0, "version {version}, tree {tree:?}");
        }
    }

    #[test]
    fn an_indent_change_on_lines_never_read_keeps_the_chunks_around_it() {
        let source = format!("a:\n{}c\n", "    b\n".repeat(300));
        let mut fixture = Fixture::new(&source, false);
        fixture.touch(0..64);
        let at = fixture.text.line_to_char(200);
        fixture.edit(vec![Edit::insert(at, "    ")]);
        assert_eq!(fixture.kept(), 1, "deeper");
        fixture.assert_fresh("line 200 deeper");
        let away: Vec<Range<usize>> = chunk_lines(&fixture)
            .into_iter()
            .filter(|lines| !lines.contains(&200) && lines.start != 201)
            .collect();
        assert_ne!(away, Vec::<Range<usize>>::new());
        fixture.edit(vec![Edit::delete(at, at + 4)]);
        assert_eq!(chunk_lines(&fixture), away, "back");
        fixture.assert_fresh("line 200 back");
    }

    #[test]
    fn an_indent_change_keeps_chunks_of_blocks_around_and_beside_it() {
        let source = format!(
            "{}a:\n{}{}",
            "x:\n    y\n".repeat(30),
            "    b\n".repeat(300),
            "z:\n    w\n".repeat(30)
        );
        let mut fixture = Fixture::new(&source, false);
        for start in [0, 256, 384] {
            fixture.touch(start..start + 64);
        }
        let at = fixture.text.line_to_char(200);
        fixture.edit(vec![Edit::insert(at, "    ")]);
        assert_eq!(chunk_lines(&fixture), [0..64, 256..320, 384..448]);
        fixture.assert_fresh("line 200 deeper");
    }
}

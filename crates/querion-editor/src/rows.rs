use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops;
use std::sync::Arc;

use querion_core::RopeSlice;
use querion_core::line_table::LineTable;

use crate::code_block::BlockEdges;
use crate::inlays::Inlays;
use crate::markup::{Role, RoleSpan};
use crate::wrap::{self, LineInlay, Measure, WrapCache};

/// The units of one row: heights in a view count quarter rows, so gaps
/// stay whole numbers.
pub const ROW_UNITS: usize = 4;

/// Lines whose breaks a `ViewRows` keeps before it starts over.
const KEPT_LINES: usize = 4096;

/// The most gap units of blocks ending and starting between two rows;
/// a separator between siblings adds one.
pub const MAX_GAP: usize = 2;

/// One read-only row a view shows between lines: not text of the
/// document, it has no line number and never holds a cursor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VirtualRow {
    pub text: String,
    /// Bytes of `text` drawn in a role other than `Text`, sorted and not
    /// overlapping.
    pub spans: Vec<RoleSpan>,
    /// Drawn across the row under its text.
    pub background: Option<Role>,
    /// Bytes of `text` with their role's background under them, over
    /// the row's, sorted and not overlapping.
    pub marks: Vec<RoleSpan>,
    /// Lines drawn over spaces of `text`, sorted by byte.
    pub guides: Vec<RowGuide>,
}

impl VirtualRow {
    /// The text with each guide drawn as box-drawing characters over its
    /// spaces: how the row reads as plain text.
    #[must_use]
    pub fn sketch(&self) -> String {
        let mut out = String::with_capacity(self.text.len());
        let mut at = 0;
        for guide in &self.guides {
            let Some(rest) = self.text.get(guide.byte..) else {
                continue;
            };
            if guide.byte < at {
                continue;
            }
            out.push_str(&self.text[at..guide.byte]);
            let drawn = guide.guide.connector();
            let cells = drawn.chars().count().min(rest.chars().count());
            out.extend(drawn.chars().take(cells));
            at = guide.byte + rest.chars().take(cells).map(char::len_utf8).sum::<usize>();
        }
        out.push_str(&self.text[at.min(self.text.len())..]);
        out
    }
}

/// One part of a tree's lines in a row, two cells wide, its line down
/// the middle of the first cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Guide {
    /// A line the full height of the row.
    Through,
    /// Nothing: the ancestor's last child is above.
    Past,
    /// The line the full height and one from its middle to the end of
    /// the second cell.
    Middle,
    /// The line from the top, turned with a rounded corner at the
    /// middle to the end of the second cell.
    Last,
}

impl Guide {
    /// The part as a tree row's box-drawing text.
    #[must_use]
    pub const fn sketch(self) -> &'static str {
        match self {
            Self::Through => "│ ",
            Self::Past => "  ",
            Self::Middle => "├╴",
            Self::Last => "└╴",
        }
    }

    /// The part as a diagnostic connector's box-drawing text.
    #[must_use]
    pub const fn connector(self) -> &'static str {
        match self {
            Self::Through => "│",
            Self::Past => " ",
            Self::Middle => "├─",
            Self::Last => "└─",
        }
    }
}

/// A guide drawn over a virtual row from the cell at `byte` of its text,
/// in `role`'s color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowGuide {
    pub byte: usize,
    pub guide: Guide,
    pub role: Role,
}

/// Virtual rows shown above `line`; `line` at or past the text's line
/// count shows them after the last line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub line: usize,
    pub rows: Vec<VirtualRow>,
}

/// Who gave a view's blocks; each source replaces only its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BlockSource {
    /// Tests and benchmarks; no feature sets it.
    Test,
    /// The diagnostics of the line above, first so they touch it.
    Diagnostics,
    /// The lines at `HEAD` of the changed hunks, with the inline changes
    /// shown.
    GitDiff,
}

/// Where a view's first shown row is: row `skip` of the block above
/// `line`, then of the line's own rows, its last row when `skip` is
/// past them. Tops of one text and its rows order as their rows do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Top {
    pub line: usize,
    pub skip: usize,
}

impl Top {
    #[must_use]
    pub const fn line(line: usize) -> Self {
        Self { line, skip: 0 }
    }

    /// The line kept at or before `last`.
    #[must_use]
    pub fn min_line(self, last: usize) -> Self {
        Self {
            line: self.line.min(last),
            ..self
        }
    }
}

/// What a screen row of a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewRow {
    /// Row `part` of `line`, 0 unless the line wraps.
    Line { line: usize, part: usize },
    /// Row `index` of the blocks above `line`; `line` is the line count
    /// for rows after the last line.
    Virtual { line: usize, index: usize },
}

/// A view's blocks by source and the rows they make with the text's
/// lines. Every query takes the text's line count, so an edit needs no
/// rebuild; blocks past the last line show after it.
#[derive(Debug, Clone, Default)]
pub struct RowMap {
    generation: u64,
    /// Sorted by line, one per line, none empty.
    blocks: Vec<Block>,
    /// The virtual rows of the blocks before each one, and all of them
    /// last.
    before: Vec<usize>,
    /// Each block's first row when the text reaches its line.
    starts: Vec<usize>,
    sources: BTreeMap<BlockSource, Vec<Block>>,
}

impl RowMap {
    /// The map with `source`'s blocks replaced by `blocks`, its
    /// generation `generation`.
    pub(crate) fn with(&self, source: BlockSource, blocks: Vec<Block>, generation: u64) -> Self {
        let mut sources = self.sources.clone();
        sources.insert(source, blocks);
        sources.retain(|_, blocks| !blocks.is_empty());
        let mut all: Vec<Block> = sources
            .values()
            .flatten()
            .filter(|block| !block.rows.is_empty())
            .cloned()
            .collect();
        all.sort_by_key(|block| block.line);
        let mut blocks: Vec<Block> = Vec::with_capacity(all.len());
        for block in all {
            match blocks.last_mut() {
                Some(last) if last.line == block.line => last.rows.extend(block.rows),
                _ => blocks.push(block),
            }
        }
        let mut before = Vec::with_capacity(blocks.len() + 1);
        let mut starts = Vec::with_capacity(blocks.len());
        let mut rows = 0;
        for block in &blocks {
            before.push(rows);
            starts.push(block.line + rows);
            rows += block.rows.len();
        }
        before.push(rows);
        Self {
            generation,
            blocks,
            before,
            starts,
            sources,
        }
    }

    /// Raised by every change of the blocks.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Every source's blocks, merged per line in line order.
    #[must_use]
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    fn virtual_rows(&self) -> usize {
        self.before.last().copied().unwrap_or_default()
    }

    /// The virtual rows above lines before `line`, for `line` up to
    /// `lines`.
    fn above(&self, line: usize) -> usize {
        self.before
            .get(self.blocks.partition_point(|block| block.line < line))
            .copied()
            .unwrap_or_default()
    }

    /// The rows of the text and its blocks.
    #[must_use]
    pub fn total(&self, lines: usize) -> usize {
        lines + self.virtual_rows()
    }

    /// The rows of the blocks above `line`.
    #[must_use]
    pub fn block_len(&self, line: usize, lines: usize) -> usize {
        let line = line.min(lines);
        let end = if line >= lines {
            self.virtual_rows()
        } else {
            self.above(line + 1)
        };
        end - self.above(line)
    }

    /// The first row of the block above `line`; the line's row without
    /// one.
    #[must_use]
    pub fn block_start(&self, line: usize, lines: usize) -> usize {
        let line = line.min(lines);
        line + self.above(line)
    }

    /// The row of `line`, after its block.
    #[must_use]
    pub fn row_of(&self, line: usize, lines: usize) -> usize {
        self.block_start(line, lines) + self.block_len(line, lines)
    }

    /// What `row` shows; `None` past the last row.
    #[must_use]
    pub fn at(&self, row: usize, lines: usize) -> Option<ViewRow> {
        let inside = self.blocks.partition_point(|block| block.line < lines);
        let tail = lines + self.before.get(inside).copied().unwrap_or_default();
        if row >= tail {
            return (row < self.total(lines)).then_some(ViewRow::Virtual {
                line: lines,
                index: row - tail,
            });
        }
        let found = self.starts[..inside].partition_point(|&start| start <= row);
        let Some(i) = found.checked_sub(1) else {
            return Some(ViewRow::Line { line: row, part: 0 });
        };
        let start = self.starts[i];
        if row < start + self.blocks[i].rows.len() {
            Some(ViewRow::Virtual {
                line: self.blocks[i].line,
                index: row - start,
            })
        } else {
            Some(ViewRow::Line {
                line: row - self.before[i + 1],
                part: 0,
            })
        }
    }

    /// Row `index` of the blocks above `line`.
    #[must_use]
    pub fn virtual_row(&self, line: usize, index: usize, lines: usize) -> Option<&VirtualRow> {
        if line >= lines {
            let first = self.blocks.partition_point(|block| block.line < lines);
            return self.blocks[first..]
                .iter()
                .flat_map(|block| &block.rows)
                .nth(index);
        }
        let at = self
            .blocks
            .binary_search_by_key(&line, |block| block.line)
            .ok()?;
        self.blocks[at].rows.get(index)
    }

    /// The first line at or below `row`.
    #[must_use]
    pub fn line_from(&self, row: usize, lines: usize) -> Option<usize> {
        match self.at(row, lines)? {
            ViewRow::Line { line, .. } => Some(line),
            ViewRow::Virtual { line, .. } => (line < lines).then_some(line),
        }
    }

    /// The last line at or above `row`; the last line past the last row.
    #[must_use]
    pub fn line_until(&self, row: usize, lines: usize) -> Option<usize> {
        match self.at(row, lines) {
            Some(ViewRow::Line { line, .. }) => Some(line),
            Some(ViewRow::Virtual { line, .. }) => line.checked_sub(1),
            None => lines.checked_sub(1),
        }
    }

    /// The row `top` shows first, within the rows.
    #[must_use]
    pub fn top_row(&self, top: Top, lines: usize) -> usize {
        let line = top.line.min(lines);
        let row = self.block_start(line, lines) + top.skip.min(self.block_len(line, lines));
        row.min(self.total(lines).saturating_sub(1))
    }

    /// The `Top` that shows `row` first.
    #[must_use]
    pub fn top_at(&self, row: usize, lines: usize) -> Top {
        let row = row.min(self.total(lines).saturating_sub(1));
        match self.at(row, lines) {
            Some(ViewRow::Line { line, .. }) => Top {
                line,
                skip: self.block_len(line, lines),
            },
            Some(ViewRow::Virtual { line, index }) => Top { line, skip: index },
            None => Top::line(0),
        }
    }

    /// `count` rows from `top`, fewer at the end.
    pub fn rows_from(
        &self,
        top: usize,
        count: usize,
        lines: usize,
    ) -> impl Iterator<Item = ViewRow> {
        (top..top.saturating_add(count)).map_while(move |row| self.at(row, lines))
    }
}

/// How a view wraps its lines: the measure with its generation, the
/// text width in logical pixels, the view's cache and the document's
/// inlays, which take room on their rows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Wrap<'a> {
    pub(crate) measure: &'a Measure,
    pub(crate) generation: u64,
    pub(crate) width: f32,
    pub(crate) cache: &'a WrapCache,
    pub(crate) inlays: &'a Inlays,
}

/// A view's rows over its text: the blocks' rows and each line's rows,
/// one per line unless it wraps. Lines wrap when asked for, so walks
/// cost the rows they cross, not the text's size.
#[derive(Debug, Clone)]
pub struct ViewRows<'a> {
    map: &'a RowMap,
    text: RopeSlice<'a>,
    lines: usize,
    wrap: Option<Wrap<'a>>,
    /// Where code blocks start and end, when the view leaves gaps there.
    edges: Option<BlockEdges<'a>>,
    /// The offsets of the lines a walk will cross, when known.
    table: Option<LineTable<'a>>,
    /// The breaks of each line asked for.
    kept: RefCell<BTreeMap<usize, Arc<[usize]>>>,
}

impl<'a> ViewRows<'a> {
    pub(crate) fn new(map: &'a RowMap, text: RopeSlice<'a>, wrap: Option<Wrap<'a>>) -> Self {
        Self {
            map,
            text,
            lines: text.len_lines(),
            wrap,
            edges: None,
            table: None,
            kept: RefCell::default(),
        }
    }

    /// The rows with the offsets of `lines` read in one pass over the
    /// text, for walks that cross them.
    #[must_use]
    pub fn with_lines(mut self, lines: ops::Range<usize>) -> Self {
        self.table = Some(LineTable::new(self.text, lines));
        self
    }

    /// The rows with gaps where `edges`' blocks start and end.
    #[must_use]
    pub(crate) const fn with_edges(mut self, edges: BlockEdges<'a>) -> Self {
        self.edges = Some(edges);
        self
    }

    /// The gap above the row at `top`, in units: one per code block
    /// whose last row is the row before and one per block whose first
    /// line starts at the row (after its virtual rows), at most
    /// [`MAX_GAP`], at least one of each kind when both are there,
    /// and one more between them when the outermost of each have one
    /// depth and no virtual rows part them. Returned as the units of
    /// the blocks ending, the separator, and those starting; none
    /// inside a wrapped line or without gaps. The first row on screen
    /// does not show its own gap.
    #[must_use]
    pub fn gap(&self, top: Top) -> (usize, usize, usize) {
        let Some(edges) = self.edges else {
            return (0, 0, 0);
        };
        if top.line > self.lines {
            return (0, 0, 0);
        }
        let block = self.map.block_len(top.line, self.lines);
        let at_start = top.skip == 0;
        let at_line = top.line < self.lines && top.skip == block;
        if !at_start && !at_line {
            return (0, 0, 0);
        }
        let (ends, siblings, starts) = edges.at(top.line);
        let ends = if at_start { ends } else { 0 };
        let starts = if at_line { starts } else { 0 };
        let ends = ends.min(MAX_GAP - starts.min(1));
        let starts = starts.min(MAX_GAP - ends);
        let between = usize::from(siblings && ends > 0 && starts > 0);
        (ends, between, starts)
    }

    /// The units of the row at `top` with the gap above it.
    #[must_use]
    pub fn units(&self, top: Top) -> usize {
        let (ends, between, starts) = self.gap(top);
        ROW_UNITS + ends + between + starts
    }

    /// The units the rows from `from` to `to` take with `from` first on
    /// screen, whose own gap is not shown; 0 when `to` is above `from`.
    #[must_use]
    pub fn units_between(&self, from: Top, to: Top) -> usize {
        let (mut at, to) = (self.clamp(from), self.clamp(to));
        if at > to {
            return 0;
        }
        let mut units = ROW_UNITS;
        while at < to {
            let next = self.forward(at, 1);
            if next == at {
                break;
            }
            units += self.units(next);
            at = next;
        }
        units
    }

    /// The last row from `from` that fits in `units` with `from` first
    /// on screen; `from` itself at least.
    #[must_use]
    pub fn forward_units(&self, from: Top, units: usize) -> Top {
        if self.edges.is_none() {
            return self.forward(from, (units / ROW_UNITS).saturating_sub(1));
        }
        let mut at = self.clamp(from);
        let mut used = ROW_UNITS;
        loop {
            let next = self.forward(at, 1);
            if next == at {
                return at;
            }
            used += self.units(next);
            if used > units {
                return at;
            }
            at = next;
        }
    }

    /// The first row up from `to` that, first on screen, shows the rows
    /// down to `to` in `units`; `to` itself at least.
    #[must_use]
    pub fn backward_units(&self, to: Top, units: usize) -> Top {
        if self.edges.is_none() {
            return self.backward(to, (units / ROW_UNITS).saturating_sub(1));
        }
        let mut at = self.clamp(to);
        let mut used = ROW_UNITS;
        loop {
            let next = self.backward(at, 1);
            if next == at {
                return at;
            }
            used += self.units(at);
            if used > units {
                return at;
            }
            at = next;
        }
    }

    /// The rows from `top` that fit `height` rows of a view with their
    /// gaps, at least one when `height` is not 0.
    #[must_use]
    pub fn fitting(&self, top: Top, height: usize) -> usize {
        if height == 0 {
            return 0;
        }
        let top = self.clamp(top);
        let bottom = self.forward_units(top, height * ROW_UNITS);
        self.distance(top, bottom, height).unwrap_or(height) + 1
    }

    /// Whether lines wrap.
    #[must_use]
    pub const fn wraps(&self) -> bool {
        self.wrap.is_some()
    }

    #[must_use]
    pub const fn map(&self) -> &'a RowMap {
        self.map
    }

    #[must_use]
    pub const fn lines(&self) -> usize {
        self.lines
    }

    #[must_use]
    pub const fn text(&self) -> RopeSlice<'a> {
        self.text
    }

    /// The char offsets from `line`'s start where its rows after the
    /// first start; none when it does not wrap.
    #[must_use]
    pub fn breaks(&self, line: usize) -> Arc<[usize]> {
        let Some(wrap) = self.wrap.filter(|_| line < self.lines) else {
            return Arc::default();
        };
        if let Some(breaks) = self.kept.borrow().get(&line) {
            return Arc::clone(breaks);
        }
        let content = self.content(line);
        let inlays: Vec<LineInlay<'_>> = if wrap.inlays.is_empty() {
            Vec::new()
        } else {
            let start = self.line_start(line);
            wrap.inlays
                .between(start, start + content.len_chars() + 1)
                .into_iter()
                .map(|inlay| (inlay.pos - start, inlay.affinity, inlay.content.text()))
                .collect()
        };
        let breaks = wrap.cache.breaks(
            content,
            &inlays,
            wrap.width,
            (wrap.measure, wrap.generation),
        );
        let mut kept = self.kept.borrow_mut();
        if kept.len() >= KEPT_LINES {
            kept.clear();
        }
        kept.insert(line, Arc::clone(&breaks));
        breaks
    }

    fn line_start(&self, line: usize) -> usize {
        match self.table.as_ref().and_then(|table| table.get(line)) {
            Some(span) => span.start,
            None => self.text.line_to_char(line),
        }
    }

    fn content(&self, line: usize) -> RopeSlice<'a> {
        if let Some(table) = &self.table
            && let Some(span) = table.get(line)
        {
            return table.content(span);
        }
        let start = self.text.line_to_char(line);
        self.text.slice(start..start + self.content_len(line))
    }

    /// The chars of `line` without its break; 0 for the line count.
    fn content_len(&self, line: usize) -> usize {
        if line >= self.lines {
            return 0;
        }
        match self.table.as_ref().and_then(|table| table.get(line)) {
            Some(span) => span.len(),
            None => querion_core::position::line_content_len(self.text, line).unwrap_or_default(),
        }
    }

    /// The rows of `line`; 0 for the line count.
    #[must_use]
    pub fn parts(&self, line: usize) -> usize {
        if line >= self.lines {
            0
        } else if self.wrap.is_none() {
            1
        } else {
            self.breaks(line).len() + 1
        }
    }

    /// The char offsets of row `part` of `line` from the line's start,
    /// its content end after the last row.
    #[must_use]
    pub fn span(&self, line: usize, part: usize) -> (usize, usize) {
        let breaks = self.breaks(line);
        let len = self.content_len(line);
        let start = part
            .checked_sub(1)
            .and_then(|at| breaks.get(at))
            .copied()
            .unwrap_or_default();
        let end = breaks.get(part).copied().unwrap_or(len);
        (start.min(len), end.min(len))
    }

    /// The row of `line` that holds the char offset `offset` from the
    /// line's start.
    #[must_use]
    pub fn part_of(&self, line: usize, offset: usize) -> usize {
        self.breaks(line).partition_point(|&at| at <= offset)
    }

    /// The row holding the char `pos`.
    #[must_use]
    pub fn row_of_pos(&self, pos: usize) -> Top {
        let pos = pos.min(self.text.len_chars());
        let line = self.text.char_to_line(pos);
        let part = self.part_of(line, pos - self.text.line_to_char(line));
        self.line_row(line, part)
    }

    /// Row `part` of `line`.
    #[must_use]
    pub fn line_row(&self, line: usize, part: usize) -> Top {
        Top {
            line,
            skip: self.map.block_len(line, self.lines) + part,
        }
    }

    /// The rows above `line` and of it.
    fn group(&self, line: usize) -> usize {
        self.map.block_len(line, self.lines) + self.parts(line)
    }

    /// The first row.
    #[must_use]
    pub const fn first(&self) -> Top {
        Top { line: 0, skip: 0 }
    }

    /// The last row.
    #[must_use]
    pub fn last(&self) -> Top {
        let tail = self.map.block_len(self.lines, self.lines);
        if tail > 0 {
            return Top {
                line: self.lines,
                skip: tail - 1,
            };
        }
        let line = self.lines.saturating_sub(1);
        Top {
            line,
            skip: self.group(line).saturating_sub(1),
        }
    }

    /// `top` moved onto a row: its line at most the line count, its
    /// skip inside its rows.
    #[must_use]
    pub fn clamp(&self, top: Top) -> Top {
        let line = top.line.min(self.lines);
        let group = self.group(line);
        if group == 0 {
            return self.last();
        }
        Top {
            line,
            skip: top.skip.min(group - 1),
        }
    }

    /// What the row at `top` shows.
    #[must_use]
    pub fn at(&self, top: Top) -> ViewRow {
        let block = self.map.block_len(top.line, self.lines);
        if top.skip < block {
            ViewRow::Virtual {
                line: top.line,
                index: top.skip,
            }
        } else {
            ViewRow::Line {
                line: top.line,
                part: top.skip - block,
            }
        }
    }

    /// The row `n` rows below `from`, the last one past it.
    #[must_use]
    pub fn forward(&self, from: Top, n: usize) -> Top {
        let mut at = self.clamp(from);
        let mut n = n;
        loop {
            let room = self.group(at.line) - 1 - at.skip;
            if n <= room {
                at.skip += n;
                return at;
            }
            n -= room + 1;
            if at.line >= self.lines {
                at.skip += room;
                return at;
            }
            at = Top {
                line: at.line + 1,
                skip: 0,
            };
            if self.group(at.line) == 0 {
                return self.last();
            }
        }
    }

    /// The row `n` rows above `from`, the first one past it.
    #[must_use]
    pub fn backward(&self, from: Top, n: usize) -> Top {
        let mut at = self.clamp(from);
        let mut n = n;
        loop {
            if n <= at.skip {
                at.skip -= n;
                return at;
            }
            n -= at.skip + 1;
            if at.line == 0 {
                return self.first();
            }
            at.line -= 1;
            at.skip = self.group(at.line) - 1;
        }
    }

    /// The rows from `from` to `to`, when `to` is at most `limit` rows
    /// below it.
    #[must_use]
    pub fn distance(&self, from: Top, to: Top, limit: usize) -> Option<usize> {
        let (mut at, to) = (self.clamp(from), self.clamp(to));
        let mut rows = 0;
        while at < to {
            if at.line == to.line {
                rows += to.skip - at.skip;
                break;
            }
            rows += self.group(at.line) - at.skip;
            if rows > limit {
                return None;
            }
            at = Top {
                line: at.line + 1,
                skip: 0,
            };
        }
        (at <= to && rows <= limit).then_some(rows)
    }

    /// `count` rows from `top`, fewer at the end.
    #[must_use]
    pub fn rows_from(&self, top: Top, count: usize) -> Vec<ViewRow> {
        let mut out = Vec::with_capacity(count.min(1024));
        if count == 0 {
            return out;
        }
        let mut at = self.clamp(top);
        let last = self.last();
        loop {
            out.push(self.at(at));
            if out.len() == count || at >= last {
                return out;
            }
            at = self.forward(at, 1);
        }
    }

    /// The first text row at or below `from`, not past `to`.
    #[must_use]
    pub fn text_row_from(&self, from: Top, to: Top) -> Option<Top> {
        let mut at = self.clamp(from);
        let to = self.clamp(to);
        while at <= to {
            if matches!(self.at(at), ViewRow::Line { .. }) {
                return Some(at);
            }
            let next = self.forward(at, 1);
            if next == at {
                return None;
            }
            at = next;
        }
        None
    }

    /// The last text row at or above `from`, not before `to`.
    #[must_use]
    pub fn text_row_until(&self, from: Top, to: Top) -> Option<Top> {
        let mut at = self.clamp(from);
        let to = self.clamp(to);
        while at >= to {
            if matches!(self.at(at), ViewRow::Line { .. }) {
                return Some(at);
            }
            let next = self.backward(at, 1);
            if next == at {
                return None;
            }
            at = next;
        }
        None
    }

    /// The text row `n` text rows from `(line, part)`, down when
    /// `down`, the first or last one past the text's ends.
    #[must_use]
    pub fn text_rows_from(
        &self,
        (line, part): (usize, usize),
        n: usize,
        down: bool,
    ) -> (usize, usize) {
        let (mut line, mut part) = (line.min(self.lines.saturating_sub(1)), part);
        part = part.min(self.parts(line).saturating_sub(1));
        for _ in 0..n {
            if down {
                if part + 1 < self.parts(line) {
                    part += 1;
                } else if line + 1 < self.lines {
                    line += 1;
                    part = 0;
                } else {
                    break;
                }
            } else if part > 0 {
                part -= 1;
            } else if line > 0 {
                line -= 1;
                part = self.parts(line) - 1;
            } else {
                break;
            }
        }
        (line, part)
    }

    /// The x of the char `pos` from the start of its row, in logical
    /// pixels; `None` without wrapping.
    #[must_use]
    pub fn x_of(&self, pos: usize) -> Option<f32> {
        let wrap = self.wrap?;
        let pos = pos.min(self.text.len_chars());
        let line = self.text.char_to_line(pos);
        let offset = pos - self.text.line_to_char(line);
        let (start, _) = self.span(line, self.part_of(line, offset));
        Some(wrap::x_at(self.content(line), start, offset, wrap.measure))
    }

    /// The char of row `part` of `line` under `x` pixels from the row's
    /// start: the grapheme holding it, the row's last one right of its
    /// text, the content end on the line's last row; `None` without
    /// wrapping.
    #[must_use]
    pub fn pos_at_x(&self, line: usize, part: usize, x: f32) -> Option<usize> {
        let wrap = self.wrap?;
        let line = line.min(self.lines.saturating_sub(1));
        let (start, end) = self.span(line, part);
        let last = part + 1 >= self.parts(line);
        let offset = wrap::offset_at(self.content(line), (start, end), x, last, wrap.measure);
        Some(self.text.line_to_char(line) + offset)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::Rope;

    use super::*;

    fn rows(n: usize) -> Vec<VirtualRow> {
        (0..n)
            .map(|i| VirtualRow {
                text: format!("v{i}"),
                ..VirtualRow::default()
            })
            .collect()
    }

    fn map(blocks: &[(usize, usize)]) -> RowMap {
        let blocks = blocks
            .iter()
            .map(|&(line, n)| Block {
                line,
                rows: rows(n),
            })
            .collect();
        RowMap::default().with(BlockSource::Test, blocks, 1)
    }

    #[test]
    fn rows_interleave_blocks_and_lines() {
        let map = map(&[(0, 1), (2, 2), (9, 1)]);
        let lines = 4;
        let all: Vec<ViewRow> = map.rows_from(0, 100, lines).collect();
        assert_eq!(
            all,
            [
                ViewRow::Virtual { line: 0, index: 0 },
                ViewRow::Line { line: 0, part: 0 },
                ViewRow::Line { line: 1, part: 0 },
                ViewRow::Virtual { line: 2, index: 0 },
                ViewRow::Virtual { line: 2, index: 1 },
                ViewRow::Line { line: 2, part: 0 },
                ViewRow::Line { line: 3, part: 0 },
                ViewRow::Virtual { line: 4, index: 0 },
            ]
        );
        assert_eq!(map.total(lines), 8);
        assert_eq!(map.row_of(2, lines), 5);
        assert_eq!(map.block_start(2, lines), 3);
        assert_eq!(map.block_len(2, lines), 2);
        assert_eq!(map.block_len(4, lines), 1);
        assert_eq!(map.at(8, lines), None);
        assert_eq!(
            map.virtual_row(2, 1, lines).map(|r| r.text.as_str()),
            Some("v1")
        );
        assert_eq!(
            map.virtual_row(4, 0, lines).map(|r| r.text.as_str()),
            Some("v0")
        );
        assert_eq!(map.virtual_row(1, 0, lines), None);
    }

    #[test]
    fn blocks_of_one_line_merge_and_empty_ones_drop() {
        let map = map(&[(3, 1), (1, 0), (3, 2)]);
        assert_eq!(map.blocks().len(), 1);
        assert_eq!(map.block_len(3, 10), 3);
        assert_eq!(map.total(10), 13);
        assert!(map.with(BlockSource::Test, Vec::new(), 2).is_empty());
    }

    #[test]
    fn tops_round_trip_through_rows() {
        let map = map(&[(2, 3)]);
        let lines = 5;
        assert_eq!(map.top_row(Top::line(2), lines), 2);
        assert_eq!(map.top_row(Top { line: 2, skip: 1 }, lines), 3);
        assert_eq!(map.top_row(Top { line: 2, skip: 9 }, lines), 5);
        assert_eq!(map.top_at(5, lines), Top { line: 2, skip: 3 });
        assert_eq!(map.top_at(3, lines), Top { line: 2, skip: 1 });
        assert_eq!(map.top_at(99, lines), Top { line: 4, skip: 0 });
        assert_eq!(
            RowMap::default().top_row(Top { line: 2, skip: 4 }, lines),
            2
        );
    }

    #[test]
    fn lines_around_rows() {
        let map = map(&[(2, 3), (5, 1)]);
        let lines = 5;
        assert_eq!(map.line_from(2, lines), Some(2));
        assert_eq!(map.line_from(7, lines), Some(4));
        assert_eq!(map.line_from(8, lines), None);
        assert_eq!(map.line_until(3, lines), Some(1));
        assert_eq!(map.line_until(1, lines), Some(1));
        assert_eq!(map.line_until(99, lines), Some(4));
    }

    static NO_INLAYS: Inlays = Inlays::NONE;

    fn wrap<'a>(measure: &'a Measure, cache: &'a WrapCache, cells: usize) -> Wrap<'a> {
        #[allow(clippy::cast_precision_loss)]
        let width = cells as f32 * 10.0 + 1.0;
        Wrap {
            measure,
            generation: 1,
            width,
            cache,
            inlays: &NO_INLAYS,
        }
    }

    fn assert_same_rows(a: &ViewRows<'_>, b: &ViewRows<'_>) -> Result<(), TestCaseError> {
        let lines = a.lines();
        for line in 0..=lines {
            prop_assert_eq!(a.parts(line), b.parts(line), "line {}", line);
            for part in 0..=a.parts(line) {
                prop_assert_eq!(a.span(line, part), b.span(line, part), "line {}", line);
            }
            for offset in 0..12 {
                prop_assert_eq!(a.part_of(line, offset), b.part_of(line, offset));
            }
        }
        let mut at = a.first();
        for _ in 0..=a.map().total(lines) * 4 {
            prop_assert_eq!(a.forward(at, 1), b.forward(at, 1));
            prop_assert_eq!(a.backward(at, 2), b.backward(at, 2));
            let next = a.forward(at, 1);
            if next == at {
                break;
            }
            at = next;
        }
        let chars = a.text().len_chars();
        for pos in (0..=chars).step_by(1 + chars / 100) {
            prop_assert_eq!(a.x_of(pos), b.x_of(pos), "pos {}", pos);
        }
        Ok(())
    }

    fn long_text(seed: u64, lines: usize) -> String {
        let parts = ["a", " ", "日", "👍", "bb", "\t"];
        let mut seed = seed;
        let mut text = String::new();
        for _ in 0..lines {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let len = usize::try_from(seed >> 56).expect("a short line");
            for i in 0..len {
                text.push_str(parts[(i * 7 + len) % parts.len()]);
            }
            text.push_str(if seed >> 63 == 0 { "\n" } else { "\r\n" });
        }
        text
    }

    #[test]
    fn rows_from_a_line_table_equal_those_from_the_rope_across_chunks() {
        let text = long_text(11, 120);
        let rope = Rope::from_str(&text);
        assert!(rope.chunks().count() > 10);
        let measure = Measure::cells(10.0, 4);
        let blocks = map(&[(0, 1), (7, 2), (50, 1), (500, 2)]);
        let lines = rope.len_lines();
        for cells in [3, 17, 80] {
            for range in [0..lines, 5..40, lines - 3..lines + 5, 60..61] {
                let (one, two) = (WrapCache::default(), WrapCache::default());
                let rope_rows =
                    ViewRows::new(&blocks, rope.slice(..), Some(wrap(&measure, &one, cells)));
                let table_rows =
                    ViewRows::new(&blocks, rope.slice(..), Some(wrap(&measure, &two, cells)))
                        .with_lines(range.clone());
                assert_same_rows(&rope_rows, &table_rows).expect("same rows");
            }
            let unwrapped = ViewRows::new(&blocks, rope.slice(..), None).with_lines(0..lines);
            assert_same_rows(&ViewRows::new(&blocks, rope.slice(..), None), &unwrapped)
                .expect("same rows");
        }
    }

    #[test]
    fn a_line_is_looked_up_once_per_view_rows() {
        let text = long_text(3, 40);
        let rope = Rope::from_str(&text);
        let measure = Measure::cells(10.0, 4);
        let cache = WrapCache::default();
        let blocks = map(&[(2, 1)]);
        let rows = ViewRows::new(&blocks, rope.slice(..), Some(wrap(&measure, &cache, 9)))
            .with_lines(0..20);
        let lines = rope.len_lines();
        for line in 0..lines {
            let _ = rows.span(line, 0);
            let _ = rows.parts(line);
            let _ = rows.part_of(line, 3);
        }
        let _ = rows.forward(rows.first(), usize::MAX / 2);
        let _ = rows.backward(rows.last(), usize::MAX / 2);
        assert_eq!(
            cache.lookups.load(std::sync::atomic::Ordering::Relaxed),
            lines
        );
    }

    proptest! {
        #[test]
        fn rows_from_a_line_table_equal_those_from_the_rope(
            text in "[a b日\t\r\n]{0,80}",
            cells in 1usize..12,
            from in 0usize..12,
            len in 0usize..12,
        ) {
            let rope = Rope::from_str(&text);
            let measure = Measure::cells(10.0, 4);
            let blocks = map(&[(1, 1), (3, 2)]);
            let (one, two) = (WrapCache::default(), WrapCache::default());
            let rope_rows = ViewRows::new(&blocks, rope.slice(..), Some(wrap(&measure, &one, cells)));
            let table_rows = ViewRows::new(&blocks, rope.slice(..), Some(wrap(&measure, &two, cells)))
                .with_lines(from..from + len);
            assert_same_rows(&rope_rows, &table_rows)?;
        }

        #[test]
        fn every_line_maps_back_and_rows_are_ordered(
            blocks in prop::collection::vec((0usize..40, 0usize..5), 0..12),
            lines in 1usize..40,
        ) {
            let map = map(&blocks);
            let all: Vec<ViewRow> = map.rows_from(0, usize::MAX, lines).collect();
            let virtual_rows: usize = blocks.iter().map(|b| b.1).sum();
            prop_assert_eq!(map.total(lines), lines + virtual_rows);
            prop_assert_eq!(all.len(), map.total(lines));
            for line in 0..lines {
                prop_assert_eq!(
                    map.at(map.row_of(line, lines), lines),
                    Some(ViewRow::Line { line, part: 0 })
                );
            }
            let key = |row: &ViewRow| match *row {
                ViewRow::Line { line, .. } => (line, 1, 0),
                ViewRow::Virtual { line, index } => (line, 0, index),
            };
            prop_assert!(all.windows(2).all(|pair| key(&pair[0]) < key(&pair[1])));
            for row in 0..map.total(lines) {
                prop_assert_eq!(map.top_row(map.top_at(row, lines), lines), row);
            }
        }
    }
}

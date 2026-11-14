use std::collections::BTreeMap;

use crate::markup::{Role, RoleSpan};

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
    /// The lines at `HEAD` of the changed hunks, with the inline changes
    /// shown.
    GitDiff,
}

/// Where a view's first shown row is: row `skip` of the block above
/// `line`, the line itself when `skip` is the block's length or more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
    Line(usize),
    /// Row `index` of the blocks above `line`; `line` is the line count
    /// for rows after the last line.
    Virtual {
        line: usize,
        index: usize,
    },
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
            return Some(ViewRow::Line(row));
        };
        let start = self.starts[i];
        if row < start + self.blocks[i].rows.len() {
            Some(ViewRow::Virtual {
                line: self.blocks[i].line,
                index: row - start,
            })
        } else {
            Some(ViewRow::Line(row - self.before[i + 1]))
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
            ViewRow::Line(line) => Some(line),
            ViewRow::Virtual { line, .. } => (line < lines).then_some(line),
        }
    }

    /// The last line at or above `row`; the last line past the last row.
    #[must_use]
    pub fn line_until(&self, row: usize, lines: usize) -> Option<usize> {
        match self.at(row, lines) {
            Some(ViewRow::Line(line)) => Some(line),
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
            Some(ViewRow::Line(line)) => Top {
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

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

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
                ViewRow::Line(0),
                ViewRow::Line(1),
                ViewRow::Virtual { line: 2, index: 0 },
                ViewRow::Virtual { line: 2, index: 1 },
                ViewRow::Line(2),
                ViewRow::Line(3),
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

    proptest! {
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
                prop_assert_eq!(map.at(map.row_of(line, lines), lines), Some(ViewRow::Line(line)));
            }
            let key = |row: &ViewRow| match *row {
                ViewRow::Line(line) => (line, 1, 0),
                ViewRow::Virtual { line, index } => (line, 0, index),
            };
            prop_assert!(all.windows(2).all(|pair| key(&pair[0]) < key(&pair[1])));
            for row in 0..map.total(lines) {
                prop_assert_eq!(map.top_row(map.top_at(row, lines), lines), row);
            }
        }
    }
}

//! Code blocks: the multi-line blocks around a view's lines, from the
//! grammar's `blocks.scm` or, without one, from indentation, each with
//! its nesting depth and the indentation of its first line.

use std::cell::RefCell;
use std::ops::{Range, RangeInclusive};
use std::sync::Arc;

use glyph_core::{Rope, RopeSlice};
use glyph_syntax::{Grammar, Syntax};

use crate::cursor::cursor_position;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::view::ViewId;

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
    /// Whether document views tint their blocks.
    pub fn set_code_blocks(&mut self, on: bool) {
        self.code_blocks = on;
    }

    #[must_use]
    pub const fn code_blocks_on(&self) -> bool {
        self.code_blocks
    }

    /// The cells between tab stops, for the indent of blocks.
    pub fn set_tab_width(&mut self, cells: u16) {
        self.tab_width = usize::from(cells.max(1));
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
        if !self.code_blocks || self.git_log_document() == Some(v.document) {
            return CodeBlocks::default();
        }
        let text = &doc.rope;
        let line = text.char_to_line(cursor_position(text.slice(..), v.selection.primary()));
        let away = (!lines.contains(&line)).then_some(line);
        let syntax = doc.syntax.as_ref();
        let grammar = syntax.map(Syntax::grammar);
        let tree = syntax.and_then(|syntax| syntax.tree().map(glyph_syntax::Tree::id));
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
        let edges = self.block_edges(v);
        let found = |window: Range<usize>| {
            let ranges = match edges
                .as_ref()
                .and_then(|edges| edges.ranges(window.clone()))
            {
                Some(ranges) => Some(ranges),
                None => block_lines(syntax, text, self.tab_width, window),
            };
            ranges.map_or_default(|ranges| levels(ranges, text.slice(..), self.tab_width))
        };
        let blocks: Arc<[CodeBlock]> = found(lines.clone()).into();
        let away = away.map(|at| (at, innermost(&found(at..at + 1), at).cloned()));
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
}

/// Lines one lookup of block edges covers, from a multiple of it.
const EDGE_CHUNK: usize = 64;

/// The chunks kept, the oldest dropped first.
const EDGE_CHUNKS_KEPT: usize = 8;

/// What block edges were found from: document, version, grammar, tree
/// and tab width.
type EdgesKey = (DocumentId, u64, Option<Grammar>, Option<u64>, usize);

/// The first and last lines of a document's blocks, found a chunk of
/// [`EDGE_CHUNK`] lines at a time: for each chunk, the sorted first
/// lines of the blocks overlapping it and their sorted last drawn
/// lines. A block whose last line is the first line of a block no
/// deeper (`} else {`) is drawn down to the line above, as that row is
/// the later block's; one whose last line is a deeper block's first is
/// left out, its end hidden under that block.
#[derive(Debug)]
pub(crate) struct Edges {
    key: EdgesKey,
    /// By chunk number, oldest first; a frame and its scrolling touch a
    /// few.
    chunks: Vec<(usize, Chunk)>,
}

/// The blocks overlapping one chunk and the line before it: their line
/// ranges, sorted first lines, sorted last drawn lines, and the sorted
/// lines where the outermost block ending above and the outermost one
/// starting there have one depth.
#[derive(Debug, Default)]
struct Chunk {
    ranges: Vec<RangeInclusive<usize>>,
    starts: Vec<usize>,
    ends: Vec<usize>,
    siblings: Vec<usize>,
}

/// Where a view's code blocks start and end, from the same blocks
/// `Editor::code_blocks` gives, kept in the editor while the text and
/// tree stay the same.
#[derive(Debug, Clone, Copy)]
pub struct BlockEdges<'a> {
    pub(crate) cache: &'a RefCell<Option<Edges>>,
    pub(crate) key: EdgesKey,
    pub(crate) syntax: Option<&'a Syntax>,
    pub(crate) text: &'a Rope,
    pub(crate) tab_width: usize,
}

impl BlockEdges<'_> {
    /// The blocks whose last drawn line is the one before `line`, those
    /// whose first line is `line`, and whether the outermost of each
    /// have one depth: siblings.
    pub(crate) fn at(&self, line: usize) -> (usize, bool, usize) {
        let count = |sorted: &[usize], at: usize| {
            sorted.partition_point(|&n| n <= at) - sorted.partition_point(|&n| n < at)
        };
        self.with_chunk(line / EDGE_CHUNK, |chunk| {
            let ends = line
                .checked_sub(1)
                .map_or(0, |above| count(&chunk.ends, above));
            let siblings = chunk.siblings.binary_search(&line).is_ok();
            (ends, siblings, count(&chunk.starts, line))
        })
    }

    /// The line ranges of the blocks overlapping `lines`, from the
    /// chunks, when the grammar's tree gives them: those do not depend
    /// on the lines asked, as blocks by indentation do.
    pub(crate) fn ranges(&self, lines: Range<usize>) -> Option<Vec<RangeInclusive<usize>>> {
        let syntax = self.syntax?;
        if !syntax.grammar().has_blocks() || syntax.tree().is_none() {
            return None;
        }
        let end = lines.end.min(self.text.len_lines());
        let mut out: Vec<RangeInclusive<usize>> = Vec::new();
        if lines.start >= end {
            return Some(out);
        }
        for chunk in lines.start / EDGE_CHUNK..=(end - 1) / EDGE_CHUNK {
            self.with_chunk(chunk, |chunk| {
                out.extend(
                    chunk
                        .ranges
                        .iter()
                        .filter(|range| *range.start() < end && *range.end() >= lines.start)
                        .cloned(),
                );
            });
        }
        out.sort_unstable_by(|a, b| a.start().cmp(b.start()).then(b.end().cmp(a.end())));
        out.dedup();
        Some(out)
    }

    fn with_chunk<T>(&self, at: usize, f: impl FnOnce(&Chunk) -> T) -> T {
        let mut cache = self.cache.borrow_mut();
        if cache.as_ref().is_none_or(|edges| edges.key != self.key) {
            *cache = Some(Edges {
                key: self.key,
                chunks: Vec::new(),
            });
        }
        let Some(edges) = cache.as_mut() else {
            return f(&Chunk::default());
        };
        let found = edges
            .chunks
            .iter()
            .position(|(n, _)| *n == at)
            .unwrap_or_else(|| {
                if edges.chunks.len() >= EDGE_CHUNKS_KEPT {
                    edges.chunks.remove(0);
                }
                edges.chunks.push((at, self.chunk(at)));
                edges.chunks.len() - 1
            });
        f(&edges.chunks[found].1)
    }

    /// The blocks overlapping chunk `chunk` and the line before it.
    fn chunk(&self, chunk: usize) -> Chunk {
        let start = chunk * EDGE_CHUNK;
        let window = start.saturating_sub(1)..start + EDGE_CHUNK;
        let mut ranges =
            block_lines(self.syntax, self.text, self.tab_width, window).unwrap_or_default();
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
        Chunk {
            ranges,
            starts,
            ends,
            siblings,
        }
    }
}

impl Editor {
    /// Where the view's code blocks start and end, for the gaps it
    /// leaves there; `None` when it draws no blocks.
    pub(crate) fn block_edges<'a>(&'a self, view: &crate::view::View) -> Option<BlockEdges<'a>> {
        if !self.code_blocks || self.git_log_document() == Some(view.document) {
            return None;
        }
        let doc = self.documents.get(&view.document)?;
        let syntax = doc.syntax.as_ref();
        let key = (
            view.document,
            doc.version,
            syntax.map(Syntax::grammar),
            syntax.and_then(|syntax| syntax.tree().map(glyph_syntax::Tree::id)),
            self.tab_width,
        );
        Some(BlockEdges {
            cache: &self.block_edges,
            key,
            syntax,
            text: &doc.rope,
            tab_width: self.tab_width,
        })
    }
}

/// The line ranges of the blocks overlapping `window`: from the grammar
/// when it has a tree and a blocks query, else from indentation; `None`
/// while a grammar's first tree is not there yet.
pub(crate) fn block_lines(
    syntax: Option<&Syntax>,
    text: &Rope,
    tab_width: usize,
    window: Range<usize>,
) -> Option<Vec<RangeInclusive<usize>>> {
    let end = window.end.min(text.len_lines());
    let window = window.start.min(end)..end;
    match syntax {
        Some(syntax) if syntax.grammar().has_blocks() => {
            syntax.tree()?;
            let bytes = text.line_to_byte(window.start)..text.line_to_byte(window.end);
            let mut lines: Vec<RangeInclusive<usize>> =
                glyph_syntax::code_blocks(syntax, text, bytes)
                    .into_iter()
                    .map(|range| text.byte_to_line(range.start)..=text.byte_to_line(range.end - 1))
                    .collect();
            lines.dedup();
            Some(lines)
        }
        _ => Some(indent_blocks(text.slice(..), tab_width, window)),
    }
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
    text: RopeSlice<'_>,
    tab_width: usize,
) -> Vec<CodeBlock> {
    ranges.sort_unstable_by(|a, b| a.start().cmp(b.start()).then(b.end().cmp(a.end())));
    ranges.dedup();
    let depths = depths(&ranges);
    ranges
        .into_iter()
        .zip(depths)
        .map(|(lines, depth)| CodeBlock {
            indent: indent_width(text, *lines.start(), tab_width).unwrap_or(0),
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
/// bracket or `end`. Widths are compared with tabs expanded to
/// `tab_width`. A block still open past the window ends at the first
/// non-blank line after it.
pub(crate) fn indent_blocks(
    text: RopeSlice<'_>,
    tab_width: usize,
    window: Range<usize>,
) -> Vec<RangeInclusive<usize>> {
    let len = text.len_lines();
    if window.start >= len {
        return Vec::new();
    }
    let start = anchor(text, tab_width, window.start);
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
        let Some(indent) = indent_width(text, line, tab_width) else {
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
            let last = if previous > top.line && closes(text, line) {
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
fn anchor(text: RopeSlice<'_>, tab_width: usize, line: usize) -> usize {
    (0..=line)
        .rev()
        .find(|&at| indent_width(text, at, tab_width) == Some(0) && !closes(text, at))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(source: &str, tab_width: usize) -> Vec<(usize, usize)> {
        let text = Rope::from_str(source);
        indent_blocks(text.slice(..), tab_width, 0..text.len_lines())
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
        let window = indent_blocks(text.slice(..), 4, 20..30);
        assert_eq!(window, [2..=30, 1..=30]);
        let whole = indent_blocks(text.slice(..), 4, 0..text.len_lines());
        assert_eq!(
            sorted(whole.iter().map(|l| (*l.start(), *l.end())).collect()),
            [(1, 54), (2, 53)]
        );
    }

    #[test]
    fn depth_counts_distinct_line_ranges() {
        let text = Rope::from_str("a\n  b\n    c\n  d\ne\n");
        let blocks = levels(vec![1..=3, 0..=4, 1..=3, 0..=4, 2..=3], text.slice(..), 4);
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
        let blocks = levels(vec![0..=6, 1..=3, 3..=5], text.slice(..), 4);
        let depths: Vec<_> = blocks.iter().map(|block| block.depth).collect();
        assert_eq!(depths, [1, 2, 2]);
    }

    #[test]
    fn the_cursor_block_is_the_innermost_and_the_opened_one_on_a_shared_line() {
        let text = Rope::from_str("");
        let blocks = levels(vec![0..=6, 1..=3, 3..=5], text.slice(..), 4);
        let at = |line| innermost(&blocks, line).map(|block| *block.lines.start());
        assert_eq!(at(0), Some(0));
        assert_eq!(at(1), Some(1));
        assert_eq!(at(2), Some(1));
        assert_eq!(at(3), Some(3));
        assert_eq!(at(6), Some(0));
        assert_eq!(at(7), None);
    }
}

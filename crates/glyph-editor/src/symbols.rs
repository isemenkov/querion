//! The symbol outline of the focused document and the search of the
//! workspace's symbols. The outline's symbols come from the document's
//! language server, or else from its Tree-sitter tree; they show as a
//! tree with guides, folds and a kind filter, and the view behind
//! follows the selected row. The workspace search asks the server again
//! for every query.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use glyph_core::{RopeSlice, Selection};
use glyph_syntax::SyntaxSymbol;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::command::{Command, Context, Scope};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::jump::{Spot, Where};
use crate::mode::Mode;
use crate::navigate::Location;
use crate::picker::{Cell, CellChar, CellStyle, Item, Items, Picker, PickerId, PickerKind, Target};
use crate::request::{Place, Request};

/// The chars of a detail kept at most.
pub const DETAIL_CHARS: usize = glyph_syntax::DETAIL_CHARS;

/// A symbol as its source gave it, in chars of the text it was asked
/// for: its whole range and its name's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolNode {
    pub name: String,
    /// An LSP `SymbolKind`.
    pub kind: u32,
    pub detail: Option<String>,
    pub deprecated: bool,
    pub range: (usize, usize),
    pub selection: (usize, usize),
    pub children: Vec<SymbolNode>,
}

/// A workspace symbol and the place it is at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSymbolRow {
    pub name: String,
    pub kind: u32,
    pub deprecated: bool,
    pub container: Option<String>,
    pub location: Location,
}

/// What built an outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolSource {
    Lsp,
    Syntax,
}

impl SymbolSource {
    /// As the picker's status row names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lsp => "lsp",
            Self::Syntax => "syntax",
        }
    }
}

/// `SymbolKind` to its two-letter tag; `??` for an unknown kind.
#[must_use]
pub const fn kind_tag(kind: u32) -> &'static str {
    match kind {
        1 => "fi",
        2 => "md",
        3 => "ns",
        4 => "pk",
        5 => "cl",
        6 => "mt",
        7 => "pr",
        8 => "fd",
        9 => "cn",
        10 => "en",
        11 => "if",
        12 => "fn",
        13 => "va",
        14 => "ct",
        15 => "sr",
        16 => "nu",
        17 => "bo",
        18 => "ar",
        19 => "ob",
        20 => "ke",
        21 => "nl",
        22 => "em",
        23 => "st",
        24 => "ev",
        25 => "op",
        26 => "tp",
        _ => "??",
    }
}

/// The `[syntax]` capture whose color a kind's icon takes; `None` for
/// the foreground.
#[must_use]
pub const fn kind_capture(kind: u32) -> Option<&'static str> {
    match kind {
        6 | 9 | 12 => Some("function"),
        5 | 10 | 11 | 23 | 26 => Some("type"),
        22 => Some("constructor"),
        7 | 8 => Some("variable.member"),
        14 | 16 | 17 | 21 => Some("constant"),
        13 | 20 => Some("variable"),
        15 => Some("string"),
        1..=4 | 19 => Some("module"),
        25 => Some("operator"),
        _ => None,
    }
}

/// The kind filter's tags and the kinds of each group.
pub const KIND_GROUPS: [(&str, &[u32]); 11] = [
    ("fn", &[6, 9, 12]),
    ("type", &[5, 10, 11, 23, 26]),
    ("struct", &[23]),
    ("enum", &[10]),
    ("trait", &[11]),
    ("field", &[7, 8]),
    ("variant", &[22]),
    ("const", &[14]),
    ("var", &[13]),
    ("mod", &[2, 3, 4]),
    ("key", &[15, 16, 17, 18, 19, 20, 21]),
];

fn group(tag: &str) -> Option<&'static [u32]> {
    KIND_GROUPS
        .iter()
        .find(|(name, _)| *name == tag)
        .map(|(_, kinds)| *kinds)
}

/// A detail as rows show it: its first line that is not blank, runs of
/// whitespace folded, at most `DETAIL_CHARS`.
#[must_use]
pub fn shown_detail(detail: &str) -> Option<String> {
    let line = detail.lines().find(|line| !line.trim().is_empty())?;
    let folded = glyph_syntax::folded(line);
    Some(folded.chars().take(DETAIL_CHARS).collect())
}

/// One symbol of the outline, its tree flattened in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Symbol {
    pub(crate) name: String,
    pub(crate) kind: u32,
    pub(crate) detail: Option<String>,
    pub(crate) deprecated: bool,
    pub(crate) range: (usize, usize),
    pub(crate) selection: (usize, usize),
    /// Zero-based, of the selection's start.
    pub(crate) line: usize,
    pub(crate) parent: Option<usize>,
    pub(crate) depth: usize,
    /// One past its last descendant.
    pub(crate) end: usize,
}

impl Symbol {
    pub(crate) const fn has_children(&self, at: usize) -> bool {
        self.end > at + 1
    }
}

/// A row shown: its symbol, whether it is only there as the ancestor
/// of a match, and the chars of its name the query matched.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    symbol: usize,
    context: bool,
    indices: Vec<CellChar>,
}

/// The outline of one document: its symbols, the folds, and the rows
/// the query and folds leave.
#[derive(Debug, Clone)]
pub struct Outline {
    pub(crate) document: DocumentId,
    /// The document's version the symbols are for.
    pub(crate) version: u64,
    symbols: Vec<Symbol>,
    source: Option<SymbolSource>,
    /// The name paths of the folded symbols.
    folds: BTreeSet<Vec<String>>,
    folded: Vec<bool>,
    rows: Vec<Shown>,
    matched: usize,
    unknown: Option<String>,
    /// The row of the best scored match, while the query is not empty.
    best: Option<usize>,
    searching: bool,
}

/// The cells of the name column: guides, fold marker, icon and name
/// drawn inline before the folded mark.
pub(crate) const NAME_CELL: usize = 3;

const LAST: &str = "└╴";
const MIDDLE: &str = "├╴";
const THROUGH: &str = "│ ";
const PAST: &str = "  ";
const OPEN: &str = "▾ ";
const CLOSED: &str = "▸ ";
const LEAF: &str = "  ";
const FOLDED: &str = " …";

impl Outline {
    /// No symbols yet, `folds` folded once they land.
    #[must_use]
    pub fn new(document: DocumentId, folds: BTreeSet<Vec<String>>) -> Self {
        Self {
            document,
            version: 0,
            symbols: Vec::new(),
            source: None,
            folds,
            folded: Vec::new(),
            rows: Vec::new(),
            matched: 0,
            unknown: None,
            best: None,
            searching: false,
        }
    }

    /// The source of the symbols shown; `None` while they are asked for.
    #[must_use]
    pub const fn source(&self) -> Option<SymbolSource> {
        self.source
    }

    /// Every symbol, the ones folded away counted.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.symbols.len()
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }

    /// The symbols the query matched; every symbol while it is empty.
    #[must_use]
    pub const fn matched(&self) -> usize {
        self.matched
    }

    /// The tag of an `@` word that names no kind.
    #[must_use]
    pub fn unknown_kind(&self) -> Option<&str> {
        self.unknown.as_deref()
    }

    pub(crate) fn symbol(&self, n: usize) -> Option<&Symbol> {
        self.symbols.get(n)
    }

    pub(crate) fn folds(&self) -> &BTreeSet<Vec<String>> {
        &self.folds
    }

    /// The symbols of `nodes` in their place, the folds kept by name
    /// path; `text` is the document's text they are in, at `version`.
    pub fn set_symbols(
        &mut self,
        nodes: Vec<SymbolNode>,
        source: SymbolSource,
        text: RopeSlice<'_>,
        version: u64,
    ) {
        let mut symbols = Vec::new();
        flatten(nodes, None, 0, text, &mut symbols);
        self.symbols = symbols;
        self.source = Some(source);
        self.version = version;
        self.folded = if self.folds.is_empty() {
            vec![false; self.symbols.len()]
        } else {
            (0..self.symbols.len())
                .map(|n| self.symbols[n].has_children(n) && self.folds.contains(&self.path(n)))
                .collect()
        };
    }

    /// The names from the root down to symbol `n`.
    pub(crate) fn path(&self, n: usize) -> Vec<String> {
        let mut path = Vec::new();
        let mut at = Some(n);
        while let Some(symbol) = at.and_then(|n| self.symbols.get(n)) {
            path.push(symbol.name.clone());
            at = symbol.parent;
        }
        path.reverse();
        path
    }

    /// The first symbol with name path `path`.
    pub(crate) fn find(&self, path: &[String]) -> Option<usize> {
        let mut at: Option<usize> = None;
        for name in path {
            let range = match at {
                Some(n) => n + 1..self.symbols[n].end,
                None => 0..self.symbols.len(),
            };
            let depth = at.map_or(0, |n| self.symbols[n].depth + 1);
            at = Some(
                range
                    .into_iter()
                    .find(|&m| self.symbols[m].depth == depth && self.symbols[m].name == *name)?,
            );
        }
        at
    }

    /// The innermost symbol whose range holds `pos`; else the last one
    /// starting before it; `None` before the first.
    pub(crate) fn at(&self, pos: usize) -> Option<usize> {
        let holding = (0..self.symbols.len())
            .filter(|&n| {
                let (start, end) = self.symbols[n].range;
                start <= pos && pos < end.max(start + 1)
            })
            .max_by_key(|&n| self.symbols[n].depth);
        holding.or_else(|| {
            (0..self.symbols.len())
                .rev()
                .find(|&n| self.symbols[n].range.0 <= pos)
        })
    }

    /// Unfolds every ancestor of symbol `n`.
    pub(crate) fn reveal(&mut self, n: usize) {
        let mut at = self.symbols.get(n).and_then(|symbol| symbol.parent);
        while let Some(up) = at {
            self.set_fold(up, false);
            at = self.symbols[up].parent;
        }
    }

    fn set_fold(&mut self, n: usize, folded: bool) {
        if self.folded.get(n) == Some(&folded) {
            return;
        }
        let path = self.path(n);
        if folded {
            self.folds.insert(path);
        } else {
            self.folds.remove(&path);
        }
        if let Some(slot) = self.folded.get_mut(n) {
            *slot = folded;
        }
    }

    /// Folds symbol `n`, or its parent for a leaf; the symbol now on the
    /// folded row. Nothing while searching.
    pub(crate) fn fold(&mut self, n: usize) -> Option<usize> {
        if self.searching {
            return None;
        }
        let symbol = self.symbols.get(n)?;
        let target = if symbol.has_children(n) {
            n
        } else {
            symbol.parent?
        };
        self.set_fold(target, true);
        Some(target)
    }

    pub(crate) fn unfold(&mut self, n: usize) {
        if !self.searching && self.symbols.get(n).is_some() {
            self.set_fold(n, false);
        }
    }

    /// Folds every symbol with children, or unfolds every one.
    pub(crate) fn fold_all(&mut self, folded: bool) {
        if self.searching {
            return;
        }
        for n in 0..self.symbols.len() {
            if self.symbols[n].has_children(n) {
                self.set_fold(n, folded);
            } else if !folded {
                self.set_fold(n, false);
            }
        }
        if !folded {
            self.folds.clear();
        }
    }

    pub(crate) const fn searching(&self) -> bool {
        self.searching
    }

    /// The rows for `query`: with an empty query the tree, folds
    /// applied; otherwise the symbols whose names match it and pass its
    /// `@` kind filter, with every ancestor as a context row, in
    /// document order and folds ignored.
    pub fn refresh(&mut self, query: &str) {
        let parsed = Query::parse(query);
        self.unknown.clone_from(&parsed.unknown);
        self.best = None;
        self.searching = !parsed.empty;
        self.rows.clear();
        if parsed.empty {
            let mut n = 0;
            while n < self.symbols.len() {
                self.rows.push(Shown {
                    symbol: n,
                    context: false,
                    indices: Vec::new(),
                });
                n = if self.folded.get(n) == Some(&true) {
                    self.symbols[n].end
                } else {
                    n + 1
                };
            }
            self.matched = self.symbols.len();
            return;
        }
        let pattern = (!parsed.text.is_empty())
            .then(|| Pattern::parse(&parsed.text, CaseMatching::Smart, Normalization::Smart));
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut chars = Vec::new();
        let mut scores: Vec<Option<u32>> = vec![None; self.symbols.len()];
        for (n, symbol) in self.symbols.iter().enumerate() {
            if !parsed.keeps(symbol.kind) {
                continue;
            }
            scores[n] = match &pattern {
                None => Some(0),
                Some(pattern) => pattern.score(haystack(&symbol.name, &mut chars), &mut matcher),
            };
        }
        let mut shown = vec![false; self.symbols.len()];
        for n in (0..self.symbols.len()).rev() {
            if scores[n].is_some() || shown[n] {
                shown[n] = true;
                if let Some(up) = self.symbols[n].parent {
                    shown[up] = true;
                }
            }
        }
        let mut best: Option<(u32, usize)> = None;
        let mut indices = Vec::new();
        for n in (0..self.symbols.len()).filter(|&n| shown[n]) {
            let mut cells = Vec::new();
            if let (Some(score), Some(pattern)) = (scores[n], &pattern) {
                indices.clear();
                pattern.indices(
                    haystack(&self.symbols[n].name, &mut chars),
                    &mut matcher,
                    &mut indices,
                );
                indices.sort_unstable();
                indices.dedup();
                cells = indices
                    .iter()
                    .map(|&index| CellChar {
                        cell: NAME_CELL,
                        index: index as usize,
                    })
                    .collect();
                if best.is_none_or(|(kept, _)| score > kept) {
                    best = Some((score, self.rows.len()));
                }
            } else if scores[n].is_some() && best.is_none() {
                best = Some((0, self.rows.len()));
            }
            self.rows.push(Shown {
                symbol: n,
                context: scores[n].is_none(),
                indices: cells,
            });
        }
        self.matched = scores.iter().filter(|score| score.is_some()).count();
        self.best = best.map(|(_, row)| row);
    }

    /// The row of the best scored match while searching.
    pub(crate) const fn best(&self) -> Option<usize> {
        self.best
    }

    pub(crate) fn row_symbol(&self, row: usize) -> Option<usize> {
        self.rows.get(row).map(|shown| shown.symbol)
    }

    pub(crate) fn row_of(&self, symbol: usize) -> Option<usize> {
        self.rows.iter().position(|shown| shown.symbol == symbol)
    }

    /// Whether row `row` is only an ancestor of a match.
    pub(crate) fn is_context(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|shown| shown.context)
    }

    pub(crate) fn indices(&self, row: usize) -> &[CellChar] {
        self.rows
            .get(row)
            .map_or(&[], |shown| shown.indices.as_slice())
    }

    /// The row of `symbol`, else of its nearest shown ancestor.
    pub(crate) fn row_near(&self, symbol: usize) -> Option<usize> {
        let mut at = Some(symbol);
        while let Some(n) = at {
            if let Some(row) = self.row_of(n) {
                return Some(row);
            }
            at = self.symbols.get(n).and_then(|symbol| symbol.parent);
        }
        None
    }

    /// The rows as picker items: guides, fold marker, icon and name
    /// drawn inline, then the folded mark, the detail and the line.
    #[must_use]
    pub fn items(&self) -> Vec<Item> {
        let mut last_child = vec![false; self.rows.len()];
        let mut seen = vec![false; self.symbols.len() + 1];
        for (row, shown) in self.rows.iter().enumerate().rev() {
            let parent = self.symbols[shown.symbol].parent.map_or(0, |up| up + 1);
            if !seen[parent] {
                seen[parent] = true;
                last_child[row] = true;
            }
        }
        let mut lasts: Vec<bool> = Vec::new();
        let mut items = Vec::with_capacity(self.rows.len());
        for (row, shown) in self.rows.iter().enumerate() {
            let n = shown.symbol;
            let symbol = &self.symbols[n];
            lasts.truncate(symbol.depth);
            let mut guides = String::new();
            if symbol.depth > 0 {
                for &last in lasts.iter().skip(1) {
                    guides.push_str(if last { PAST } else { THROUGH });
                }
                guides.push_str(if last_child[row] { LAST } else { MIDDLE });
            }
            lasts.push(last_child[row]);
            let shown_kids = self
                .rows
                .get(row + 1)
                .is_some_and(|next| self.symbols[next.symbol].parent == Some(n));
            let folded = !self.searching && self.folded.get(n) == Some(&true);
            let fold = if shown_kids {
                Cell::styled(OPEN, CellStyle::Fold { open: true })
            } else if folded && symbol.has_children(n) {
                Cell::styled(CLOSED, CellStyle::Fold { open: false })
            } else {
                Cell::styled(LEAF, CellStyle::Normal)
            };
            let mut tag = kind_tag(symbol.kind).to_owned();
            tag.push(' ');
            let name_style = if shown.context {
                CellStyle::Dim
            } else if symbol.deprecated {
                CellStyle::Struck
            } else {
                CellStyle::Normal
            };
            let cells = [
                Cell::styled(guides, CellStyle::Dim),
                fold,
                Cell::styled(
                    tag,
                    CellStyle::Kind {
                        kind: symbol.kind,
                        dim: shown.context,
                    },
                ),
                Cell::new(symbol.name.as_str(), name_style, !shown.context),
                if folded && symbol.has_children(n) {
                    Cell::styled(FOLDED, CellStyle::Folded)
                } else {
                    Cell::styled("", CellStyle::Normal)
                },
                Cell::styled(symbol.detail.as_deref().unwrap_or_default(), CellStyle::Dim),
                Cell::styled((symbol.line + 1).to_string(), CellStyle::Dim),
            ];
            items.push(Item::new(cells, self.target(n)));
        }
        items
    }

    /// What choosing symbol `n` opens.
    pub(crate) fn target(&self, n: usize) -> Target {
        let symbol = &self.symbols[n];
        Target::Symbol {
            symbol: n,
            spot: Spot {
                at: Where::Open(self.document),
                selection: Selection::single(symbol.selection.0, symbol.selection.1),
            },
        }
    }
}

fn haystack<'a>(name: &'a str, chars: &'a mut Vec<char>) -> Utf32Str<'a> {
    if name.is_ascii() {
        return Utf32Str::Ascii(name.as_bytes());
    }
    chars.clear();
    chars.extend(name.chars());
    Utf32Str::Unicode(chars)
}

fn flatten(
    nodes: Vec<SymbolNode>,
    parent: Option<usize>,
    depth: usize,
    text: RopeSlice<'_>,
    out: &mut Vec<Symbol>,
) {
    let len = text.len_chars();
    for node in nodes {
        let at = out.len();
        let selection = (node.selection.0.min(len), node.selection.1.min(len));
        let range = (node.range.0.min(len), node.range.1.min(len));
        out.push(Symbol {
            name: node.name,
            kind: node.kind,
            detail: node.detail.as_deref().and_then(shown_detail),
            deprecated: node.deprecated,
            range,
            selection,
            line: text.char_to_line(selection.0),
            parent,
            depth,
            end: at + 1,
        });
        flatten(node.children, Some(at), depth + 1, text, out);
        out[at].end = out.len();
    }
}

/// A query split into its `@` kind filter and the text matched against
/// names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Query {
    text: String,
    keep: Vec<&'static [u32]>,
    drop: Vec<&'static [u32]>,
    unknown: Option<String>,
    empty: bool,
}

impl Query {
    fn parse(query: &str) -> Self {
        let mut parsed = Self {
            empty: query.trim().is_empty(),
            ..Self::default()
        };
        let mut words = Vec::new();
        for word in query.split_whitespace() {
            let (tag, keep) = if let Some(tag) = word.strip_prefix("!@") {
                (tag, false)
            } else if let Some(tag) = word.strip_prefix('@') {
                (tag, true)
            } else {
                words.push(word);
                continue;
            };
            match group(tag) {
                Some(kinds) if keep => parsed.keep.push(kinds),
                Some(kinds) => parsed.drop.push(kinds),
                None => {
                    if parsed.unknown.is_none() {
                        parsed.unknown = Some(tag.to_owned());
                    }
                }
            }
        }
        parsed.text = words.join(" ");
        parsed
    }

    fn keeps(&self, kind: u32) -> bool {
        self.unknown.is_none()
            && (self.keep.is_empty() || self.keep.iter().any(|kinds| kinds.contains(&kind)))
            && !self.drop.iter().any(|kinds| kinds.contains(&kind))
    }
}

/// The experiment the symbol pickers belong to.
pub const SYMBOLS: &str = "symbols";

/// The pause in typing before the workspace picker asks again.
pub const WORKSPACE_PAUSE: Duration = Duration::from_millis(60);

pub(crate) const BUILTIN: [Command; 2] = [
    Command {
        name: "exp_symbols",
        doc: "Pick from the focused file's symbols, shown as its outline; the view shows the selected one.",
        run: exp_symbols,
        scope: Scope::Text,
    },
    Command {
        name: "exp_symbols_workspace",
        doc: "Search the symbols of the workspace through the focused file's language server.",
        run: exp_symbols_workspace,
        scope: Scope::Text,
    },
];

#[allow(clippy::unnecessary_wraps)]
fn exp_symbols(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_outline(None, "", 0);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn exp_symbols_workspace(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_workspace_symbols("", 0);
    Ok(())
}

/// The outline's request waiting for its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OutlineAsk {
    seq: u64,
    picker: PickerId,
    document: DocumentId,
    version: u64,
    source: SymbolSource,
}

/// The workspace picker's requests: the newest asked and the one shown,
/// the query asked last and when the one typed since is due.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceAsk {
    picker: PickerId,
    document: DocumentId,
    asked: u64,
    shown: u64,
    query: String,
    due: Option<Instant>,
}

/// What the editor keeps for the symbol pickers.
#[derive(Debug, Default)]
pub(crate) struct SymbolState {
    outline: Option<OutlineAsk>,
    /// The folds of each document's outline, by name path.
    folds: BTreeMap<DocumentId, BTreeSet<Vec<String>>>,
    /// The symbol the view was moved to last: its picker, its index and
    /// the outline's version.
    followed: Option<(PickerId, usize, u64)>,
    /// The name path to select once the symbols land.
    select: Option<Vec<String>>,
    workspace: Option<WorkspaceAsk>,
}

impl Editor {
    /// Opens the outline of the focused document and asks for its
    /// symbols: of its language server when it lists them, else of its
    /// tree. `select` is the name path to select once they land, else the
    /// innermost symbol holding the cursor.
    pub(crate) fn open_outline(&mut self, select: Option<Vec<String>>, query: &str, cursor: usize) {
        if self.mode == Mode::Insert {
            return;
        }
        let document = self.focused_view().document();
        let doc = self.focused_document();
        let lsp = doc
            .features
            .as_ref()
            .is_some_and(|features| features.document_symbols);
        if !lsp && doc.syntax.is_none() {
            self.set_message("no symbols for this file");
            return;
        }
        let folds = self
            .pickers
            .symbols
            .folds
            .get(&document)
            .cloned()
            .unwrap_or_default();
        let kind = PickerKind::Symbols { document };
        let Some(picker) = self
            .open_picker_with(|id| Picker::with_outline(id, kind, Outline::new(document, folds)))
        else {
            return;
        };
        if let Some(open) = &mut self.picker {
            open.set_query(query, cursor);
        }
        self.save_place();
        self.pickers.symbols.select = select;
        self.pickers.symbols.followed = None;
        self.ask_outline(picker, document, lsp);
    }

    fn ask_outline(&mut self, picker: PickerId, document: DocumentId, lsp: bool) {
        let seq = self.asks.next_seq();
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let version = doc.version;
        let source = if lsp {
            SymbolSource::Lsp
        } else {
            SymbolSource::Syntax
        };
        let request = match (source, doc.syntax.as_ref()) {
            (SymbolSource::Lsp, _) => Request::DocumentSymbols { document, seq },
            (SymbolSource::Syntax, Some(syntax)) => {
                let Some(tree) = syntax.tree() else {
                    self.pickers.symbols.outline = None;
                    return;
                };
                Request::SyntaxSymbols {
                    document,
                    seq,
                    grammar: syntax.grammar(),
                    tree: tree.clone(),
                    text: doc.rope.clone(),
                }
            }
            (SymbolSource::Syntax, None) => {
                self.outline_failed(picker, "no symbols for this file");
                return;
            }
        };
        if lsp {
            self.flush_changes(document);
        }
        self.requests.push(request);
        self.pickers.symbols.outline = Some(OutlineAsk {
            seq,
            picker,
            document,
            version,
            source,
        });
    }

    /// The open outline when it is `picker`'s.
    fn open_outline_id(&self, picker: PickerId) -> Option<&Outline> {
        self.picker
            .as_ref()
            .filter(|open| open.id() == picker)
            .and_then(Picker::outline)
    }

    fn outline_failed(&mut self, picker: PickerId, message: &str) {
        if let Some(open) = &mut self.picker
            && open.id() == picker
        {
            open.stop_walking();
            self.set_message(message);
        }
    }

    /// The answer to `Request::DocumentSymbols`: shown when it is for the
    /// open outline and the text it was asked on; a failed request asks
    /// the tree instead. True when taken.
    pub fn document_symbols_result(
        &mut self,
        seq: u64,
        result: Result<Vec<SymbolNode>, String>,
    ) -> bool {
        let Some(ask) = self
            .pickers
            .symbols
            .outline
            .take_if(|ask| ask.seq == seq && ask.source == SymbolSource::Lsp)
        else {
            return false;
        };
        if let Ok(nodes) = result {
            return self.take_symbols(ask, nodes);
        }
        if self.open_outline_id(ask.picker).is_none() {
            return false;
        }
        self.ask_outline(ask.picker, ask.document, false);
        true
    }

    /// The answer to `Request::SyntaxSymbols`, in bytes of the text it
    /// was asked on. True when taken.
    pub fn syntax_symbols_result(&mut self, seq: u64, symbols: Vec<SyntaxSymbol>) -> bool {
        let Some(ask) = self
            .pickers
            .symbols
            .outline
            .take_if(|ask| ask.seq == seq && ask.source == SymbolSource::Syntax)
        else {
            return false;
        };
        let Some(doc) = self
            .documents
            .get(&ask.document)
            .filter(|doc| doc.version == ask.version)
        else {
            return false;
        };
        let text = doc.rope.slice(..);
        let nodes = symbols
            .into_iter()
            .map(|symbol| node_of(symbol, text))
            .collect();
        self.take_symbols(ask, nodes)
    }

    fn take_symbols(&mut self, ask: OutlineAsk, nodes: Vec<SymbolNode>) -> bool {
        if self.open_outline_id(ask.picker).is_none() {
            return false;
        }
        let Some(doc) = self
            .documents
            .get(&ask.document)
            .filter(|doc| doc.version == ask.version)
        else {
            return false;
        };
        let text = doc.rope.clone();
        let select = self.pickers.symbols.select.take();
        let cursor = (self.focused_view().document == ask.document).then(|| {
            crate::cursor::cursor_position(
                text.slice(..),
                self.focused_view().selection().primary(),
            )
        });
        let empty = nodes.is_empty();
        if let Some(open) = &mut self.picker {
            open.change_outline(|outline| {
                outline.set_symbols(nodes, ask.source, text.slice(..), ask.version);
                let found = select
                    .and_then(|path| outline.find(&path))
                    .or_else(|| cursor.and_then(|pos| outline.at(pos)));
                if let Some(n) = found {
                    outline.reveal(n);
                }
                found
            });
            open.stop_walking();
        }
        if empty {
            self.set_message("no symbols found");
        }
        true
    }

    /// Asks for the open outline's symbols again when its document
    /// changed since they were asked for.
    pub(crate) fn queue_outline(&mut self) {
        let Some(picker) = &self.picker else {
            return;
        };
        let Some(outline) = picker.outline() else {
            return;
        };
        let (id, document) = (picker.id(), outline.document);
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let version = doc.version;
        if outline.version == version && !picker.walking()
            || self
                .pickers
                .symbols
                .outline
                .is_some_and(|ask| ask.picker == id && ask.version == version)
        {
            return;
        }
        if !picker.walking() {
            let path = picker.selected_symbol().map(|n| outline.path(n));
            self.pickers.symbols.select = path;
        }
        let lsp = doc
            .features
            .as_ref()
            .is_some_and(|features| features.document_symbols);
        self.ask_outline(id, document, lsp);
    }

    /// Shows the outline's selected symbol in the focused view: its name
    /// selected, fitted to the mode, its first line a third from the top.
    /// No jump is pushed.
    pub(crate) fn follow_outline(&mut self) {
        let Some(picker) = &self.picker else {
            return;
        };
        let Some(outline) = picker.outline() else {
            return;
        };
        let Some(n) = picker.selected_symbol() else {
            return;
        };
        let key = (picker.id(), n, outline.version);
        if self.pickers.symbols.followed == Some(key) {
            return;
        }
        let Some(symbol) = outline.symbol(n) else {
            return;
        };
        let (selection, start) = (symbol.selection, symbol.range.0);
        let document = outline.document;
        let view = self.focused;
        let current = self
            .documents
            .get(&document)
            .is_some_and(|doc| doc.version == outline.version);
        if !current || self.focused_view().document != document {
            return;
        }
        self.pickers.symbols.followed = Some(key);
        self.land_spot(view, &Selection::single(selection.0, selection.1));
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let text = self.documents[&document].rope.slice(..);
        let lines = text.len_lines();
        let line = text.char_to_line(start.min(text.len_chars()));
        let row = v.rows.row_of(line, lines);
        let top = v.rows.top_at(row.saturating_sub(v.height / 3), lines);
        if let Some(v) = self.views.get_mut(&view) {
            v.top = top;
        }
        self.scroll_to_cursor(view);
    }

    /// `ret` keeps the place the outline shows and pushes one jump from
    /// where it was opened; a split puts the view back and opens the
    /// symbol in the new split.
    pub(crate) fn accept_symbol(&mut self, place: Place) -> Result<(), EditorError> {
        let Some(spot) = self
            .picker
            .as_ref()
            .and_then(|picker| match picker.target() {
                Some(Target::Symbol { spot, .. }) => Some(spot.clone()),
                _ => None,
            })
        else {
            return Ok(());
        };
        if let Place::Split { .. } = place {
            self.close_picker();
            return self.open_spot(spot, place);
        }
        self.follow_outline();
        let origin = self.keep_preview();
        self.close_picker();
        if let Some((view, origin)) = origin {
            self.push_spot(view, origin);
        }
        Ok(())
    }

    /// What closing a picker does for the outline: its folds are kept,
    /// the view goes back where it was. The selected symbol's name path.
    pub(crate) fn close_outline(&mut self, picker: &Picker) -> Option<Vec<String>> {
        let outline = picker.outline()?;
        self.pickers
            .symbols
            .folds
            .insert(outline.document, outline.folds().clone());
        self.pickers.symbols.outline = None;
        self.pickers.symbols.followed = None;
        self.end_preview();
        picker.selected_symbol().map(|n| outline.path(n))
    }

    /// Drops the outline folds of a document that closes.
    pub(crate) fn forget_folds(&mut self, document: DocumentId) {
        self.pickers.symbols.folds.remove(&document);
    }

    /// Opens the workspace symbol picker for `query` and asks the focused
    /// document's server at once.
    pub(crate) fn open_workspace_symbols(&mut self, query: &str, cursor: usize) {
        if self.mode == Mode::Insert {
            return;
        }
        let (document, _, features) = match self.served() {
            Ok(served) => served,
            Err(message) => {
                self.set_message(message);
                return;
            }
        };
        if !features.workspace_symbols {
            self.set_message("the language server has no workspace symbols");
            return;
        }
        let kind = PickerKind::WorkspaceSymbols { document };
        let Some(picker) = self.open_picker(kind, Items::default(), true) else {
            return;
        };
        if let Some(open) = &mut self.picker {
            open.set_query(query, cursor);
        }
        self.pickers.symbols.workspace = None;
        self.ask_workspace(picker, document, query.to_owned());
    }

    fn ask_workspace(&mut self, picker: PickerId, document: DocumentId, query: String) {
        let seq = self.asks.next_seq();
        let shown = self
            .pickers
            .symbols
            .workspace
            .as_ref()
            .filter(|ask| ask.picker == picker)
            .map_or(0, |ask| ask.shown);
        self.requests.push(Request::WorkspaceSymbols {
            document,
            seq,
            query: query.clone(),
        });
        self.pickers.symbols.workspace = Some(WorkspaceAsk {
            picker,
            document,
            asked: seq,
            shown,
            query,
            due: None,
        });
        if let Some(open) = &mut self.picker
            && open.id() == picker
        {
            open.start_walking();
        }
    }

    /// After a key in the workspace picker: a query changed since the one
    /// asked is asked once typing pauses.
    pub(crate) fn note_workspace_query(&mut self, now: Instant) {
        let Some(picker) = &self.picker else {
            return;
        };
        let Some(ask) = self
            .pickers
            .symbols
            .workspace
            .as_mut()
            .filter(|ask| ask.picker == picker.id())
        else {
            return;
        };
        if picker.query() != ask.query {
            picker.query().clone_into(&mut ask.query);
            ask.due = Some(now + WORKSPACE_PAUSE);
        }
    }

    /// When the workspace picker's typed query is due.
    pub(crate) fn workspace_deadline(&self) -> Option<Instant> {
        self.pickers
            .symbols
            .workspace
            .as_ref()
            .and_then(|ask| ask.due)
    }

    pub(crate) fn workspace_tick(&mut self, now: Instant) {
        let Some(ask) = self.pickers.symbols.workspace.clone() else {
            return;
        };
        if ask.due.is_none_or(|due| due > now) {
            return;
        }
        if self.picker.as_ref().map(Picker::id) != Some(ask.picker) {
            self.pickers.symbols.workspace = None;
            return;
        }
        self.ask_workspace(ask.picker, ask.document, ask.query);
    }

    /// The answer to `Request::WorkspaceSymbols`: its rows replace the
    /// shown ones unless an answer to a newer request is shown. True when
    /// taken.
    pub fn workspace_symbols_result(
        &mut self,
        seq: u64,
        result: Result<Vec<WorkspaceSymbolRow>, String>,
    ) -> bool {
        let Some(ask) = self.pickers.symbols.workspace.as_mut() else {
            return false;
        };
        if seq <= ask.shown || seq > ask.asked {
            return false;
        }
        let picker = ask.picker;
        if self.picker.as_ref().map(Picker::id) != Some(picker) {
            return false;
        }
        ask.shown = seq;
        let waiting = ask.asked > seq || ask.due.is_some();
        let rows = match result {
            Ok(rows) => rows,
            Err(message) => {
                self.set_message(message);
                if let Some(open) = &mut self.picker
                    && !waiting
                {
                    open.stop_walking();
                }
                return true;
            }
        };
        let items: Items = rows
            .iter()
            .map(|row| {
                Item::new(
                    self.workspace_cells(row),
                    Target::Spot(self.location_spot(&row.location)),
                )
            })
            .collect();
        if let Some(open) = &mut self.picker {
            open.replace_items(items);
            if !waiting {
                open.stop_walking();
            }
        }
        true
    }

    /// The kind's icon, the name, the container and the place.
    fn workspace_cells(&self, row: &WorkspaceSymbolRow) -> [Cell; 4] {
        let mut tag = kind_tag(row.kind).to_owned();
        tag.push(' ');
        let name = if row.deprecated {
            Cell::new(row.name.as_str(), CellStyle::Struck, true)
        } else {
            Cell::matched(row.name.as_str())
        };
        [
            Cell::styled(
                tag,
                CellStyle::Kind {
                    kind: row.kind,
                    dim: false,
                },
            ),
            name,
            Cell::styled(row.container.as_deref().unwrap_or_default(), CellStyle::Dim),
            Cell::styled(
                format!(
                    "{}:{}",
                    self.relative(&row.location.path),
                    row.location.line + 1
                ),
                CellStyle::Dim,
            ),
        ]
    }
}

/// A Tree-sitter symbol in chars of `text`, the text its bytes are in.
fn node_of(symbol: SyntaxSymbol, text: RopeSlice<'_>) -> SymbolNode {
    let len = text.len_bytes();
    let chars = |bytes: std::ops::Range<usize>| {
        (
            text.byte_to_char(bytes.start.min(len)),
            text.byte_to_char(bytes.end.min(len)),
        )
    };
    SymbolNode {
        range: chars(symbol.range),
        selection: chars(symbol.selection),
        name: symbol.name,
        kind: symbol.kind,
        detail: symbol.detail,
        deprecated: false,
        children: symbol
            .children
            .into_iter()
            .map(|child| node_of(child, text))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use glyph_core::Rope;
    use proptest::prelude::*;

    use super::*;
    use crate::picker::{Picker, PickerId, PickerKind};

    /// `name` at line `line` of a text of one-char-wide lines: its range
    /// spans `lines` lines.
    fn node(
        name: &str,
        kind: u32,
        line: usize,
        lines: usize,
        children: Vec<SymbolNode>,
    ) -> SymbolNode {
        let start = line * 2;
        SymbolNode {
            name: name.to_owned(),
            kind,
            detail: None,
            deprecated: false,
            range: (start, (line + lines) * 2),
            selection: (start, start + 1),
            children,
        }
    }

    fn text() -> Rope {
        Rope::from_str(&"x\n".repeat(200))
    }

    /// `mod a { struct S { f, g }, impl S { fn new, fn run } }, fn main`.
    fn sample() -> Vec<SymbolNode> {
        vec![
            node(
                "a",
                2,
                0,
                20,
                vec![
                    node(
                        "S",
                        23,
                        1,
                        3,
                        vec![node("f", 8, 2, 1, vec![]), node("g", 8, 3, 1, vec![])],
                    ),
                    node(
                        "impl S",
                        19,
                        5,
                        10,
                        vec![node("new", 12, 6, 3, vec![]), node("run", 6, 10, 3, vec![])],
                    ),
                ],
            ),
            node("main", 12, 30, 5, vec![]),
        ]
    }

    fn picker(nodes: Vec<SymbolNode>, folds: BTreeSet<Vec<String>>) -> Picker {
        let document = DocumentId(1);
        let mut picker = Picker::with_outline(
            PickerId(1),
            PickerKind::Symbols { document },
            Outline::new(document, folds),
        );
        let text = text();
        picker.change_outline(|outline| {
            outline.set_symbols(nodes, SymbolSource::Lsp, text.slice(..), 3);
            None
        });
        picker.set_height(50);
        picker
    }

    /// Each row as guides, fold marker, tag and name, `*` before the
    /// selected one and `~` before a context row.
    fn rows(picker: &Picker) -> Vec<String> {
        (0..picker.len())
            .filter_map(|n| {
                let (item, _) = picker.row(n)?;
                let outline = picker.outline()?;
                let mark = if picker.selected() == Some(n) {
                    "*"
                } else if outline.is_context(n) {
                    "~"
                } else {
                    ""
                };
                let cells: String = item.cells[..=4].iter().map(|cell| &*cell.text).collect();
                Some(format!("{mark}{}", cells.trim_end()))
            })
            .collect()
    }

    fn name(picker: &Picker) -> String {
        picker
            .selected_symbol()
            .and_then(|n| {
                picker
                    .outline()?
                    .symbol(n)
                    .map(|symbol| symbol.name.clone())
            })
            .unwrap_or_default()
    }

    fn query(picker: &mut Picker, text: &str) {
        for _ in 0..picker.query().chars().count() {
            picker.key(key("backspace"));
        }
        picker.insert(text);
    }

    fn key(text: &str) -> glyph_config::Key {
        glyph_config::Key::parse(text).unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn the_tree_flattens_with_guides_to_each_parent() {
        let picker = picker(sample(), BTreeSet::new());
        assert_eq!(
            rows(&picker),
            [
                "*▾ md a",
                "├╴▾ st S",
                "│ ├╴  fd f",
                "│ └╴  fd g",
                "└╴▾ ob impl S",
                "  ├╴  fn new",
                "  └╴  mt run",
                "  fn main",
            ]
        );
        let outline = picker
            .outline()
            .map(|outline| (outline.len(), outline.matched()));
        assert_eq!(outline, Some((8, 8)));
    }

    #[test]
    fn rows_show_detail_and_one_based_line() {
        let mut nodes = sample();
        nodes[1].detail = Some("fn()   ->\n  ()".to_owned());
        let picker = picker(nodes, BTreeSet::new());
        let (item, _) = picker.row(7).unwrap_or_else(|| panic!("no row"));
        assert_eq!(&*item.cells[5].text, "fn() ->");
        assert_eq!(&*item.cells[6].text, "31");
        assert_eq!(item.cells[3].style, CellStyle::Normal);
    }

    #[test]
    fn folds_hide_children_and_keep_by_name_path() {
        let mut picker = picker(sample(), BTreeSet::new());
        picker.key(key("down"));
        assert_eq!(picker.key(key("A-h")), crate::picker::KeyResult::Done);
        assert_eq!(rows(&picker)[1], "*├╴▸ st S …");
        assert_eq!(rows(&picker).len(), 6);
        picker.key(key("down"));
        picker.key(key("down"));
        assert_eq!(rows(&picker)[3], "*  ├╴  fn new");
        picker.key(key("A-h"));
        assert_eq!(rows(&picker)[2], "*└╴▸ ob impl S …");
        let folds = picker
            .outline()
            .map_or_default(|outline| outline.folds().clone());
        assert_eq!(folds.len(), 2);
        let again = self::picker(sample(), folds);
        assert_eq!(
            rows(&again),
            ["*▾ md a", "├╴▸ st S …", "└╴▸ ob impl S …", "  fn main"]
        );
        let mut picker = again;
        picker.key(key("down"));
        picker.key(key("A-l"));
        assert_eq!(rows(&picker).len(), 6);
        picker.key(key("A-H"));
        assert_eq!(rows(&picker), ["*▸ md a …", "  fn main"]);
        picker.key(key("A-L"));
        assert_eq!(rows(&picker).len(), 8);
    }

    #[test]
    fn the_cursor_picks_the_innermost_symbol() {
        let picker = picker(sample(), BTreeSet::new());
        let outline = picker.outline().unwrap_or_else(|| panic!("no outline"));
        let at = |line: usize| outline.at(line * 2).map(|n| outline.path(n).join("/"));
        assert_eq!(at(2).as_deref(), Some("a/S/f"));
        assert_eq!(at(4).as_deref(), Some("a"));
        assert_eq!(at(7).as_deref(), Some("a/impl S/new"));
        assert_eq!(at(9).as_deref(), Some("a/impl S"));
        assert_eq!(at(25).as_deref(), Some("a/impl S/run"));
        assert_eq!(at(31).as_deref(), Some("main"));
        assert_eq!(at(150).as_deref(), Some("main"));
        let late = self::picker(vec![node("late", 12, 10, 2, vec![])], BTreeSet::new());
        let outline = late.outline().unwrap_or_else(|| panic!("no outline"));
        assert_eq!(outline.at(0), None);
        assert_eq!(outline.at(20), Some(0));
        assert_eq!(outline.at(23), Some(0));
        assert_eq!(outline.at(24), Some(0));
    }

    #[test]
    fn a_query_keeps_ancestors_as_context_rows() {
        let mut picker = picker(sample(), BTreeSet::new());
        query(&mut picker, "run");
        assert_eq!(
            rows(&picker),
            ["~▾ md a", "~└╴▾ ob impl S", "*  └╴  mt run"]
        );
        assert_eq!(picker.matched(), 1);
        assert_eq!(picker.total(), 8);
        let indices: Vec<usize> = picker
            .row(2)
            .map_or_default(|(_, indices)| indices.iter().map(|at| at.index).collect());
        assert_eq!(indices, [0, 1, 2]);
        query(&mut picker, "n");
        assert_eq!(picker.matched(), 3);
        assert_eq!(name(&picker), "new");
    }

    #[test]
    fn the_selection_skips_context_rows_both_ways() {
        let mut picker = picker(sample(), BTreeSet::new());
        query(&mut picker, "@fn");
        assert_eq!(name(&picker), "new");
        picker.key(key("down"));
        assert_eq!(name(&picker), "run");
        picker.key(key("down"));
        assert_eq!(name(&picker), "main");
        picker.key(key("down"));
        assert_eq!(name(&picker), "new");
        picker.key(key("up"));
        assert_eq!(name(&picker), "main");
        picker.select(0);
        assert_eq!(name(&picker), "new");
    }

    #[test]
    fn kind_filters_keep_and_drop_groups() {
        let mut picker = picker(sample(), BTreeSet::new());
        query(&mut picker, "@field");
        assert_eq!(picker.matched(), 2);
        query(&mut picker, "@fn @struct");
        assert_eq!(picker.matched(), 4);
        query(&mut picker, "!@fn");
        assert_eq!(picker.matched(), 5);
        query(&mut picker, "@fn ru");
        assert_eq!(picker.matched(), 1);
        query(&mut picker, "@nope");
        assert_eq!(picker.matched(), 0);
        assert_eq!(picker.len(), 0);
        assert_eq!(
            picker.outline().and_then(Outline::unknown_kind),
            Some("nope")
        );
        query(&mut picker, "");
        assert_eq!(picker.outline().and_then(Outline::unknown_kind), None);
        assert_eq!(picker.len(), 8);
    }

    #[test]
    fn fold_keys_do_nothing_while_searching() {
        let mut picker = picker(sample(), BTreeSet::new());
        query(&mut picker, "S");
        let before = rows(&picker);
        picker.key(key("A-h"));
        picker.key(key("A-H"));
        assert_eq!(rows(&picker), before);
        assert!(
            picker
                .outline()
                .is_some_and(|outline| outline.folds().is_empty())
        );
    }

    #[test]
    fn a_leaf_folds_its_parent_and_the_selection_moves_there() {
        let mut picker = picker(sample(), BTreeSet::new());
        picker.select(3);
        picker.key(key("A-h"));
        assert_eq!(rows(&picker)[1], "*├╴▸ st S …");
    }

    #[test]
    fn deprecated_names_are_struck_and_context_names_dim() {
        let mut nodes = sample();
        nodes[0].deprecated = true;
        nodes[1].deprecated = true;
        let mut picker = picker(nodes, BTreeSet::new());
        let style = |picker: &Picker, n: usize| {
            picker
                .row(n)
                .map(|(item, _)| (item.cells[2].style, item.cells[3].style))
        };
        assert_eq!(
            style(&picker, 7).map(|(_, name)| name),
            Some(CellStyle::Struck)
        );
        query(&mut picker, "run");
        assert_eq!(
            style(&picker, 0),
            Some((CellStyle::Kind { kind: 2, dim: true }, CellStyle::Dim))
        );
    }

    #[test]
    fn name_paths_find_their_symbol() {
        let picker = picker(sample(), BTreeSet::new());
        let outline = picker.outline().unwrap_or_else(|| panic!("no outline"));
        let path = outline.path(6);
        assert_eq!(path, ["a", "impl S", "run"]);
        assert_eq!(outline.find(&path), Some(6));
        assert_eq!(outline.find(&["a".to_owned(), "run".to_owned()]), None);
        assert_eq!(outline.find(&[]), None);
    }

    #[test]
    fn tags_captures_and_groups_cover_every_kind() {
        for kind in 1..=26 {
            assert_eq!(kind_tag(kind).chars().count(), 2, "{kind}");
            assert_ne!(kind_tag(kind), "??");
        }
        assert_eq!(kind_tag(0), "??");
        assert_eq!(kind_tag(27), "??");
        assert_eq!(kind_capture(12), Some("function"));
        assert_eq!(kind_capture(8), Some("variable.member"));
        assert_eq!(kind_capture(24), None);
        assert_eq!(group("fn"), Some(&[6, 9, 12][..]));
        assert_eq!(group("nope"), None);
    }

    type Spec = Vec<(String, Vec<(String, Vec<String>)>)>;

    fn tree() -> impl Strategy<Value = Spec> {
        prop::collection::vec(
            (
                "[a-c]{1,3}",
                prop::collection::vec(
                    ("[a-c]{1,3}", prop::collection::vec("[a-c]{1,3}", 0..3)),
                    0..3,
                ),
            ),
            0..5,
        )
    }

    fn nodes_of(spec: Spec) -> Vec<SymbolNode> {
        let mut line = 0;
        let mut next = || {
            line += 1;
            line
        };
        spec.into_iter()
            .map(|(name, kids)| {
                let at = next();
                let children = kids
                    .into_iter()
                    .map(|(name, leaves)| {
                        let at = next();
                        let leaves = leaves
                            .into_iter()
                            .map(|name| node(&name, 12, next(), 1, vec![]))
                            .collect();
                        node(&name, 23, at, 1, leaves)
                    })
                    .collect();
                node(&name, 2, at, 1, children)
            })
            .collect()
    }

    proptest! {
        #[test]
        fn every_match_shows_with_its_ancestors_in_order(spec in tree(), text in "[a-c]{0,2}") {
            let mut picker = picker(nodes_of(spec), BTreeSet::new());
            query(&mut picker, &text);
            let outline = picker.outline().unwrap_or_else(|| panic!("no outline"));
            let shown: Vec<usize> = (0..picker.len()).filter_map(|row| outline.row_symbol(row)).collect();
            prop_assert!(shown.windows(2).all(|pair| pair[0] < pair[1]));
            for &n in &shown {
                if let Some(up) = outline.symbol(n).and_then(|symbol| symbol.parent) {
                    prop_assert!(shown.contains(&up));
                }
            }
            if let Some(row) = picker.selected() {
                prop_assert!(!outline.is_context(row));
            }
            prop_assert_eq!(outline.matched(), (0..picker.len()).filter(|&row| !outline.is_context(row)).count());
        }
    }
}

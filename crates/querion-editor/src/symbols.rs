//! The symbol outline of the focused document and the search of the
//! workspace's symbols. The outline's symbols come from the document's
//! language server, or else from its Tree-sitter tree; they show as a
//! tree with guides, folds and a kind filter, and the preview pane shows
//! the selected symbol. The workspace search asks the server again for
//! every query.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher};
use querion_core::{RopeSlice, Selection};
use querion_syntax::SyntaxSymbol;

use crate::command::{Command, Context, Scope};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::jump::{Spot, Where};
use crate::mode::Mode;
use crate::navigate::Location;
use crate::picker::tree::{FOLDED, Folds, NAME_CELL, Node, Tree, haystack};
use crate::picker::{Cell, CellChar, CellStyle, Item, Items, Picker, PickerId, PickerKind, Target};
use crate::request::Request;
use crate::server_messages::ServerFailure;

/// The chars of a detail kept at most.
pub const DETAIL_CHARS: usize = querion_syntax::DETAIL_CHARS;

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
    let folded = querion_syntax::folded(line);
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
}

/// The outline of one document: its symbols, the folds, and the rows
/// the query and folds leave.
#[derive(Debug, Clone)]
pub struct Outline {
    pub(crate) document: DocumentId,
    /// The document's version the symbols are for.
    pub(crate) version: u64,
    symbols: Vec<Symbol>,
    tree: Tree,
    source: Option<SymbolSource>,
    /// The name paths of the folded symbols.
    folds: BTreeSet<Vec<String>>,
    unknown: Option<String>,
}

impl Outline {
    /// No symbols yet, `folds` folded once they land.
    #[must_use]
    pub fn new(document: DocumentId, folds: BTreeSet<Vec<String>>) -> Self {
        Self {
            document,
            version: 0,
            symbols: Vec::new(),
            tree: Tree::default(),
            source: None,
            folds,
            unknown: None,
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
        self.tree.matched()
    }

    /// The tag of an `@` word that names no kind.
    #[must_use]
    pub fn unknown_kind(&self) -> Option<&str> {
        self.unknown.as_deref()
    }

    pub(crate) const fn tree(&self) -> &Tree {
        &self.tree
    }

    #[cfg(test)]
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
        let (symbols, tree) = flattened(nodes, text);
        self.set_flat(symbols, tree, source, version);
    }

    /// As `set_symbols`, the symbols flattened already.
    pub(crate) fn set_flat(
        &mut self,
        symbols: Vec<Symbol>,
        tree: Vec<Node>,
        source: SymbolSource,
        version: u64,
    ) {
        self.symbols = symbols;
        self.tree.set_nodes(tree);
        self.source = Some(source);
        self.version = version;
        if !self.folds.is_empty() {
            for n in 0..self.symbols.len() {
                if self.tree.has_children(n) && self.folds.contains(&self.path(n)) {
                    self.tree.set_folded(n, true);
                }
            }
        }
    }

    /// The names from the root down to symbol `n`.
    pub(crate) fn path(&self, n: usize) -> Vec<String> {
        let mut path = Vec::new();
        let mut at = Some(n);
        while let Some(symbol) = at.and_then(|n| self.symbols.get(n)) {
            path.push(symbol.name.clone());
            at = at.and_then(|n| self.tree.parent(n));
        }
        path.reverse();
        path
    }

    /// The first symbol with name path `path`.
    pub(crate) fn find(&self, path: &[String]) -> Option<usize> {
        let mut at: Option<usize> = None;
        for name in path {
            let range = match at {
                Some(n) => n + 1..self.tree.node(n)?.end,
                None => 0..self.symbols.len(),
            };
            let depth = at
                .and_then(|n| self.tree.node(n))
                .map_or(0, |node| node.depth + 1);
            at = Some(range.into_iter().find(|&m| {
                self.tree.node(m).is_some_and(|node| node.depth == depth)
                    && self.symbols[m].name == *name
            })?);
        }
        at
    }

    /// The innermost symbol whose range holds `pos`; else the last one
    /// starting before it; `None` before the first.
    pub(crate) fn at(&self, pos: usize) -> Option<usize> {
        let depth = |n: usize| self.tree.node(n).map_or(0, |node| node.depth);
        innermost(&self.symbols, depth, pos, |_| true).or_else(|| {
            (0..self.symbols.len())
                .rev()
                .find(|&n| self.symbols[n].range.0 <= pos)
        })
    }

    /// Unfolds every ancestor of symbol `n`.
    pub(crate) fn reveal(&mut self, n: usize) {
        let mut at = self.tree.parent(n);
        while let Some(up) = at {
            self.set_fold(up, false);
            at = self.tree.parent(up);
        }
    }

    /// The rows for `query`: with an empty query the tree, folds
    /// applied; otherwise the symbols whose names match it and pass its
    /// `@` kind filter, with every ancestor as a context row, in
    /// document order and folds ignored.
    pub fn refresh(&mut self, query: &str) {
        let parsed = Query::parse(query);
        self.unknown.clone_from(&parsed.unknown);
        if parsed.empty {
            self.tree.show_all();
            return;
        }
        let pattern = (!parsed.text.is_empty())
            .then(|| Pattern::parse(&parsed.text, CaseMatching::Smart, Normalization::Smart));
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut chars = Vec::new();
        let scores: Vec<Option<u32>> = self
            .symbols
            .iter()
            .map(|symbol| {
                if !parsed.keeps(symbol.kind) {
                    return None;
                }
                match &pattern {
                    None => Some(0),
                    Some(pattern) => {
                        pattern.score(haystack(&symbol.name, &mut chars), &mut matcher)
                    }
                }
            })
            .collect();
        let symbols = &self.symbols;
        let mut indices = Vec::new();
        self.tree.show_matches(&scores, |n| {
            let Some(pattern) = &pattern else {
                return Vec::new();
            };
            indices.clear();
            pattern.indices(
                haystack(&symbols[n].name, &mut chars),
                &mut matcher,
                &mut indices,
            );
            indices.sort_unstable();
            indices.dedup();
            indices
                .iter()
                .map(|&index| CellChar {
                    cell: NAME_CELL,
                    index: index as usize,
                })
                .collect()
        });
    }

    #[cfg(test)]
    pub(crate) fn row_symbol(&self, row: usize) -> Option<usize> {
        self.tree.row_node(row)
    }

    #[cfg(test)]
    /// Whether row `row` is only an ancestor of a match.
    pub(crate) fn is_context(&self, row: usize) -> bool {
        self.tree.is_context(row)
    }

    /// The rows as picker items: guides, fold marker, icon and name
    /// drawn inline, then the folded mark, the detail and the line.
    #[must_use]
    pub fn items(&self) -> Vec<Item> {
        let leads = self.tree.leads();
        let mut items = Vec::with_capacity(leads.len());
        for (row, lead) in leads.into_iter().enumerate() {
            let Some(n) = self.tree.row_node(row) else {
                continue;
            };
            let symbol = &self.symbols[n];
            let context = self.tree.is_context(row);
            let mut tag = kind_tag(symbol.kind).to_owned();
            tag.push(' ');
            let name_style = if context {
                CellStyle::Dim
            } else if symbol.deprecated {
                CellStyle::Struck
            } else {
                CellStyle::Normal
            };
            let cells = [
                lead.guides,
                lead.fold,
                Cell::styled(
                    tag,
                    CellStyle::Kind {
                        kind: symbol.kind,
                        dim: context,
                    },
                ),
                Cell::new(symbol.name.as_str(), name_style, !context),
                if lead.folded {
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

impl Folds for Outline {
    fn tree(&self) -> &Tree {
        &self.tree
    }

    fn set_fold(&mut self, n: usize, folded: bool) {
        if !self.tree.set_folded(n, folded) {
            return;
        }
        let path = self.path(n);
        if folded {
            self.folds.insert(path);
        } else {
            self.folds.remove(&path);
        }
    }

    fn forget_folds(&mut self) {
        self.folds.clear();
    }
}

/// The symbols of `nodes` in document order, each with its place in
/// the tree; `text` is the text they are in.
pub(crate) fn flattened(nodes: Vec<SymbolNode>, text: RopeSlice<'_>) -> (Vec<Symbol>, Vec<Node>) {
    let mut symbols = Vec::new();
    let mut tree = Vec::new();
    flatten(nodes, None, 0, text, &mut symbols, &mut tree);
    (symbols, tree)
}

/// The innermost of the symbols `keep` lets through whose range holds
/// `pos`, the start inside and the end outside; an empty range holds its
/// start. `depth` gives each symbol's depth in the tree.
pub(crate) fn innermost(
    symbols: &[Symbol],
    depth: impl Fn(usize) -> usize,
    pos: usize,
    keep: impl Fn(usize) -> bool,
) -> Option<usize> {
    (0..symbols.len())
        .filter(|&n| {
            let (start, end) = symbols[n].range;
            start <= pos && pos < end.max(start + 1) && keep(n)
        })
        .max_by_key(|&n| depth(n))
}

fn flatten(
    nodes: Vec<SymbolNode>,
    parent: Option<usize>,
    depth: usize,
    text: RopeSlice<'_>,
    out: &mut Vec<Symbol>,
    tree: &mut Vec<Node>,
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
        });
        tree.push(Node {
            parent,
            depth,
            end: at + 1,
        });
        flatten(node.children, Some(at), depth + 1, text, out, tree);
        tree[at].end = out.len();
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

/// The pause in typing before the workspace picker asks again.
pub const WORKSPACE_PAUSE: Duration = Duration::from_millis(60);

const NO_SYMBOLS: &str = "no symbols for this file";

pub(crate) const BUILTIN: [Command; 2] = [
    Command {
        name: "symbol_picker",
        doc: "Pick from the focused file's symbols, shown as its outline; the view shows the selected one.",
        run: symbol_picker,
        scope: Scope::Text,
    },
    Command {
        name: "workspace_symbol_picker",
        doc: "Search the symbols of the workspace through the focused file's language server.",
        run: workspace_symbol_picker,
        scope: Scope::Text,
    },
];

#[allow(clippy::unnecessary_wraps)]
fn symbol_picker(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_outline(None, "", 0);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn workspace_symbol_picker(ctx: &mut Context<'_>) -> Result<(), EditorError> {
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
    /// The name path to select once the symbols land.
    select: Option<Vec<String>>,
    workspace: Option<WorkspaceAsk>,
}

impl Editor {
    /// Opens the outline of the focused document and asks for its
    /// symbols: of its language server when it lists them, else of its
    /// tree. Symbols the document keeps for the breadcrumbs fill it at
    /// once when they are of its text and from that source. `select` is
    /// the name path to select once they land, else the innermost symbol
    /// holding the cursor.
    pub(crate) fn open_outline(&mut self, select: Option<Vec<String>>, query: &str, cursor: usize) {
        if self.window.mode == Mode::Insert {
            return;
        }
        let document = self.focused_view().document();
        let doc = self.focused_document();
        let lsp = doc
            .features
            .as_ref()
            .is_some_and(|features| features.document_symbols);
        if !lsp && doc.syntax.is_none() {
            let message = self
                .no_server(document)
                .unwrap_or_else(|| NO_SYMBOLS.to_owned());
            self.set_message(message);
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
        if let Some(open) = &mut self.window.picker {
            open.set_query(query, cursor);
        }
        self.pickers.symbols.select = select;
        let source = if lsp {
            SymbolSource::Lsp
        } else {
            SymbolSource::Syntax
        };
        let doc = self.focused_document();
        let version = doc.version;
        if let Some((symbols, tree)) = doc.symbols.fresh(source, version) {
            self.pickers.symbols.outline = None;
            self.fill_outline(picker, document, (symbols, tree), source, version);
            return;
        }
        self.ask_outline(picker, document, lsp);
    }

    fn ask_outline(&mut self, picker: PickerId, document: DocumentId, lsp: bool) {
        let seq = self.asks.next_seq(self.window.id);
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
                self.outline_failed(picker, NO_SYMBOLS.into());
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
        self.window
            .picker
            .as_ref()
            .filter(|open| open.id() == picker)
            .and_then(Picker::outline)
    }

    fn outline_failed(&mut self, picker: PickerId, failure: ServerFailure) {
        if let Some(open) = &mut self.window.picker
            && open.id() == picker
        {
            open.stop_walking();
            self.show_failure(failure);
        }
    }

    /// The answer to `Request::DocumentSymbols`: shown when it is for the
    /// open outline and the text it was asked on; a failed request asks
    /// the tree instead, and says why without one. True when taken.
    pub(crate) fn document_symbols_result_here(
        &mut self,
        seq: u64,
        result: Result<Vec<SymbolNode>, ServerFailure>,
    ) -> bool {
        let Some(ask) = self
            .pickers
            .symbols
            .outline
            .take_if(|ask| ask.seq == seq && ask.source == SymbolSource::Lsp)
        else {
            return false;
        };
        let failure = match result {
            Ok(nodes) => return self.take_symbols(ask, nodes),
            Err(failure) => failure,
        };
        if self.open_outline_id(ask.picker).is_none() {
            return false;
        }
        if self
            .documents
            .get(&ask.document)
            .is_some_and(|doc| doc.syntax.is_none())
        {
            self.outline_failed(ask.picker, failure);
            return true;
        }
        self.ask_outline(ask.picker, ask.document, false);
        true
    }

    /// The answer to `Request::SyntaxSymbols`, in bytes of the text it
    /// was asked on. True when taken.
    pub(crate) fn syntax_symbols_result_here(
        &mut self,
        seq: u64,
        symbols: Vec<SyntaxSymbol>,
    ) -> bool {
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

    /// An answer for the outline, kept for the breadcrumbs too unless
    /// the server gave none and the tree may have some.
    fn take_symbols(&mut self, ask: OutlineAsk, nodes: Vec<SymbolNode>) -> bool {
        if self.open_outline_id(ask.picker).is_none() {
            return false;
        }
        let Some(doc) = self
            .documents
            .get_mut(&ask.document)
            .filter(|doc| doc.version == ask.version)
        else {
            return false;
        };
        let flat = flattened(nodes, doc.rope.slice(..));
        let unsure = flat.0.is_empty() && ask.source == SymbolSource::Lsp && doc.syntax.is_some();
        if !unsure {
            doc.symbols
                .store(flat.0.clone(), flat.1.clone(), ask.source, ask.version);
        }
        self.fill_outline(ask.picker, ask.document, flat, ask.source, ask.version);
        true
    }

    /// Shows `flat`, the symbols of `document` at `version`, in the
    /// outline `picker`, selecting the name path asked for or the
    /// symbol at the cursor.
    fn fill_outline(
        &mut self,
        picker: PickerId,
        document: DocumentId,
        (symbols, tree): (Vec<Symbol>, Vec<Node>),
        source: SymbolSource,
        version: u64,
    ) {
        if self.open_outline_id(picker).is_none() {
            return;
        }
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let text = doc.rope.slice(..);
        let select = self.pickers.symbols.select.take();
        let cursor = (self.focused_view().document == document).then(|| {
            crate::cursor::cursor_position(text, self.focused_view().selection().primary())
        });
        let empty = symbols.is_empty();
        if let Some(open) = &mut self.window.picker {
            open.change_outline(|outline| {
                outline.set_flat(symbols, tree, source, version);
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
    }

    /// Asks for the open outline's symbols again when its document
    /// changed since they were asked for.
    pub(crate) fn queue_outline(&mut self) {
        let Some(picker) = &self.window.picker else {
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

    /// What closing a picker does for the outline: its folds are kept.
    /// The selected symbol's name path.
    pub(crate) fn close_outline(&mut self, picker: &Picker) -> Option<Vec<String>> {
        let outline = picker.outline()?;
        self.pickers
            .symbols
            .folds
            .insert(outline.document, outline.folds().clone());
        self.pickers.symbols.outline = None;
        picker.selected_symbol().map(|n| outline.path(n))
    }

    /// Drops the outline folds of a document that closes.
    pub(crate) fn forget_folds(&mut self, document: DocumentId) {
        self.pickers.symbols.folds.remove(&document);
    }

    /// Opens the workspace symbol picker for `query` and asks the focused
    /// document's server at once.
    pub(crate) fn open_workspace_symbols(&mut self, query: &str, cursor: usize) {
        if self.window.mode == Mode::Insert {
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
        if let Some(open) = &mut self.window.picker {
            open.set_query(query, cursor);
        }
        self.pickers.symbols.workspace = None;
        self.ask_workspace(picker, document, query.to_owned());
    }

    fn ask_workspace(&mut self, picker: PickerId, document: DocumentId, query: String) {
        let seq = self.asks.next_seq(self.window.id);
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
        if let Some(open) = &mut self.window.picker
            && open.id() == picker
        {
            open.start_walking();
        }
    }

    /// After a key in the workspace picker: a query changed since the one
    /// asked is asked once typing pauses.
    pub(crate) fn note_workspace_query(&mut self, now: Instant) {
        let Some(picker) = &self.window.picker else {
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
        if self.window.picker.as_ref().map(Picker::id) != Some(ask.picker) {
            self.pickers.symbols.workspace = None;
            return;
        }
        self.ask_workspace(ask.picker, ask.document, ask.query);
    }

    /// The answer to `Request::WorkspaceSymbols`: its rows replace the
    /// shown ones unless an answer to a newer request is shown. True when
    /// taken.
    pub(crate) fn workspace_symbols_result_here(
        &mut self,
        seq: u64,
        result: Result<Vec<WorkspaceSymbolRow>, ServerFailure>,
    ) -> bool {
        let Some(ask) = self.pickers.symbols.workspace.as_mut() else {
            return false;
        };
        if seq <= ask.shown || seq > ask.asked {
            return false;
        }
        let picker = ask.picker;
        if self.window.picker.as_ref().map(Picker::id) != Some(picker) {
            return false;
        }
        ask.shown = seq;
        let waiting = ask.asked > seq || ask.due.is_some();
        let rows = match result {
            Ok(rows) => rows,
            Err(failure) => {
                self.show_failure(failure);
                if let Some(open) = &mut self.window.picker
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
        if let Some(open) = &mut self.window.picker {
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
pub(crate) fn node_of(symbol: SyntaxSymbol, text: RopeSlice<'_>) -> SymbolNode {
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
    use proptest::prelude::*;
    use querion_core::Rope;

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
                let cells: String = item.cells[..=4].iter().map(|cell| cell.sketch()).collect();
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

    fn key(text: &str) -> querion_config::Key {
        querion_config::Key::parse(text).unwrap_or_else(|err| panic!("{err}"))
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
                if let Some(up) = outline.tree().parent(n) {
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

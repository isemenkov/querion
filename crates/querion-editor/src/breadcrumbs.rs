//! The symbols each shown document keeps for the breadcrumbs over its
//! views, where the cursor is among them, and what a click on a part of
//! the breadcrumbs opens. The symbols come from the language server or
//! the tree as the outline's do, moved with every edit and asked for
//! again once typing pauses.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use querion_core::{Assoc, ChangeSet};
use querion_syntax::SyntaxSymbol;

use crate::command::Invocation;
use crate::cursor::cursor_position;
use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::file_icon::FileIcon;
use crate::mode::Mode;
use crate::picker::tree::Node;
use crate::request::Request;
use crate::server_messages::ServerFailure;
use crate::symbols::{Symbol, SymbolNode, SymbolSource, flattened, innermost, node_of};
use crate::view::ViewId;

/// How long after the last edit a document's symbols are asked again.
pub const SYMBOLS_DEBOUNCE: Duration = Duration::from_millis(300);

/// A request for a document's symbols waiting for its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CacheAsk {
    seq: u64,
    version: u64,
    source: SymbolSource,
}

/// A document's symbols as the breadcrumbs use them: flattened in
/// document order, moved with every edit since they were asked for, and
/// how far asking for them again is.
#[derive(Debug, Clone, Default)]
pub(crate) struct SymbolCache {
    symbols: Vec<Symbol>,
    tree: Vec<Node>,
    /// The symbols whose text an edit deleted.
    gone: Vec<bool>,
    /// The source and the version of the text the symbols were asked on.
    of: Option<(SymbolSource, u64)>,
    /// The version asked at last and whether the server was wanted then.
    asked: Option<(u64, bool)>,
    asking: Option<CacheAsk>,
    /// The version to ask at once its time comes.
    due: Option<(u64, Instant)>,
}

impl SymbolCache {
    /// The symbols when they are of `version` from `source`.
    pub(crate) fn fresh(
        &self,
        source: SymbolSource,
        version: u64,
    ) -> Option<(Vec<Symbol>, Vec<Node>)> {
        (self.of == Some((source, version))).then(|| (self.symbols.clone(), self.tree.clone()))
    }

    pub(crate) fn store(
        &mut self,
        symbols: Vec<Symbol>,
        tree: Vec<Node>,
        source: SymbolSource,
        version: u64,
    ) {
        self.gone = vec![false; symbols.len()];
        self.symbols = symbols;
        self.tree = tree;
        self.of = Some((source, version));
    }

    /// Moves the symbols with the text `changes` makes: text inserted at
    /// a range's ends stays outside it; a range whose text is deleted is
    /// gone.
    pub(crate) fn edited(&mut self, changes: &ChangeSet) {
        if self.symbols.is_empty() || changes.is_identity() {
            return;
        }
        let mut positions: Vec<(usize, Assoc)> = self
            .symbols
            .iter()
            .flat_map(|symbol| {
                [
                    (symbol.range.0, Assoc::After),
                    (symbol.range.1, Assoc::Before),
                    (symbol.selection.0, Assoc::After),
                    (symbol.selection.1, Assoc::Before),
                ]
            })
            .collect();
        changes.map_positions(&mut positions);
        let (fours, _) = positions.as_chunks::<4>();
        for ((symbol, gone), [(start, _), (end, _), (from, _), (to, _)]) in
            self.symbols.iter_mut().zip(&mut self.gone).zip(fours)
        {
            if symbol.range.0 < symbol.range.1 && end <= start {
                *gone = true;
            }
            symbol.range = (*start, (*end).max(*start));
            symbol.selection = (*from, (*to).max(*from));
        }
    }

    /// Forgets what was asked, so the symbols are asked for at once.
    pub(crate) fn ask_again(&mut self) {
        self.asked = None;
        self.asking = None;
        self.due = None;
    }

    /// The symbols holding `pos`, outermost first.
    fn chain(&self, pos: usize) -> Vec<usize> {
        let depth = |n: usize| self.tree.get(n).map_or(0, |node| node.depth);
        let mut chain = Vec::new();
        let mut at = innermost(&self.symbols, depth, pos, |n| !self.gone[n]);
        while let Some(n) = at {
            chain.push(n);
            at = self.tree.get(n).and_then(|node| node.parent);
        }
        chain.reverse();
        chain
    }
}

/// A symbol of the breadcrumbs: its name and LSP `SymbolKind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    pub name: String,
    pub kind: u32,
}

/// The kind of a crumb that is no symbol, as a result's statement:
/// drawn without an icon, a click on it opens nothing.
pub const NOT_A_SYMBOL: u32 = 0;

/// What the breadcrumbs over a view show: the directories down to its
/// document, the document's name, icon and marks, and the symbols
/// holding the view's primary cursor, outermost first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Breadcrumbs {
    /// From the project root, else `~`, else `/`; each with the
    /// directory a click opens.
    pub dirs: Vec<(String, PathBuf)>,
    /// The file name, `[scratch]` without a path, `commit` for the
    /// commit message, a generated document's name.
    pub file: String,
    /// The file's type; `None` without a path.
    pub icon: Option<FileIcon>,
    pub modified: bool,
    pub read_only: bool,
    pub symbols: Vec<Crumb>,
}

/// A part of the breadcrumbs a click lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreadcrumbPart {
    /// The directory at this index of `Breadcrumbs::dirs`.
    Dir(usize),
    File,
    /// The symbol at this index of `Breadcrumbs::symbols`.
    Symbol(usize),
}

/// The directories of `path`'s parent as the breadcrumbs show them:
/// under `root` from it, else under `home` from `~`, else from `/`.
fn dirs_of(path: &Path, root: &Path, home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let Some(parent) = path.parent() else {
        return Vec::new();
    };
    let (mut dirs, base, rest) = if !root.as_os_str().is_empty()
        && let Ok(rest) = parent.strip_prefix(root)
    {
        (Vec::new(), root.to_path_buf(), rest)
    } else if let Some(home) = home
        && let Ok(rest) = parent.strip_prefix(home)
    {
        (
            vec![("~".to_owned(), home.to_path_buf())],
            home.to_path_buf(),
            rest,
        )
    } else {
        let top = parent.ancestors().last().unwrap_or(parent).to_path_buf();
        let rest = parent.strip_prefix(&top).unwrap_or(parent);
        (vec![(top.display().to_string(), top.clone())], top, rest)
    };
    let mut at = base;
    for part in rest {
        at.push(part);
        dirs.push((part.to_string_lossy().into_owned(), at.clone()));
    }
    dirs
}

impl Editor {
    /// Whether the views' documents keep their symbols for the
    /// breadcrumbs.
    #[must_use]
    pub const fn breadcrumbs_on(&self) -> bool {
        self.breadcrumbs
    }

    /// Off until the binary turns it on from `breadcrumbs`.
    pub const fn set_breadcrumbs(&mut self, on: bool) {
        self.breadcrumbs = on;
    }

    /// What the breadcrumbs over `view` show; `None` for an unknown view.
    #[must_use]
    pub fn breadcrumbs(&self, view: ViewId) -> Option<Breadcrumbs> {
        let shown = self.views.get(&view)?;
        let doc = self.documents.get(&shown.document)?;
        if let Some(grid) = self.database_grid(shown.document) {
            let symbols = (!grid.statement().is_empty())
                .then(|| Crumb {
                    name: grid.statement().to_owned(),
                    kind: NOT_A_SYMBOL,
                })
                .into_iter()
                .collect();
            return Some(Breadcrumbs {
                file: self
                    .result_session(shown.document)
                    .unwrap_or_else(|| doc.name()),
                read_only: doc.read_only().is_some(),
                symbols,
                ..Breadcrumbs::default()
            });
        }
        let message = self.git_message_name(shown.document);
        let path = doc
            .path()
            .filter(|_| message.is_none() && !doc.is_generated());
        let file = message.map_or_else(|| doc.name(), str::to_owned);
        let dirs =
            path.map_or_default(|path| dirs_of(path, &self.project_root, self.home.as_deref()));
        let pos = cursor_position(doc.rope.slice(..), shown.selection.primary());
        let symbols = if self.breadcrumbs {
            let cache = &doc.symbols;
            cache
                .chain(pos)
                .into_iter()
                .map(|n| Crumb {
                    name: cache.symbols[n].name.clone(),
                    kind: cache.symbols[n].kind,
                })
                .collect()
        } else {
            Vec::new()
        };
        Some(Breadcrumbs {
            dirs,
            icon: path.map(|path| FileIcon::for_name(&path.to_string_lossy(), false)),
            file,
            modified: doc.is_modified(),
            read_only: doc.read_only().is_some(),
            symbols,
        })
    }

    /// A click on `part` of the breadcrumbs over `view`: focuses the
    /// view, leaves insert mode, then opens the outline with that symbol
    /// selected, or the explorer in that directory, or the file's, with
    /// the next part selected. False when a prompt, a picker or a paste
    /// has the input.
    ///
    /// # Errors
    ///
    /// `UnknownView`, or leaving insert mode's own error.
    pub fn click_breadcrumb(
        &mut self,
        view: ViewId,
        part: BreadcrumbPart,
        now: Instant,
    ) -> Result<bool, EditorError> {
        self.view(view)?;
        if self.pointer_refused() {
            return Ok(false);
        }
        self.clear_message();
        self.focus(view)?;
        if self.window.mode == Mode::Insert {
            self.run("normal_mode", Invocation::new(now))?;
        }
        let Some(crumbs) = self.breadcrumbs(view) else {
            return Ok(true);
        };
        let path = self.focused_document().path().map(Path::to_path_buf);
        match part {
            BreadcrumbPart::Symbol(n)
                if crumbs
                    .symbols
                    .get(n)
                    .is_some_and(|c| c.kind == NOT_A_SYMBOL) => {}
            BreadcrumbPart::Symbol(n) => {
                let names: Vec<String> = crumbs
                    .symbols
                    .iter()
                    .take(n + 1)
                    .map(|crumb| crumb.name.clone())
                    .collect();
                self.open_outline(Some(names), "", 0);
            }
            BreadcrumbPart::File => self.explorer_here(),
            BreadcrumbPart::Dir(n) => {
                let Some((_, dir)) = crumbs.dirs.get(n) else {
                    return Ok(true);
                };
                let next = crumbs
                    .dirs
                    .get(n + 1)
                    .map(|(_, next)| next.clone())
                    .or(path);
                self.open_explorer(dir.clone(), next);
            }
        }
        Ok(true)
    }

    /// Asks for the symbols of every shown document never asked or edited
    /// since, with the breadcrumbs on; an edited one waits until no edit
    /// came for `SYMBOLS_DEBOUNCE`. One request per document is out at a
    /// time.
    pub(crate) fn queue_breadcrumb_symbols(&mut self) {
        if !self.breadcrumbs {
            return;
        }
        let now = Instant::now();
        let shown: Vec<DocumentId> = self.views.values().map(|view| view.document).collect();
        let mut asks = Vec::new();
        for (&document, doc) in &mut self.documents {
            if !shown.contains(&document) {
                continue;
            }
            let Some(lsp) = wanted(doc) else {
                continue;
            };
            let cache = &mut doc.symbols;
            let held = cache.of.is_some_and(|(source, version)| {
                version == doc.version && (source == SymbolSource::Lsp) == lsp
            });
            if held || cache.asked == Some((doc.version, lsp)) {
                if held && cache.asking.is_none() {
                    cache.asked = Some((doc.version, lsp));
                }
                cache.due = None;
                continue;
            }
            match cache.asked {
                Some((_, was)) if was == lsp => {
                    if cache.due.is_none_or(|(version, _)| version != doc.version) {
                        cache.due = Some((doc.version, now + SYMBOLS_DEBOUNCE));
                    }
                }
                _ if cache.asking.is_none() => asks.push(document),
                _ => {}
            }
        }
        for document in asks {
            self.ask_cached_symbols(document, None);
        }
    }

    /// Asks for `document`'s symbols: of `source`, else of its server
    /// when it lists them, else of its tree. Nothing while the tree is
    /// not parsed yet.
    fn ask_cached_symbols(&mut self, document: DocumentId, source: Option<SymbolSource>) {
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let Some(lsp) = wanted(doc) else {
            return;
        };
        let source = source.unwrap_or(if lsp {
            SymbolSource::Lsp
        } else {
            SymbolSource::Syntax
        });
        let request = match source {
            SymbolSource::Lsp => None,
            SymbolSource::Syntax => {
                let Some((syntax, tree)) = doc
                    .syntax
                    .as_ref()
                    .and_then(|syntax| Some((syntax, syntax.tree()?)))
                else {
                    return;
                };
                Some((syntax.grammar(), tree.clone(), doc.rope.clone()))
            }
        };
        let version = doc.version;
        let seq = self.asks.next_seq(self.window.id);
        if let Some((grammar, tree, text)) = request {
            self.requests.push(Request::SyntaxSymbols {
                document,
                seq,
                grammar,
                tree,
                text,
            });
        } else {
            self.flush_changes(document);
            self.requests
                .push(Request::DocumentSymbols { document, seq });
        }
        if let Some(doc) = self.documents.get_mut(&document) {
            let cache = &mut doc.symbols;
            cache.asked = Some((version, lsp));
            cache.asking = Some(CacheAsk {
                seq,
                version,
                source,
            });
            cache.due = None;
        }
    }

    /// When an edited document's symbols are due.
    pub(crate) fn breadcrumbs_deadline(&self) -> Option<Instant> {
        self.documents
            .values()
            .filter(|doc| doc.symbols.asking.is_none())
            .filter_map(|doc| doc.symbols.due.map(|(_, at)| at))
            .min()
    }

    /// Asks for the symbols due at `now`.
    pub(crate) fn breadcrumbs_tick(&mut self, now: Instant) {
        let due: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, doc)| {
                doc.symbols.asking.is_none() && doc.symbols.due.is_some_and(|(_, at)| at <= now)
            })
            .map(|(&id, _)| id)
            .collect();
        for document in due {
            self.ask_cached_symbols(document, None);
        }
    }

    /// The document whose symbols request `seq` is.
    pub(crate) fn breadcrumbs_asker(&self, seq: u64) -> Option<DocumentId> {
        self.documents
            .iter()
            .find(|(_, doc)| doc.symbols.asking.is_some_and(|ask| ask.seq == seq))
            .map(|(&id, _)| id)
    }

    /// The answer of `document`'s server to request `seq`: kept when it
    /// is for the text as it is, else the text as it is asked for; an
    /// empty or failed answer asks the tree when there is one.
    pub(crate) fn breadcrumbs_server_result(
        &mut self,
        document: DocumentId,
        seq: u64,
        result: Result<Vec<SymbolNode>, ServerFailure>,
    ) -> bool {
        let Some(ask) = self.take_cache_ask(document, seq, SymbolSource::Lsp) else {
            return false;
        };
        let Some(doc) = self.documents.get_mut(&document) else {
            return false;
        };
        if doc.version != ask.version {
            self.ask_cached_symbols(document, None);
            return true;
        }
        let tree = doc
            .syntax
            .as_ref()
            .is_some_and(|syntax| syntax.tree().is_some());
        match result {
            Ok(nodes) if !nodes.is_empty() || !tree => {
                let (symbols, flat) = flattened(nodes, doc.rope.slice(..));
                doc.symbols
                    .store(symbols, flat, SymbolSource::Lsp, ask.version);
            }
            _ if tree => self.ask_cached_symbols(document, Some(SymbolSource::Syntax)),
            _ => {}
        }
        true
    }

    /// The tree's answer to `document`'s request `seq`, in bytes of the
    /// text it was asked on: kept when it is for the text as it is, else
    /// the text as it is asked for.
    pub(crate) fn breadcrumbs_syntax_result(
        &mut self,
        document: DocumentId,
        seq: u64,
        symbols: Vec<SyntaxSymbol>,
    ) -> bool {
        let Some(ask) = self.take_cache_ask(document, seq, SymbolSource::Syntax) else {
            return false;
        };
        let Some(doc) = self.documents.get_mut(&document) else {
            return false;
        };
        if doc.version != ask.version {
            self.ask_cached_symbols(document, None);
            return true;
        }
        let text = doc.rope.slice(..);
        let nodes = symbols
            .into_iter()
            .map(|symbol| node_of(symbol, text))
            .collect();
        let (symbols, tree) = flattened(nodes, text);
        doc.symbols
            .store(symbols, tree, SymbolSource::Syntax, ask.version);
        true
    }

    fn take_cache_ask(
        &mut self,
        document: DocumentId,
        seq: u64,
        source: SymbolSource,
    ) -> Option<CacheAsk> {
        self.documents
            .get_mut(&document)?
            .symbols
            .asking
            .take_if(|ask| ask.seq == seq && ask.source == source)
    }
}

/// Whether the document's symbols come from its server; `None` without
/// a server that lists them or a grammar.
fn wanted(doc: &Document) -> Option<bool> {
    let lsp = doc
        .features
        .as_ref()
        .is_some_and(|features| features.document_symbols);
    (lsp || doc.syntax.is_some()).then_some(lsp)
}

#[cfg(test)]
mod tests {
    use querion_core::{Edit, Rope};

    use super::*;

    fn symbol(name: &str, range: (usize, usize)) -> SymbolNode {
        SymbolNode {
            name: name.to_owned(),
            kind: 12,
            detail: None,
            deprecated: false,
            range,
            selection: (range.0, range.0 + 1),
            children: Vec::new(),
        }
    }

    /// `outer` 10..50 holding `a` 12..20 and `b` 30..40 holding `c`
    /// 32..36, then `last` 60..70.
    fn cache() -> SymbolCache {
        let text = Rope::from_str(&"x".repeat(100));
        let mut b = symbol("b", (30, 40));
        b.children.push(symbol("c", (32, 36)));
        let mut outer = symbol("outer", (10, 50));
        outer.children = vec![symbol("a", (12, 20)), b];
        let (symbols, tree) = flattened(vec![outer, symbol("last", (60, 70))], text.slice(..));
        let mut cache = SymbolCache::default();
        cache.store(symbols, tree, SymbolSource::Lsp, 1);
        cache
    }

    fn names(cache: &SymbolCache, pos: usize) -> Vec<String> {
        cache
            .chain(pos)
            .into_iter()
            .map(|n| cache.symbols[n].name.clone())
            .collect()
    }

    fn edit(cache: &mut SymbolCache, at: usize, delete: usize, insert: &str) {
        let changes = ChangeSet::from_edits(200, [Edit::replace(at, at + delete, insert)])
            .unwrap_or_else(|err| panic!("{err}"));
        cache.edited(&changes);
    }

    #[test]
    fn the_chain_holds_the_cursor_outermost_first() {
        let cache = cache();
        assert_eq!(names(&cache, 0), Vec::<String>::new());
        assert_eq!(names(&cache, 10), ["outer"]);
        assert_eq!(names(&cache, 12), ["outer", "a"]);
        assert_eq!(names(&cache, 20), ["outer"]);
        assert_eq!(names(&cache, 33), ["outer", "b", "c"]);
        assert_eq!(names(&cache, 36), ["outer", "b"]);
        assert_eq!(names(&cache, 49), ["outer"]);
        assert_eq!(names(&cache, 50), Vec::<String>::new());
        assert_eq!(names(&cache, 65), ["last"]);
    }

    #[test]
    fn edits_move_grow_or_keep_ranges() {
        let mut cache = cache();
        edit(&mut cache, 0, 0, "yy");
        assert_eq!(cache.symbols[0].range, (12, 52));
        edit(&mut cache, 12, 0, "zz");
        assert_eq!(cache.symbols[0].range, (14, 54));
        assert_eq!(cache.symbols[1].range, (16, 24));
        edit(&mut cache, 54, 0, "w");
        assert_eq!(cache.symbols[0].range, (14, 54));
        edit(&mut cache, 20, 0, "q");
        assert_eq!(cache.symbols[1].range, (16, 25));
        assert_eq!(cache.of, Some((SymbolSource::Lsp, 1)));
    }

    #[test]
    fn a_deleted_symbol_leaves_the_chain() {
        let mut cache = cache();
        edit(&mut cache, 31, 6, "");
        assert_eq!(cache.symbols[3].range, (31, 31));
        assert_eq!(names(&cache, 31), ["outer", "b"]);
        edit(&mut cache, 30, 4, "");
        assert_eq!(names(&cache, 30), ["outer"]);
    }

    #[test]
    fn fresh_needs_the_source_and_version() {
        let cache = cache();
        assert!(cache.fresh(SymbolSource::Lsp, 1).is_some());
        assert!(cache.fresh(SymbolSource::Syntax, 1).is_none());
        assert!(cache.fresh(SymbolSource::Lsp, 2).is_none());
    }

    #[test]
    fn dirs_start_at_the_root_home_or_slash() {
        let home = Path::new("/home/u");
        let root = Path::new("/home/u/p");
        let shown = |path: &str| -> Vec<(String, String)> {
            dirs_of(Path::new(path), root, Some(home))
                .into_iter()
                .map(|(name, dir)| (name, dir.display().to_string()))
                .collect()
        };
        let pair = |name: &str, dir: &str| (name.to_owned(), dir.to_owned());
        assert_eq!(shown("/home/u/p/a.rs"), []);
        assert_eq!(
            shown("/home/u/p/src/ui/a.rs"),
            [pair("src", "/home/u/p/src"), pair("ui", "/home/u/p/src/ui")]
        );
        assert_eq!(
            shown("/home/u/.config/g.toml"),
            [pair("~", "/home/u"), pair(".config", "/home/u/.config")]
        );
        assert_eq!(shown("/etc/hosts"), [pair("/", "/"), pair("etc", "/etc")]);
        assert_eq!(shown("/hosts"), [pair("/", "/")]);
        assert_eq!(
            dirs_of(Path::new("/etc/hosts"), Path::new(""), None).len(),
            2
        );
    }
}

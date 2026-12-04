//! The popups a language server's answers fill: hover with the
//! diagnostics under the cursor, the completion menu and signature help.
//! Each request carries a sequence number; an answer that is not the
//! latest of its kind is dropped, as are hover and signature answers
//! for a changed text. A completion answer survives typing inside the
//! word it was asked in: its ranges are mapped through the changes since.
//! The menu also offers the words of the open documents after the
//! server's items, and alone for a document without a server. On a path
//! before the cursor it offers that directory's entries first, read on a
//! worker, and no words. In a document bound to a database it offers the
//! schema's names first, from the cache at once.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use querion_config::{Key, KeyCode, Languages, Modifiers};
use querion_core::grapheme::snap_to_grapheme_next;
use querion_core::position::Encoding as PositionEncoding;
use querion_core::{Assoc, ChangeSet, Operation, Range, Transaction};

use crate::command::{Command, Context, Scope};
use crate::commands;
use crate::completion::{self, CompletionItem, Source, is_word, word_start};
use crate::completion_style::{Rules, Shown, Style};
use crate::cursor;
use crate::diagnostic;
use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::explorer::DirEntry;
use crate::input::KeyPress;
use crate::markup::{Markup, Role};
use crate::mode::Mode;
use crate::motion::{Class, class_of};
use crate::path_complete::{self, PathToken};
use crate::request::Request;
use crate::schema_complete::{DATABASE_ITEMS, Pool};
use crate::server_messages::ServerFailure;
use crate::signature::SignatureHelp;
use crate::sync;
use crate::view::ViewId;
use crate::words::{self, WORD_ITEMS, WordSource};

pub(crate) const BUILTIN: [Command; 3] = [
    Command {
        name: "hover",
        doc: "Show the diagnostics and the language server's documentation under the cursor.",
        run: hover,
        scope: Scope::Text,
    },
    Command {
        name: "completion",
        doc: "Show completions at the cursor: a directory's entries after a path, the database's names in a bound document, the language server's, then words from open documents. Insert mode only.",
        run: completion,
        scope: Scope::Text,
    },
    Command {
        name: "signature_help",
        doc: "Show the signature of the call around the cursor. Insert mode only.",
        run: signature_help,
        scope: Scope::Text,
    },
];

/// Rows the completion menu shows at most.
pub const MENU_ROWS: usize = 10;
/// Cells the completion menu is wide at most.
pub const MENU_CELLS: usize = 60;
const RESOLVE_DELAY: Duration = Duration::from_millis(100);

/// Hover text or documentation as a server sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    pub markdown: bool,
    pub text: String,
}

impl Doc {
    #[must_use]
    pub fn markup(&self, languages: &Languages) -> Markup {
        if self.markdown {
            Markup::markdown(&self.text, languages)
        } else {
            Markup::plain(&self.text)
        }
    }
}

/// What a document's language server answers beyond sync.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct ServerFeatures {
    /// The command the server was started with, which picks how its
    /// completion items are shown.
    pub server: String,
    pub hover: bool,
    /// Trigger strings, when the server completes.
    pub completion: Option<Vec<String>>,
    pub resolve: bool,
    /// Trigger and retrigger strings, when the server has signature help.
    pub signature: Option<(Vec<String>, Vec<String>)>,
    pub definition: bool,
    pub declaration: bool,
    pub type_definition: bool,
    pub implementation: bool,
    pub references: bool,
    /// Whether the server prepares a rename first, when it renames.
    pub rename: Option<bool>,
    pub code_action: bool,
    pub formatting: bool,
    pub range_formatting: bool,
    pub document_symbols: bool,
    pub workspace_symbols: bool,
    pub document_colors: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionTrigger {
    Invoked,
    Character(String),
    /// Again, for a list the server marked incomplete.
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureTrigger {
    Invoked,
    Character(String),
    ContentChange,
}

/// When completion asks by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct CompletionSettings {
    pub auto: bool,
    /// Word chars before the cursor needed to ask.
    pub trigger_len: usize,
    /// Time without another key before asking.
    pub delay: Duration,
    /// Whether the menu offers words from the open documents; off until
    /// the config turns it on, so an editor without one asks for no
    /// index.
    pub words: bool,
    /// Whether the menu offers a directory's entries after a path; off
    /// until the config turns it on, so an editor without one reads no
    /// directory.
    pub paths: bool,
    /// Whether menu rows show items as code colored by the grammar, or
    /// labels colored by kind; off until the config turns it on.
    pub syntax: bool,
}

impl Default for CompletionSettings {
    fn default() -> Self {
        Self {
            auto: true,
            trigger_len: 2,
            delay: Duration::from_millis(250),
            words: false,
            paths: false,
            syntax: false,
        }
    }
}

/// The hover popup: the diagnostics under the cursor, then the server's
/// documentation once it comes.
#[derive(Debug, Clone)]
pub struct HoverPopup {
    view: ViewId,
    document: DocumentId,
    anchor: usize,
    markup: Markup,
    diagnostics: bool,
    scroll: usize,
}

impl HoverPopup {
    #[must_use]
    pub const fn view(&self) -> ViewId {
        self.view
    }

    /// The char the popup is anchored at.
    #[must_use]
    pub const fn anchor(&self) -> usize {
        self.anchor
    }

    #[must_use]
    pub const fn markup(&self) -> &Markup {
        &self.markup
    }

    /// The first row shown.
    #[must_use]
    pub const fn scroll(&self) -> usize {
        self.scroll
    }
}

#[derive(Debug, Clone)]
struct Asking {
    seq: u64,
    view: ViewId,
    document: DocumentId,
    /// Where the word asked for starts in the text now: on a path, its
    /// query.
    start: usize,
    /// From the text the request was made on to the text now.
    since: ChangeSet,
    incomplete: bool,
    /// The directory of the path it was asked on.
    path: Option<PathBuf>,
    /// Whether the user asked with a command.
    commanded: bool,
}

/// The directory of the path a menu is on.
#[derive(Debug, Clone)]
struct PathMenu {
    dir: PathBuf,
    /// Whether its path items include hidden entries; `None` before the
    /// listing came.
    hidden: Option<bool>,
}

#[derive(Debug, Clone)]
struct PathAsk {
    seq: u64,
    view: ViewId,
    document: DocumentId,
    dir: PathBuf,
}

/// The last listing read, kept while the cursor stays on a path in its
/// directory.
#[derive(Debug, Clone)]
struct Listing {
    view: ViewId,
    document: DocumentId,
    dir: PathBuf,
    entries: Vec<DirEntry>,
}

/// The database's items of a menu: what they were picked from, for the
/// query they were picked for, and whether every match was kept.
#[derive(Debug, Clone)]
struct DatabasePick {
    pool: Pool,
    query: String,
    full: bool,
}

/// The completion menu.
#[derive(Debug, Clone)]
pub struct Menu {
    view: ViewId,
    document: DocumentId,
    seq: u64,
    start: usize,
    since: ChangeSet,
    /// The path items, then the database's, then the server's, then the
    /// word items.
    items: Vec<CompletionItem>,
    /// What each item's row shows.
    shown: Vec<Shown>,
    style: Style,
    /// The query the word items were picked for; `None` without words.
    words_query: Option<String>,
    /// Each item's place by sort text.
    order: Vec<u32>,
    incomplete: bool,
    /// Indices into `items`, best first.
    ranked: Vec<usize>,
    query: String,
    selected: usize,
    /// Whether a key chose the selected row.
    chosen: bool,
    scroll: usize,
    width: usize,
    doc: Option<Markup>,
    version: u64,
    path: Option<PathMenu>,
    database: Option<DatabasePick>,
}

impl Menu {
    fn new(
        view: ViewId,
        document: DocumentId,
        seq: u64,
        start: usize,
        since: ChangeSet,
        items: Vec<CompletionItem>,
        style: Style,
    ) -> Self {
        Self {
            view,
            document,
            seq,
            start,
            since,
            order: completion::sort_order(&items),
            shown: items.iter().map(|item| Shown::new(item, style)).collect(),
            style,
            items,
            words_query: None,
            incomplete: false,
            ranked: Vec::new(),
            query: String::new(),
            selected: 0,
            chosen: false,
            scroll: 0,
            width: 0,
            doc: None,
            version: u64::MAX,
            path: None,
            database: None,
        }
    }

    #[must_use]
    pub const fn view(&self) -> ViewId {
        self.view
    }

    /// The char the menu's left edge is at: the start of the word.
    #[must_use]
    pub const fn anchor(&self) -> usize {
        self.start
    }

    /// The matching items.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ranked.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ranked.is_empty()
    }

    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }

    #[must_use]
    pub const fn scroll(&self) -> usize {
        self.scroll
    }

    /// The text the items are filtered with.
    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The `n`th matching item.
    #[must_use]
    pub fn item(&self, n: usize) -> Option<&CompletionItem> {
        self.ranked.get(n).and_then(|&i| self.items.get(i))
    }

    /// What the `n`th matching item's row shows.
    #[must_use]
    pub fn shown(&self, n: usize) -> Option<&Shown> {
        self.ranked.get(n).and_then(|&i| self.shown.get(i))
    }

    /// Cells of the widest row: kind, shown text and detail, at most
    /// `MENU_CELLS`.
    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }

    /// The selected item's detail and documentation.
    #[must_use]
    pub const fn doc(&self) -> Option<&Markup> {
        self.doc.as_ref()
    }

    /// Where the filter starts: on a path its query, else the first
    /// item's edit, else the word.
    fn query_start(&self) -> usize {
        if self.path.is_some() {
            return self.start;
        }
        self.items
            .first()
            .and_then(|item| item.edit.as_ref())
            .map_or(self.start, |edit| {
                self.since.map_pos(edit.start, Assoc::Before)
            })
    }

    /// The item's additional edits mapped to the text now.
    fn additional(&self, item: &CompletionItem) -> Vec<completion::TextEdit> {
        item.additional
            .iter()
            .map(|edit| {
                let start = self.since.map_pos(edit.start, Assoc::Before);
                let end = if edit.end == edit.start {
                    start
                } else {
                    self.since.map_pos(edit.end, Assoc::After)
                };
                completion::TextEdit {
                    start,
                    end,
                    text: edit.text.clone(),
                }
            })
            .collect()
    }

    fn count(&self, source: Source) -> usize {
        self.items
            .iter()
            .filter(|item| item.source == source)
            .count()
    }

    /// The database's and the server's items, which no word item
    /// repeats.
    fn taken_items(&self) -> &[CompletionItem] {
        let from = self.count(Source::Path);
        &self.items[from..from + self.count(Source::Database) + self.count(Source::Server)]
    }

    fn word_items(&self) -> &[CompletionItem] {
        let from =
            self.count(Source::Path) + self.count(Source::Database) + self.count(Source::Server);
        &self.items[from..]
    }

    /// `items` in place of the database's, picked for `query`; the word
    /// items they repeat go.
    fn set_database(&mut self, query: String, items: Vec<CompletionItem>, full: bool) {
        let from = self.count(Source::Path);
        let to = from + self.count(Source::Database);
        let shown: Vec<Shown> = items
            .iter()
            .map(|item| Shown::new(item, self.style))
            .collect();
        self.shown.splice(from..to, shown);
        self.items.splice(from..to, items);
        let taken: HashSet<String> = taken_texts(self.taken_items())
            .into_iter()
            .map(str::to_owned)
            .collect();
        let kept: Vec<bool> = self
            .items
            .iter()
            .map(|item| item.source != Source::Words || !taken.contains(item.label.as_str()))
            .collect();
        let mut keep = kept.iter();
        self.items.retain(|_| keep.next().copied().unwrap_or(true));
        let mut keep = kept.iter();
        self.shown.retain(|_| keep.next().copied().unwrap_or(true));
        self.order = completion::sort_order(&self.items);
        if let Some(pick) = &mut self.database {
            pick.query = query;
            pick.full = full;
        }
    }

    /// The path and server items followed by `words`.
    fn set_words(&mut self, query: String, words: Vec<CompletionItem>) {
        let kept = self.items.len() - self.word_items().len();
        self.items.truncate(kept);
        self.shown.truncate(kept);
        self.shown
            .extend(words.iter().map(|item| Shown::new(item, self.style)));
        self.items.extend(words);
        self.order = completion::sort_order(&self.items);
        self.words_query = Some(query);
    }

    /// `paths` in place of the path items, listed with hidden entries
    /// when `hidden`.
    fn set_paths(&mut self, paths: Vec<CompletionItem>, hidden: bool) {
        let old = self.count(Source::Path);
        let shown: Vec<Shown> = paths
            .iter()
            .map(|item| Shown::new(item, self.style))
            .collect();
        self.shown.splice(0..old, shown);
        self.items.splice(0..old, paths);
        self.order = completion::sort_order(&self.items);
        if let Some(path) = &mut self.path {
            path.hidden = Some(hidden);
        }
    }

    fn refilter(&mut self, query: String) {
        self.ranked = completion::rank(&self.items, &self.order, &query);
        self.query = query;
        self.selected = 0;
        self.scroll = 0;
        self.chosen = false;
        self.measure();
    }

    fn measure(&mut self) {
        self.width = self
            .ranked
            .iter()
            .filter_map(|&n| self.shown.get(n))
            .map(|shown| 3 + shown.cells())
            .max()
            .unwrap_or(0)
            .min(MENU_CELLS);
    }

    /// Highlights the code of the rows shown, `rows` from the scroll,
    /// that are not yet.
    fn highlight_rows(&mut self, grammar: Option<querion_syntax::Grammar>, rows: usize) {
        let end = self.scroll.saturating_add(rows).min(self.ranked.len());
        for &n in &self.ranked[self.scroll.min(end)..end] {
            if let Some(shown) = self.shown.get_mut(n) {
                shown.highlight(grammar);
            }
        }
    }

    fn step(&mut self, forward: bool, rows: usize) {
        let len = self.ranked.len();
        if len == 0 {
            return;
        }
        self.selected = if forward {
            (self.selected + 1) % len
        } else {
            (self.selected + len - 1) % len
        };
        self.chosen = true;
        let rows = rows.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + rows {
            self.scroll = self.selected + 1 - rows;
        }
    }
}

/// The signature help box.
#[derive(Debug, Clone)]
pub struct SignaturePopup {
    view: ViewId,
    document: DocumentId,
    help: SignatureHelp,
    active: usize,
    markup: Markup,
}

impl SignaturePopup {
    #[must_use]
    pub const fn view(&self) -> ViewId {
        self.view
    }

    #[must_use]
    pub const fn markup(&self) -> &Markup {
        &self.markup
    }

    #[must_use]
    pub const fn help(&self) -> &SignatureHelp {
        &self.help
    }

    /// The signature shown.
    #[must_use]
    pub const fn active(&self) -> usize {
        self.active
    }
}

#[derive(Debug, Clone, Copy)]
struct SignatureAsk {
    seq: u64,
    document: DocumentId,
    version: u64,
    view: ViewId,
    /// Whether the user asked with a command.
    commanded: bool,
}

#[derive(Debug, Clone, Copy)]
struct HoverAsk {
    seq: u64,
    document: DocumentId,
    version: u64,
}

/// Every popup and the requests waiting for answers.
#[derive(Debug, Default)]
pub struct Popups {
    pub(crate) settings: CompletionSettings,
    /// Columns and rows a popup may take.
    size: (usize, usize),
    hover: Option<HoverPopup>,
    hover_ask: Option<HoverAsk>,
    menu: Option<Menu>,
    asking: Option<Asking>,
    /// When a delayed completion request is due, for the view and
    /// document it was typed in.
    due: Option<(Instant, ViewId, DocumentId)>,
    resolve_due: Option<Instant>,
    resolving: Option<(u64, u64, usize)>,
    signature: Option<SignaturePopup>,
    signature_ask: Option<SignatureAsk>,
    path_ask: Option<PathAsk>,
    listing: Option<Listing>,
    /// Where a menu found nothing while the database's names were being
    /// read: it opens when they come.
    database_wait: Option<(ViewId, DocumentId, usize)>,
}

impl Popups {
    #[must_use]
    pub const fn hover(&self) -> Option<&HoverPopup> {
        self.hover.as_ref()
    }

    #[must_use]
    pub const fn menu(&self) -> Option<&Menu> {
        self.menu.as_ref()
    }

    #[must_use]
    pub const fn signature(&self) -> Option<&SignaturePopup> {
        self.signature.as_ref()
    }

    /// The columns and rows a popup may take, as last set.
    #[must_use]
    pub const fn size(&self) -> (usize, usize) {
        self.size
    }

    /// Rows the menu shows.
    #[must_use]
    pub fn menu_rows(&self) -> usize {
        MENU_ROWS.min(self.size.1.max(1))
    }

    #[must_use]
    pub const fn settings(&self) -> CompletionSettings {
        self.settings
    }

    /// Whether anything is shown.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.hover.is_some() || self.menu.is_some() || self.signature.is_some()
    }

    /// Whether an answer with `seq` is one this window waits for.
    pub(crate) fn asked(&self, seq: u64) -> bool {
        self.hover_ask.is_some_and(|ask| ask.seq == seq)
            || self.asking.as_ref().is_some_and(|ask| ask.seq == seq)
            || self.resolving.is_some_and(|(asked, _, _)| asked == seq)
            || self.signature_ask.is_some_and(|ask| ask.seq == seq)
            || self.path_ask.as_ref().is_some_and(|ask| ask.seq == seq)
    }

    /// The menu and the server's request closed; a directory listed or
    /// read stays.
    fn close_menu(&mut self) {
        self.drop_menu();
        self.asking = None;
        self.due = None;
        self.database_wait = None;
    }

    fn drop_menu(&mut self) {
        self.menu = None;
        self.resolve_due = None;
        self.resolving = None;
    }

    pub(crate) fn close_completion(&mut self) {
        self.close_menu();
        self.path_ask = None;
        self.listing = None;
    }

    fn close_signature(&mut self) {
        self.signature = None;
        self.signature_ask = None;
    }

    fn close_hover(&mut self) {
        self.hover = None;
        self.hover_ask = None;
    }

    fn hover_rows(&self) -> usize {
        self.hover
            .as_ref()
            .map_or(0, |hover| hover.markup.rows(self.size.0).len())
    }

    fn clamp_hover(&mut self) {
        let total = self.hover_rows();
        let shown = total.min(self.size.1);
        if let Some(hover) = &mut self.hover {
            hover.scroll = hover.scroll.min(total - shown);
        }
    }
}

/// Whether the changes edit inside `start..=end` and nowhere across its
/// edges: typing and deleting inside the word.
fn edits_within(changes: &ChangeSet, start: usize, end: usize) -> bool {
    let mut pos = 0;
    let mut inside = false;
    for op in changes.ops() {
        let span = match op {
            Operation::Retain(n) => {
                pos += n;
                continue;
            }
            Operation::Delete(n) => {
                let span = (pos, pos + n);
                pos += n;
                span
            }
            Operation::Insert(_) => (pos, pos),
        };
        if span.0 >= start && span.1 <= end {
            inside = true;
        } else if span.0 < end && start < span.1 {
            return false;
        }
    }
    inside
}

fn is_key(press: &KeyPress, code: KeyCode, mods: Modifiers) -> bool {
    let key = Key::new(code, mods);
    press.key == key || press.fallback == Some(key)
}

impl Editor {
    #[must_use]
    pub const fn popups(&self) -> &Popups {
        &self.window.popups
    }

    /// The columns and rows a popup may take, from the layout; markup is
    /// wrapped to the columns and the hover scroll kept inside the rows.
    pub fn set_popup_size(&mut self, columns: usize, rows: usize) {
        self.window.popups.size = (columns, rows);
        self.window.popups.clamp_hover();
    }

    /// Takes `settings`; turning words off drops every document's words.
    pub fn set_completion_settings(&mut self, settings: CompletionSettings) {
        if !settings.words {
            self.forget_words();
        }
        for window in self.all_windows_mut() {
            window.popups.settings = settings;
        }
    }

    /// What the document's server answers; set once it runs, cleared by
    /// `unsync`.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn set_server_features(
        &mut self,
        document: DocumentId,
        features: ServerFeatures,
    ) -> Result<(), EditorError> {
        let doc = self
            .documents
            .get_mut(&document)
            .ok_or(EditorError::UnknownDocument(document))?;
        doc.features = Some(features);
        doc.symbols.ask_again();
        Ok(())
    }

    /// Scrolls the hover popup, or else the completion menu's rows, by
    /// `lines`, as the wheel over it does; false when nothing moved.
    pub fn scroll_popup(&mut self, lines: isize) -> bool {
        let (columns, rows) = self.window.popups.size;
        if let Some(hover) = &mut self.window.popups.hover {
            let total = hover.markup.rows(columns).len();
            let max = total - total.min(rows);
            let scroll = hover.scroll.saturating_add_signed(lines).min(max);
            let moved = scroll != hover.scroll;
            hover.scroll = scroll;
            return moved;
        }
        let shown = self.window.popups.menu_rows();
        if let Some(menu) = &mut self.window.popups.menu {
            let max = menu.len() - menu.len().min(shown);
            let scroll = menu.scroll.saturating_add_signed(lines).min(max);
            let moved = scroll != menu.scroll;
            menu.scroll = scroll;
            self.highlight_menu();
            return moved;
        }
        false
    }

    /// Closes every popup; answers still on their way are dropped.
    pub fn close_popups(&mut self) {
        self.window.popups.close_hover();
        self.window.popups.close_completion();
        self.window.popups.close_signature();
    }

    /// When `tick` has something to do: a delayed completion request,
    /// the selected item's documentation, a save giving up on its
    /// formatting, or the diff, words, server colors or symbols of an
    /// edited document.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        [
            self.window.popups.due.map(|(at, _, _)| at),
            self.window.popups.resolve_due,
            self.held_deadline(),
            self.git_diff_deadline(),
            self.words_deadline(),
            self.workspace_deadline(),
            self.grep_deadline(),
            self.colors_deadline(),
            self.breadcrumbs_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Asks for what is due at `now`.
    pub fn tick(&mut self, now: Instant) {
        if let Some((at, view, document)) = self.window.popups.due
            && at <= now
        {
            self.window.popups.due = None;
            let focused = self.focused_view();
            if view == self.window.focused
                && focused.document() == document
                && self.window.mode == Mode::Insert
            {
                self.ask_completion(CompletionTrigger::Invoked);
            }
        }
        if self.window.popups.resolve_due.is_some_and(|at| at <= now) {
            self.window.popups.resolve_due = None;
            self.ask_resolve();
        }
        self.release_held_saves(now);
        self.git_diff_tick(now);
        self.words_tick(now);
        self.workspace_tick(now);
        self.grep_tick(now);
        self.colors_tick(now);
        self.breadcrumbs_tick(now);
    }

    /// `markup` in the hover popup at `anchor`, closed as hover is.
    pub(crate) fn open_info_popup(
        &mut self,
        view: ViewId,
        document: DocumentId,
        anchor: usize,
        markup: Markup,
    ) {
        self.window.popups.close_hover();
        self.window.popups.hover = Some(HoverPopup {
            view,
            document,
            anchor,
            markup,
            diagnostics: false,
            scroll: 0,
        });
        self.window.popups.clamp_hover();
    }

    fn features(&self, document: DocumentId) -> Option<(&ServerFeatures, PositionEncoding)> {
        let doc = self.documents.get(&document)?;
        Some((doc.features.as_ref()?, doc.synced.as_ref()?.encoding))
    }

    pub(crate) fn primary_cursor(&self) -> usize {
        let view = self.focused_view();
        cursor::cursor_position(
            self.focused_document().text().slice(..),
            view.selection().primary(),
        )
    }

    /// The hover popup at the primary cursor: the diagnostics there at
    /// once, the server's documentation when it comes.
    pub(crate) fn open_hover(&mut self) {
        self.window.popups.close_hover();
        let view = self.window.focused;
        let document = self.focused_view().document();
        let pos = self.primary_cursor();
        let doc = self.focused_document();
        let mut markup = Markup::default();
        for item in diagnostic::under(doc.diagnostics(), pos) {
            let mut pieces = vec![
                (
                    item.severity.name().to_owned(),
                    Role::Severity(item.severity),
                ),
                (": ".to_owned(), Role::Text),
                (item.message.clone(), Role::Text),
            ];
            if let Some(origin) = item.origin() {
                pieces.push((format!(" ({origin})"), Role::Dim));
            }
            if let Some(link) = &item.docs {
                pieces.push(("\n".to_owned(), Role::Text));
                pieces.push((link.clone(), Role::Link));
            }
            markup.push_paragraph(pieces);
        }
        let diagnostics = !markup.is_empty();
        let asked = match self.features(document) {
            Some((features, encoding)) if features.hover => Some(encoding),
            _ => None,
        };
        if let Some(encoding) = asked {
            self.flush_changes(document);
            let seq = self.next_popup_seq();
            let doc = self.focused_document();
            let text = doc.text().clone();
            let version = doc.version();
            self.window.popups.hover_ask = Some(HoverAsk {
                seq,
                document,
                version,
            });
            self.requests.push(Request::Hover {
                document,
                version,
                seq,
                position: sync::position(text.slice(..), pos, encoding),
                text,
            });
        } else if !diagnostics {
            let message = match self.features(document) {
                Some(_) => None,
                None => self.no_server(document),
            };
            self.set_message(message.unwrap_or_else(|| "no hover information".to_owned()));
            return;
        }
        if diagnostics {
            self.window.popups.hover = Some(HoverPopup {
                view,
                document,
                anchor: pos,
                markup,
                diagnostics,
                scroll: 0,
            });
        }
    }

    /// The answer to `Request::Hover`; dropped unless it is the latest
    /// one asked and the text is unchanged. True when taken.
    pub(crate) fn hover_result_here(
        &mut self,
        document: DocumentId,
        seq: u64,
        contents: Option<Doc>,
    ) -> bool {
        let Some(ask) = self.window.popups.hover_ask else {
            return false;
        };
        if ask.seq != seq || ask.document != document || !self.is_current(document, ask.version) {
            return false;
        }
        self.window.popups.hover_ask = None;
        let contents = contents.map(|doc| doc.markup(&self.languages));
        let contents = contents.filter(|markup| !markup.is_empty());
        match (&mut self.window.popups.hover, contents) {
            (Some(hover), Some(contents)) => {
                if hover.diagnostics {
                    hover.markup.push_rule();
                }
                hover.markup.append(contents);
            }
            (None, Some(markup)) => {
                if self.focused_view().document() != document {
                    return true;
                }
                let anchor = self.primary_cursor();
                self.window.popups.hover = Some(HoverPopup {
                    view: self.window.focused,
                    document,
                    anchor,
                    markup,
                    diagnostics: false,
                    scroll: 0,
                });
            }
            (Some(_), None) => {}
            (None, None) => self.set_message("no hover information"),
        }
        self.window.popups.clamp_hover();
        true
    }

    pub(crate) fn hover_failed_here(
        &mut self,
        document: DocumentId,
        seq: u64,
        failure: ServerFailure,
    ) -> bool {
        let Some(ask) = self.window.popups.hover_ask else {
            return false;
        };
        if ask.seq != seq || ask.document != document || !self.is_current(document, ask.version) {
            return false;
        }
        self.window.popups.hover_ask = None;
        self.show_failure(failure);
        true
    }

    /// The `completion` command: as `ask_completion`, a failure shown.
    fn command_completion(&mut self) {
        self.ask_completion(CompletionTrigger::Invoked);
        if let Some(asking) = &mut self.window.popups.asking {
            asking.commanded = true;
        }
    }

    pub(crate) fn completion_failed_here(
        &mut self,
        document: DocumentId,
        seq: u64,
        failure: ServerFailure,
        now: Instant,
    ) -> bool {
        let commanded = self
            .window
            .popups
            .asking
            .as_ref()
            .is_some_and(|asking| asking.commanded);
        if !self.completion_result_here(document, seq, false, Vec::new(), now) {
            return false;
        }
        if commanded {
            self.show_failure(failure);
        }
        true
    }

    /// Asks the focused document's server for completion at the primary
    /// cursor, or without one opens the menu of words at once; on a path
    /// lists its directory too, in place of the words. Nothing outside
    /// insert mode.
    pub(crate) fn ask_completion(&mut self, trigger: CompletionTrigger) {
        if self.window.mode != Mode::Insert {
            return;
        }
        let view = self.window.focused;
        let document = self.focused_view().document();
        let token = self.path_token_here();
        let encoding = match self.features(document) {
            Some((features, encoding)) if features.completion.is_some() => encoding,
            _ => {
                if let Some(token) = &token {
                    self.list_path(token);
                } else if trigger != CompletionTrigger::Incomplete {
                    self.open_word_menu();
                }
                return;
            }
        };
        let pos = self.primary_cursor();
        let text = self.focused_document().text().clone();
        let incomplete = trigger == CompletionTrigger::Incomplete;
        let start = match (&self.window.popups.menu, &self.window.popups.asking) {
            (Some(menu), _) if incomplete => menu.start,
            (_, Some(asking)) if incomplete => asking.start,
            _ => token
                .as_ref()
                .map_or_else(|| word_start(text.slice(..), pos), |token| token.start),
        };
        if !incomplete {
            self.window.popups.menu = None;
        }
        self.flush_changes(document);
        let seq = self.next_popup_seq();
        let version = self.focused_document().version();
        self.window.popups.due = None;
        self.window.popups.asking = Some(Asking {
            seq,
            view,
            document,
            start,
            since: ChangeSet::identity(text.len_chars()),
            incomplete,
            path: token.as_ref().map(|token| token.dir.clone()),
            commanded: false,
        });
        self.requests.push(Request::Completion {
            document,
            version,
            seq,
            position: sync::position(text.slice(..), pos, encoding),
            text,
            trigger,
        });
        if let Some(token) = &token {
            self.list_path(token);
        }
    }

    /// The answer to `Request::Completion`; dropped unless it is the
    /// latest asked and the cursor is still in the word. True when taken.
    pub(crate) fn completion_result_here(
        &mut self,
        document: DocumentId,
        seq: u64,
        incomplete: bool,
        items: Vec<CompletionItem>,
        now: Instant,
    ) -> bool {
        let Some(asking) = self
            .window
            .popups
            .asking
            .take_if(|a| a.seq == seq && a.document == document)
        else {
            return false;
        };
        let old = self.window.popups.menu.as_ref();
        let kept_words = old
            .filter(|old| old.view == asking.view && old.document == document)
            .and_then(|old| {
                let query = old.words_query.clone()?;
                Some((query, old.word_items().to_vec()))
            });
        let mut menu = if let Some(dir) = asking.path {
            let pos = self.primary_cursor();
            let text = self.focused_document().text().slice(..);
            let hidden = asking.start < pos && text.char(asking.start) == '.';
            let listed = self.listed_items(&dir, hidden);
            if items.is_empty() && listed.as_ref().is_none_or(Vec::is_empty) {
                self.window.popups.drop_menu();
                return true;
            }
            let held = listed.is_some().then_some(hidden);
            let mut all = listed.unwrap_or_default();
            all.extend(items);
            let style = self.menu_style(document);
            let mut menu = Menu::new(
                asking.view,
                document,
                seq,
                asking.start,
                asking.since,
                all,
                style,
            );
            menu.path = Some(PathMenu { dir, hidden: held });
            menu
        } else {
            let (database, mut all) = match self.database_items(asking.start) {
                Some((pick, picked, _)) => (Some(pick), picked),
                None => (None, Vec::new()),
            };
            all.extend(items);
            let (words_query, words) = self.words_for(asking.start, &all, kept_words);
            if all.is_empty() && words.is_empty() {
                self.window.popups.close_completion();
                return true;
            }
            all.extend(words);
            let style = self.menu_style(document);
            let mut menu = Menu::new(
                asking.view,
                document,
                seq,
                asking.start,
                asking.since,
                all,
                style,
            );
            menu.words_query = words_query;
            menu.database = database;
            menu
        };
        menu.incomplete = incomplete;
        let kept = self
            .window
            .popups
            .menu
            .as_ref()
            .filter(|_| asking.incomplete)
            .map(|old| (old.selected, old.scroll));
        self.window.popups.menu = Some(menu);
        self.refilter_menu();
        if let (Some((selected, scroll)), Some(menu)) = (kept, &mut self.window.popups.menu)
            && selected < menu.len()
        {
            menu.selected = selected;
            menu.scroll = scroll.min(selected);
        }
        self.highlight_menu();
        self.selected_changed(now);
        true
    }

    /// The menu of the database's names and the words at the primary
    /// cursor, ranked at once; nothing with words off in a document bound
    /// to no database, or none matching. Finding none while the names are
    /// read, it waits for them.
    fn open_word_menu(&mut self) {
        let pos = self.primary_cursor();
        let text = self.focused_document().text();
        let start = word_start(text.slice(..), pos);
        let len = text.len_chars();
        let database = self.database_items(start);
        if !self.words_on() && database.is_none() {
            return;
        }
        let (database, mut items, loading) = match database {
            Some((pick, picked, loading)) => (Some(pick), picked, loading),
            None => (None, Vec::new(), false),
        };
        let (words_query, words) = self.words_for(start, &items, None);
        items.extend(words);
        let document = self.focused_view().document();
        if items.is_empty() {
            self.window.popups.close_completion();
            if loading {
                self.window.popups.database_wait = Some((self.window.focused, document, start));
            }
            return;
        }
        let seq = self.next_popup_seq();
        self.window.popups.close_completion();
        let mut menu = Menu::new(
            self.window.focused,
            document,
            seq,
            start,
            ChangeSet::identity(len),
            items,
            self.menu_style(document),
        );
        menu.words_query = words_query;
        menu.database = database;
        self.window.popups.menu = Some(menu);
        self.refilter_menu();
    }

    /// The database's items for the word from `start` to the primary
    /// cursor, with what they were picked from and whether more may come;
    /// `None` in a document bound to no database.
    fn database_items(
        &mut self,
        start: usize,
    ) -> Option<(DatabasePick, Vec<CompletionItem>, bool)> {
        let (pool, loading) = self.database_pool()?;
        let pos = self.primary_cursor();
        let text = self.focused_document().text().slice(..);
        let query: String = text.slice(start.min(pos)..pos).chars().collect();
        let (items, full) = pool.pick(&query, DATABASE_ITEMS);
        Some((DatabasePick { pool, query, full }, items, loading))
    }

    /// An answer for completion of `connection` came: the menu on a
    /// document bound to it takes the database's items again, or opens
    /// where it waited for them.
    pub(crate) fn database_answered(&mut self, connection: &str) {
        if self.window.mode != Mode::Insert {
            return;
        }
        let view = self.window.focused;
        let document = self.focused_view().document();
        if self.bound_connection(document).as_deref() != Some(connection) {
            return;
        }
        let pos = self.primary_cursor();
        let text = self.focused_document().text().slice(..);
        let fits = |start: usize| start <= pos && is_word(text, start, pos);
        let waited = self
            .window
            .popups
            .database_wait
            .is_some_and(|(v, d, start)| v == view && d == document && fits(start));
        let menu = self
            .window
            .popups
            .menu
            .as_ref()
            .filter(|menu| menu.view == view && menu.document == document && menu.path.is_none())
            .map(|menu| menu.start)
            .filter(|&start| fits(start));
        if let Some(start) = menu {
            let Some((pick, items, _)) = self.database_items(start) else {
                return;
            };
            let query = pick.query.clone();
            let full = pick.full;
            if let Some(menu) = &mut self.window.popups.menu {
                menu.database = Some(pick);
                menu.set_database(query, items, full);
                menu.version = u64::MAX;
            }
            self.refilter_menu();
            return;
        }
        if waited && self.window.popups.menu.is_none() {
            self.window.popups.database_wait = None;
            self.open_word_menu();
        }
    }

    /// The menu of a choice tabstop's options at `start`, in their order.
    pub(crate) fn open_choice_menu(&mut self, start: usize, choices: &[String]) {
        let items: Vec<CompletionItem> = choices
            .iter()
            .map(|choice| CompletionItem {
                source: Source::Choice,
                label: choice.clone(),
                ..CompletionItem::default()
            })
            .collect();
        let seq = self.next_popup_seq();
        self.window.popups.close_completion();
        let document = self.focused_view().document();
        let len = self.focused_document().text().len_chars();
        let menu = Menu::new(
            self.window.focused,
            document,
            seq,
            start,
            ChangeSet::identity(len),
            items,
            self.menu_style(document),
        );
        self.window.popups.menu = Some(menu);
        self.refilter_menu();
    }

    /// The path before the primary cursor, with path completion on.
    fn path_token_here(&self) -> Option<PathToken> {
        if !self.window.popups.settings.paths {
            return None;
        }
        let doc = self.focused_document();
        let base = doc
            .path()
            .and_then(Path::parent)
            .unwrap_or_else(|| self.project_root());
        path_complete::token(
            doc.text().slice(..),
            self.primary_cursor(),
            base,
            self.home.as_deref(),
        )
    }

    /// The items of the held listing of `dir` for the focused view.
    fn listed_items(&self, dir: &Path, hidden: bool) -> Option<Vec<CompletionItem>> {
        let listing = self.window.popups.listing.as_ref()?;
        let here = listing.view == self.window.focused
            && listing.document == self.focused_view().document()
            && listing.dir == dir;
        here.then(|| path_complete::items(&listing.entries, hidden))
    }

    /// Lists the directory `token` names: from the held listing at once,
    /// else asked of a worker unless asked already.
    fn list_path(&mut self, token: &PathToken) {
        let view = self.window.focused;
        let document = self.focused_view().document();
        let popups = &self.window.popups;
        let ours =
            |v: ViewId, d: DocumentId, dir: &Path| v == view && d == document && dir == token.dir;
        if popups
            .listing
            .as_ref()
            .is_some_and(|l| ours(l.view, l.document, &l.dir))
        {
            let shown = popups.menu.as_ref().is_some_and(|m| {
                m.path
                    .as_ref()
                    .is_some_and(|p| p.hidden.is_some() && ours(m.view, m.document, &p.dir))
            });
            if !shown {
                self.show_path_items();
            }
            return;
        }
        if popups
            .path_ask
            .as_ref()
            .is_some_and(|a| ours(a.view, a.document, &a.dir))
        {
            return;
        }
        let seq = self.next_popup_seq();
        self.window.popups.listing = None;
        self.window.popups.path_ask = Some(PathAsk {
            seq,
            view,
            document,
            dir: token.dir.clone(),
        });
        self.requests.push(Request::ListPathDir {
            seq,
            dir: token.dir.clone(),
        });
    }

    /// The answer to `Request::ListPathDir`; dropped unless it is the
    /// latest asked and the cursor is still on a path in that directory.
    /// True when taken.
    pub(crate) fn path_dir_result_here(
        &mut self,
        seq: u64,
        entries: Vec<DirEntry>,
        now: Instant,
    ) -> bool {
        let Some(ask) = self.window.popups.path_ask.take_if(|ask| ask.seq == seq) else {
            return false;
        };
        let here = self.window.mode == Mode::Insert
            && self.window.focused == ask.view
            && self.focused_view().document() == ask.document
            && self
                .path_token_here()
                .is_some_and(|token| token.dir == ask.dir);
        if !here {
            return true;
        }
        let mut entries = entries;
        entries.truncate(path_complete::PATH_ENTRIES);
        self.window.popups.listing = Some(Listing {
            view: ask.view,
            document: ask.document,
            dir: ask.dir,
            entries,
        });
        self.show_path_items();
        self.selected_changed(now);
        true
    }

    /// The held listing's items at the path before the primary cursor: in
    /// place of the path items of a menu on it, else in a new menu.
    fn show_path_items(&mut self) {
        let Some(token) = self.path_token_here() else {
            return;
        };
        let hidden = token.query.starts_with('.');
        let Some(paths) = self.listed_items(&token.dir, hidden) else {
            return;
        };
        let view = self.window.focused;
        let document = self.focused_view().document();
        let on_it = self.window.popups.menu.as_ref().is_some_and(|m| {
            m.view == view
                && m.document == document
                && m.start == token.start
                && m.path.as_ref().is_some_and(|p| p.dir == token.dir)
        });
        if on_it {
            if let Some(menu) = &mut self.window.popups.menu {
                menu.set_paths(paths, hidden);
                menu.version = u64::MAX;
            }
        } else {
            let seq = self.next_popup_seq();
            let len = self.focused_document().text().len_chars();
            let mut menu = Menu::new(
                view,
                document,
                seq,
                token.start,
                ChangeSet::identity(len),
                paths,
                self.menu_style(document),
            );
            menu.path = Some(PathMenu {
                dir: token.dir,
                hidden: Some(hidden),
            });
            self.window.popups.drop_menu();
            self.window.popups.menu = Some(menu);
        }
        self.refilter_menu();
    }

    /// The word items for the word from `start` to the primary cursor,
    /// with the query they were picked for: `kept`, those picked for a
    /// shorter query, filtered on when the word grew from it, else picked
    /// again. `None` with words off.
    fn words_for(
        &self,
        start: usize,
        server: &[CompletionItem],
        kept: Option<(String, Vec<CompletionItem>)>,
    ) -> (Option<String>, Vec<CompletionItem>) {
        if !self.words_on() {
            return (None, Vec::new());
        }
        let pos = self.primary_cursor();
        let text = self.focused_document().text().slice(..);
        let query: String = text.slice(start.min(pos)..pos).chars().collect();
        let taken = taken_texts(server);
        let words = match kept {
            Some((old, words)) if query.starts_with(&old) => words
                .into_iter()
                .filter(|item| !taken.contains(item.label.as_str()))
                .collect(),
            _ => self.word_items(&query, &taken),
        };
        (Some(query), words)
    }

    /// The best `WORD_ITEMS` words for `query`: from the focused view's
    /// visible lines, then its document's, then every other open
    /// document's, the last shown first; without `taken` and the word
    /// under the cursor while it occurs once.
    fn word_items(&self, query: &str, taken: &HashSet<&str>) -> Vec<CompletionItem> {
        let view = self.focused_view();
        let focused = view.document();
        let here = self.focused_document();
        let text = here.text().slice(..);
        let pos = self.primary_cursor();
        let cursor_line = text.char_to_line(pos);
        let top = view.top().min(cursor_line);
        let bottom = view
            .top()
            .saturating_add(view.height())
            .max(cursor_line + 1);
        let visible = words::scan_lines(text, top..bottom);
        let start = word_start(text, pos);
        let mut end = pos;
        while end < text.len_chars() && class_of(text.char(end)) == Class::Word {
            end += 1;
        }
        let under: String = text.slice(start..end).chars().collect();
        let mut others: Vec<&Document> = self
            .documents
            .iter()
            .filter(|&(&id, other)| id != focused && !other.words.set.is_empty())
            .map(|(_, other)| other)
            .collect();
        others.sort_by_key(|other| Reverse(other.shown));
        let names: Vec<String> = others.iter().map(|other| other.name()).collect();
        let lone = visible.count(&under).max(here.words.set.count(&under)) < 2
            && others
                .iter()
                .all(|other| other.words.set.count(&under) == 0);
        let mut sources = vec![
            WordSource {
                words: &visible,
                detail: None,
            },
            WordSource {
                words: &here.words.set,
                detail: None,
            },
        ];
        sources.extend(others.iter().zip(&names).map(|(other, name)| WordSource {
            words: &other.words.set,
            detail: Some(name),
        }));
        let skip = |word: &str| taken.contains(word) || (lone && word == under);
        words::candidates(&sources, query, &skip, WORD_ITEMS)
            .into_iter()
            .map(|found| CompletionItem::word(found.word, found.detail))
            .collect()
    }

    /// The menu filtered by the text from its query start to the cursor;
    /// closed when nothing matches. Its words are picked again when the
    /// word shrank below their query, its path items when hidden entries
    /// come or go.
    fn refilter_menu(&mut self) {
        let Some(menu) = &self.window.popups.menu else {
            return;
        };
        let version = self.focused_document().version();
        if menu.version == version {
            return;
        }
        let text = self.focused_document().text().slice(..);
        let pos = self.primary_cursor();
        let start = menu.query_start();
        let from = start.min(pos);
        let query: String = text.slice(from..pos).chars().collect();
        let word_start = menu.start.min(pos);
        let word: String = text.slice(word_start..pos).chars().collect();
        let repick = menu
            .database
            .as_ref()
            .filter(|pick| !word.starts_with(&pick.query) || (!pick.full && word != pick.query))
            .map(|pick| pick.pool.pick(&word, DATABASE_ITEMS));
        if let Some((items, full)) = repick
            && let Some(menu) = &mut self.window.popups.menu
        {
            menu.set_database(word.clone(), items, full);
        }
        let Some(menu) = &self.window.popups.menu else {
            return;
        };
        let shrank = menu
            .words_query
            .as_ref()
            .is_some_and(|old| !word.starts_with(old.as_str()));
        if shrank {
            let taken = taken_texts(menu.taken_items());
            let words = self.word_items(&word, &taken);
            if let Some(menu) = &mut self.window.popups.menu {
                menu.set_words(word, words);
            }
        }
        let hidden = query.starts_with('.');
        let relist = self
            .window
            .popups
            .menu
            .as_ref()
            .and_then(|menu| menu.path.as_ref())
            .filter(|path| path.hidden.is_some_and(|held| held != hidden))
            .and_then(|path| self.listed_items(&path.dir, hidden));
        let Some(menu) = &mut self.window.popups.menu else {
            return;
        };
        if let Some(paths) = relist {
            menu.set_paths(paths, hidden);
        }
        menu.version = version;
        menu.refilter(query);
        if !menu.is_empty() {
            self.highlight_menu();
            self.refresh_doc();
        } else if menu.path.is_some() {
            self.window.popups.drop_menu();
        } else {
            self.window.popups.close_completion();
        }
    }

    /// How the document's menu shows its items: by its server's rules
    /// when the settings color them.
    fn menu_style(&self, document: DocumentId) -> Style {
        Style {
            on: self.window.popups.settings.syntax,
            rules: self
                .features(document)
                .map_or(Rules::Kinds, |(features, _)| {
                    Rules::for_server(&features.server)
                }),
        }
    }

    /// The menu's shown rows highlighted by its document's grammar.
    fn highlight_menu(&mut self) {
        let rows = self.window.popups.menu_rows();
        let Some(document) = self.window.popups.menu.as_ref().map(|menu| menu.document) else {
            return;
        };
        let grammar = self
            .documents
            .get(&document)
            .and_then(Document::syntax)
            .map(querion_syntax::Syntax::grammar);
        if let Some(menu) = &mut self.window.popups.menu {
            menu.highlight_rows(grammar, rows);
        }
    }

    fn refresh_doc(&mut self) {
        let languages = &self.languages;
        if let Some(menu) = &mut self.window.popups.menu {
            menu.doc = menu.item(menu.selected).and_then(|item| {
                if !matches!(item.source, Source::Server | Source::Database) {
                    return None;
                }
                let mut markup = Markup::default();
                if let Some(detail) = item.detail.as_deref().filter(|d| !d.is_empty()) {
                    markup.push_paragraph(vec![(detail.to_owned(), Role::Code)]);
                }
                if let Some(doc) = &item.documentation {
                    markup.append(doc.markup(languages));
                }
                (!markup.is_empty()).then_some(markup)
            });
        }
    }

    fn selected_changed(&mut self, now: Instant) {
        self.refresh_doc();
        self.window.popups.resolving = None;
        let Some(menu) = &self.window.popups.menu else {
            return;
        };
        let resolves = self
            .features(menu.document)
            .is_some_and(|(features, _)| features.resolve);
        let undocumented = menu
            .item(menu.selected)
            .is_some_and(|item| item.source == Source::Server && item.documentation.is_none());
        self.window.popups.resolve_due = (resolves && undocumented).then_some(now + RESOLVE_DELAY);
    }

    fn ask_resolve(&mut self) {
        let Some(menu) = &self.window.popups.menu else {
            return;
        };
        let Some(&item) = menu.ranked.get(menu.selected) else {
            return;
        };
        let (document, list) = (menu.document, menu.seq);
        let seq = self.next_popup_seq();
        self.window.popups.resolving = Some((seq, list, item));
        self.requests.push(Request::Resolve {
            document,
            seq,
            list,
            item,
        });
    }

    /// The answer to `Request::Resolve`: the item's detail and
    /// documentation, where given. True when taken.
    pub(crate) fn resolve_result_here(
        &mut self,
        document: DocumentId,
        seq: u64,
        detail: Option<String>,
        documentation: Option<Doc>,
    ) -> bool {
        let Some((asked, list, index)) = self.window.popups.resolving else {
            return false;
        };
        let Some(menu) = &mut self.window.popups.menu else {
            return false;
        };
        if asked != seq || menu.seq != list || menu.document != document {
            return false;
        }
        self.window.popups.resolving = None;
        if let Some(item) = menu.items.get_mut(index) {
            let restyle = detail.is_some() && detail != item.detail;
            if detail.is_some() {
                item.detail = detail;
            }
            if documentation.is_some() {
                item.documentation = documentation;
            }
            if restyle && let Some(shown) = menu.shown.get_mut(index) {
                *shown = Shown::new(item, menu.style);
                menu.measure();
            }
        }
        self.highlight_menu();
        self.refresh_doc();
        true
    }

    /// Asks for signature help at the primary cursor, passing the help
    /// shown now when `retrigger`.
    pub(crate) fn ask_signature(&mut self, trigger: SignatureTrigger) {
        if self.window.mode != Mode::Insert {
            return;
        }
        let view = self.window.focused;
        let document = self.focused_view().document();
        let Some((features, encoding)) = self.features(document) else {
            return;
        };
        if features.signature.is_none() {
            return;
        }
        self.flush_changes(document);
        let pos = self.primary_cursor();
        let doc = self.focused_document();
        let (text, version) = (doc.text().clone(), doc.version());
        let retrigger = self.window.popups.signature.is_some();
        let seq = self.next_popup_seq();
        self.window.popups.signature_ask = Some(SignatureAsk {
            seq,
            document,
            version,
            view,
            commanded: false,
        });
        self.requests.push(Request::SignatureHelp {
            document,
            version,
            seq,
            position: sync::position(text.slice(..), pos, encoding),
            text,
            trigger,
            retrigger,
        });
    }

    /// The answer to `Request::SignatureHelp`; dropped unless it is the
    /// latest asked and the text is unchanged; `None` closes the box.
    /// True when taken.
    pub(crate) fn signature_result_here(
        &mut self,
        document: DocumentId,
        seq: u64,
        help: Option<SignatureHelp>,
    ) -> bool {
        let Some(ask) = self.window.popups.signature_ask else {
            return false;
        };
        if ask.seq != seq || ask.document != document || !self.is_current(document, ask.version) {
            return false;
        }
        self.window.popups.signature_ask = None;
        let help = help.filter(|help| !help.signatures.is_empty());
        let Some(help) = help else {
            self.window.popups.signature = None;
            return true;
        };
        if self.window.mode != Mode::Insert || self.window.focused != ask.view {
            return true;
        }
        let active = help
            .active_signature
            .unwrap_or(0)
            .min(help.signatures.len() - 1);
        self.window.popups.signature = Some(SignaturePopup {
            view: ask.view,
            document,
            markup: Markup::default(),
            help,
            active,
        });
        self.refresh_signature();
        true
    }

    /// The `signature_help` command: as `ask_signature`, what keeps it
    /// from being answered shown.
    fn command_signature(&mut self) {
        if self.window.mode != Mode::Insert {
            return;
        }
        if let Err(message) = self.served() {
            self.set_message(message);
            return;
        }
        self.ask_signature(SignatureTrigger::Invoked);
        if let Some(ask) = &mut self.window.popups.signature_ask {
            ask.commanded = true;
        }
    }

    pub(crate) fn signature_failed_here(
        &mut self,
        document: DocumentId,
        seq: u64,
        failure: ServerFailure,
    ) -> bool {
        let commanded = self
            .window
            .popups
            .signature_ask
            .is_some_and(|ask| ask.commanded);
        if !self.signature_result_here(document, seq, None) {
            return false;
        }
        if commanded {
            self.show_failure(failure);
        }
        true
    }

    fn refresh_signature(&mut self) {
        let Some(signature) = &self.window.popups.signature else {
            return;
        };
        let encoding = self
            .documents
            .get(&signature.document)
            .and_then(|doc| doc.synced.as_ref())
            .map_or(PositionEncoding::Utf16, |synced| synced.encoding);
        let markup = signature
            .help
            .markup(signature.active, encoding, &self.languages);
        if let Some(signature) = &mut self.window.popups.signature {
            signature.markup = markup;
        }
    }

    /// A key a popup takes, before the keymap; `None` lets the keymap
    /// have it, after closing what the key closes.
    pub(crate) fn popup_key(
        &mut self,
        press: &KeyPress,
        now: Instant,
    ) -> Option<Result<(), EditorError>> {
        if self.window.popups.hover.is_some() {
            let down = is_key(press, KeyCode::Char('d'), Modifiers::CTRL);
            if down || is_key(press, KeyCode::Char('u'), Modifiers::CTRL) {
                let total = self.window.popups.hover_rows();
                let shown = total.min(self.window.popups.size.1);
                let half = (shown / 2).max(1);
                if let Some(hover) = &mut self.window.popups.hover {
                    hover.scroll = if down {
                        (hover.scroll + half).min(total - shown)
                    } else {
                        hover.scroll.saturating_sub(half)
                    };
                }
                return Some(Ok(()));
            }
            self.window.popups.close_hover();
        }
        if self.window.mode != Mode::Insert {
            return None;
        }
        if self.window.popups.menu.is_some() {
            let rows = self.window.popups.menu_rows();
            let next = is_key(press, KeyCode::Down, Modifiers::NONE)
                || is_key(press, KeyCode::Char('n'), Modifiers::CTRL);
            let prev = is_key(press, KeyCode::Up, Modifiers::NONE)
                || is_key(press, KeyCode::Char('p'), Modifiers::CTRL);
            if next || prev {
                if let Some(menu) = &mut self.window.popups.menu {
                    menu.step(next, rows);
                }
                self.highlight_menu();
                self.selected_changed(now);
                return Some(Ok(()));
            }
            if is_key(press, KeyCode::Tab, Modifiers::NONE) {
                return Some(self.accept_completion(now));
            }
            if is_key(press, KeyCode::Enter, Modifiers::NONE) {
                if self
                    .window
                    .popups
                    .menu
                    .as_ref()
                    .is_some_and(|menu| menu.chosen)
                {
                    return Some(self.accept_completion(now));
                }
                self.window.popups.close_completion();
                return None;
            }
            if is_key(press, KeyCode::Esc, Modifiers::NONE) {
                self.window.popups.close_completion();
            }
        }
        let back = is_key(press, KeyCode::Tab, Modifiers::SHIFT);
        if (back || is_key(press, KeyCode::Tab, Modifiers::NONE)) && self.snippets_on() {
            match self.snippet_step(!back) {
                Ok(false) => {}
                stepped => return Some(stepped.map(|_| ())),
            }
        }
        if self.window.popups.signature.is_some() {
            let next = is_key(press, KeyCode::Char('n'), Modifiers::ALT);
            if next || is_key(press, KeyCode::Char('p'), Modifiers::ALT) {
                if let Some(signature) = &mut self.window.popups.signature {
                    let len = signature.help.signatures.len();
                    signature.active = if next {
                        (signature.active + 1) % len
                    } else {
                        (signature.active + len - 1) % len
                    };
                }
                self.refresh_signature();
                return Some(Ok(()));
            }
            if is_key(press, KeyCode::Esc, Modifiers::NONE) {
                self.window.popups.close_signature();
            }
        }
        None
    }

    /// Inserts the selected item at the primary cursor and at every other
    /// cursor with the same text before it, with its additional edits, in
    /// the insert's undo step.
    fn accept_completion(&mut self, now: Instant) -> Result<(), EditorError> {
        let Some(menu) = self.window.popups.menu.take() else {
            return Ok(());
        };
        self.window.popups.close_completion();
        let Some(item) = menu.item(menu.selected).cloned() else {
            return Ok(());
        };
        if item.source == Source::Choice {
            return self.accept_choice(&item.label, now);
        }
        let view = self.window.focused;
        let document = self.focused_view().document();
        let snippets = item.snippet && self.snippets_on();
        let text = self.focused_document().text().clone();
        let slice = text.slice(..);
        let selection = self.focused_view().selection().clone();
        let primary = cursor::cursor_position(slice, selection.primary());
        let start = item
            .edit
            .as_ref()
            .map_or(menu.start, |edit| {
                menu.since.map_pos(edit.start, Assoc::Before)
            })
            .min(primary);
        let (new_text, offset) = if item.snippet && !snippets {
            completion::plain_snippet(item.new_text())
        } else {
            (item.new_text().to_owned(), None)
        };
        let offset = offset.unwrap_or_else(|| new_text.chars().count());
        let additional = menu.additional(&item);
        let cursors: Vec<usize> = selection
            .iter()
            .map(|&range| cursor::cursor_position(slice, range))
            .collect();
        let (mut edits, mains) =
            completion::accept_edits(slice, start, primary, &cursors, &new_text, &additional);
        let copies = if snippets {
            self.snippet_copies(document, item.new_text(), &mut edits, &mains)
        } else {
            Vec::new()
        };
        let landing: Vec<(usize, usize, usize)> = mains
            .iter()
            .enumerate()
            .filter_map(|(k, &n)| {
                let offset = copies
                    .get(k)
                    .map_or(offset, |(_, snippet)| snippet.final_pos());
                edits.get(n).map(|edit| (edit.from, edit.to, offset))
            })
            .collect();
        let changes = ChangeSet::from_edits(text.len_chars(), edits)
            .map_err(querion_core::HistoryError::from)?;
        let after = selection.transform(|range| {
            let pos = cursor::cursor_position(slice, range);
            match landing.iter().find(|&&(_, to, _)| to == pos) {
                Some(&(from, _, offset)) => {
                    Range::point(changes.map_pos(from, Assoc::Before) + offset)
                }
                None => Range::point(changes.map_pos(pos, Assoc::After)),
            }
        });
        let copies: Vec<_> = copies
            .into_iter()
            .map(|(from, snippet)| (changes.map_pos(from, Assoc::Before), snippet))
            .collect();
        let tx = Transaction::new(changes).with_selection(after);
        self.apply(view, &tx, now)?;
        let settled = commands::settle(
            self.focused_document().text().slice(..),
            self.focused_view().selection(),
            self.window.mode,
            snap_to_grapheme_next,
        );
        if let Some(selection) = settled {
            self.set_selection(view, selection)?;
        }
        if snippets {
            self.start_snippet(view, document, &copies)?;
        }
        if path_complete::is_folder(&item)
            && let Some(token) = self.path_token_here()
        {
            self.list_path(&token);
        }
        Ok(())
    }

    /// After `text` was typed in insert mode: completion and signature
    /// help asked for as their triggers say.
    pub(crate) fn popups_typed(&mut self, text: &str, now: Instant) {
        let document = self.focused_view().document();
        let features = self.features(document).map(|(features, _)| features);
        let mut completion = features.and_then(|features| features.completion.clone());
        let signature = features.and_then(|features| features.signature.clone());
        let bound = self.bind_console(document);
        if completion.is_none() && (self.words_on() || bound) {
            completion = Some(Vec::new());
        }
        let Some(c) = text.chars().last() else {
            return;
        };
        let word = class_of(c) == Class::Word;
        if let Some(triggers) = completion {
            let settings = self.window.popups.settings;
            let incomplete = self
                .window
                .popups
                .menu
                .as_ref()
                .is_some_and(|menu| menu.incomplete)
                || self
                    .window
                    .popups
                    .asking
                    .as_ref()
                    .is_some_and(|a| a.incomplete);
            if triggers.iter().any(|t| t == text) {
                self.ask_completion(CompletionTrigger::Character(text.to_owned()));
            } else if word && incomplete {
                self.ask_completion(CompletionTrigger::Incomplete);
            } else if word
                && settings.auto
                && self.window.popups.menu.is_none()
                && self.window.popups.asking.is_none()
            {
                let pos = self.primary_cursor();
                let start = word_start(self.focused_document().text().slice(..), pos);
                if pos - start >= settings.trigger_len {
                    self.window.popups.due =
                        Some((now + settings.delay, self.window.focused, document));
                }
            } else if bound && text == "." && settings.auto {
                self.window.popups.due =
                    Some((now + settings.delay, self.window.focused, document));
            } else if !word {
                self.window.popups.due = None;
            }
        }
        if let Some(token) = self.path_token_here()
            && (c == '/' || self.window.popups.settings.auto)
        {
            self.list_path(&token);
        }
        if let Some((triggers, retriggers)) = signature {
            if triggers.iter().any(|t| t == text) {
                self.ask_signature(SignatureTrigger::Character(text.to_owned()));
            } else if self.window.popups.signature.is_some() {
                if retriggers.iter().any(|t| t == text) {
                    self.ask_signature(SignatureTrigger::Character(text.to_owned()));
                } else {
                    self.ask_signature(SignatureTrigger::ContentChange);
                }
            }
        }
    }

    /// After an insert-mode command other than typing changed the text,
    /// such as `backspace`.
    pub(crate) fn popups_edited(&mut self) {
        let incomplete = self
            .window
            .popups
            .menu
            .as_ref()
            .is_some_and(|menu| menu.incomplete);
        if incomplete {
            self.ask_completion(CompletionTrigger::Incomplete);
        }
        if self.window.popups.settings.auto
            && let Some(token) = self.path_token_here()
        {
            self.list_path(&token);
        }
        if self.window.popups.signature.is_some() {
            self.ask_signature(SignatureTrigger::ContentChange);
        }
        self.window.popups.due = None;
    }

    /// Before `changes` made from `view` land in the document: the
    /// completion survives typing inside its word, its ranges mapped;
    /// anything else closes it, as a change closes the hover popup.
    pub(crate) fn popups_land(&mut self, view: ViewId, document: DocumentId, changes: &ChangeSet) {
        if changes.is_identity() {
            return;
        }
        if self
            .window
            .popups
            .hover
            .as_ref()
            .is_some_and(|h| h.document == document)
            || self
                .window
                .popups
                .hover_ask
                .is_some_and(|h| h.document == document)
        {
            self.window.popups.close_hover();
        }
        let cursor = self.views.get(&view).map(|v| v.selection().primary().head);
        let ours = |v: ViewId, d: DocumentId| v == view && d == document;
        let keep = |start: usize| {
            cursor.is_some_and(|cursor| {
                self.window.mode == Mode::Insert && edits_within(changes, start, cursor)
            })
        };
        let asking = self
            .window
            .popups
            .asking
            .as_ref()
            .map(|a| (a.view, a.document, a.start));
        if let Some((v, d, start)) = asking
            && d == document
        {
            if ours(v, d) && keep(start) {
                if let Some(asking) = &mut self.window.popups.asking {
                    asking.start = changes.map_pos(asking.start, Assoc::Before);
                    match asking.since.compose(changes) {
                        Ok(since) => asking.since = since,
                        Err(_) => self.window.popups.asking = None,
                    }
                }
            } else {
                self.window.popups.close_completion();
            }
        }
        let menu = self
            .window
            .popups
            .menu
            .as_ref()
            .map(|m| (m.view, m.document, m.start));
        if let Some((v, d, start)) = menu
            && d == document
        {
            if ours(v, d) && keep(start) {
                if let Some(menu) = &mut self.window.popups.menu {
                    menu.start = changes.map_pos(menu.start, Assoc::Before);
                    match menu.since.compose(changes) {
                        Ok(since) => menu.since = since,
                        Err(_) => self.window.popups.menu = None,
                    }
                }
            } else {
                self.window.popups.close_completion();
            }
        }
        if let Some(signature) = &self.window.popups.signature
            && signature.document == document
            && signature.view != view
        {
            self.window.popups.close_signature();
        }
    }

    /// After a key, typed text or a command: popups whose view lost focus
    /// or whose mode ended close, the completion closes once the cursor
    /// left its word or path and is filtered by what is typed now.
    pub(crate) fn settle_popups(&mut self) {
        if self
            .window
            .popups
            .hover
            .as_ref()
            .is_some_and(|hover| hover.view != self.window.focused)
        {
            self.window.popups.close_hover();
        }
        if self.window.mode != Mode::Insert {
            self.window.popups.close_completion();
            self.window.popups.close_signature();
            return;
        }
        if self
            .window
            .popups
            .signature
            .as_ref()
            .is_some_and(|s| s.view != self.window.focused)
        {
            self.window.popups.close_signature();
        }
        let focused = (self.window.focused, self.focused_view().document());
        let pos = self.primary_cursor();
        let text = self.focused_document().text().slice(..);
        let token = self.path_token_here();
        let in_dir = |view: ViewId, document: DocumentId, dir: &Path| {
            (view, document) == focused && token.as_ref().is_some_and(|t| t.dir == dir)
        };
        let fits =
            |view: ViewId, document: DocumentId, start: usize, dir: Option<&PathBuf>| match dir {
                Some(dir) => {
                    in_dir(view, document, dir) && token.as_ref().is_some_and(|t| t.start == start)
                }
                None => (view, document) == focused && start <= pos && is_word(text, start, pos),
            };
        let popups = &self.window.popups;
        let asking_ok = popups
            .asking
            .as_ref()
            .is_none_or(|a| fits(a.view, a.document, a.start, a.path.as_ref()));
        let menu_ok = popups
            .menu
            .as_ref()
            .is_none_or(|m| fits(m.view, m.document, m.start, m.path.as_ref().map(|p| &p.dir)));
        let ask_ok = popups
            .path_ask
            .as_ref()
            .is_none_or(|a| in_dir(a.view, a.document, &a.dir));
        let listing_ok = popups
            .listing
            .as_ref()
            .is_none_or(|l| in_dir(l.view, l.document, &l.dir));
        if !ask_ok {
            self.window.popups.path_ask = None;
        }
        if !listing_ok {
            self.window.popups.listing = None;
        }
        if !asking_ok || !menu_ok {
            self.window.popups.close_menu();
            return;
        }
        self.refilter_menu();
    }
}

/// The texts the server's items insert or show, which no word item
/// repeats.
fn taken_texts(server: &[CompletionItem]) -> HashSet<&str> {
    server
        .iter()
        .flat_map(|item| [item.label.as_str(), item.new_text()])
        .collect()
}

#[allow(clippy::unnecessary_wraps)]
fn hover(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_hover();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn completion(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().command_completion();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn signature_help(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().command_signature();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(len: usize, edits: Vec<querion_core::Edit>) -> ChangeSet {
        ChangeSet::from_edits(len, edits).unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn edits_inside_the_word_are_typing() {
        use querion_core::Edit;
        assert!(edits_within(&changes(10, vec![Edit::insert(5, "x")]), 3, 5));
        assert!(edits_within(&changes(10, vec![Edit::delete(4, 5)]), 3, 5));
        assert!(edits_within(&changes(10, vec![Edit::insert(3, "x")]), 3, 3));
        assert!(!edits_within(&changes(10, vec![Edit::delete(2, 3)]), 3, 5));
        assert!(!edits_within(&changes(10, vec![Edit::delete(2, 4)]), 3, 5));
        assert!(!edits_within(
            &changes(10, vec![Edit::insert(8, "x")]),
            3,
            5
        ));
        assert!(edits_within(
            &changes(10, vec![Edit::insert(5, "x"), Edit::insert(8, "x")]),
            3,
            5
        ));
        assert!(!edits_within(&changes(10, vec![Edit::delete(4, 7)]), 3, 5));
    }
}

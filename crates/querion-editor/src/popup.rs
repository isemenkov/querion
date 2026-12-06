//! The hover popup with the diagnostics under the cursor and the
//! completion menu, which offers the schema's names in a document bound
//! to a database, from the cache at once.

use std::time::{Duration, Instant};

use querion_config::{Key, KeyCode, Modifiers};
use querion_core::grapheme::snap_to_grapheme_next;
use querion_core::{Assoc, ChangeSet, Operation, Range, Transaction};

use crate::command::{Command, Context, Scope};
use crate::commands;
use crate::completion::{self, CompletionItem, is_word, word_start};
use crate::cursor;
use crate::diagnostic;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::input::KeyPress;
use crate::markup::{Markup, Role};
use crate::mode::Mode;
use crate::motion::{Class, class_of};
use crate::schema_complete::{DATABASE_ITEMS, Pool};
use crate::view::ViewId;

pub(crate) const BUILTIN: [Command; 2] = [
    Command {
        name: "hover",
        doc: "Show the diagnostics under the cursor.",
        run: hover,
        scope: Scope::Text,
    },
    Command {
        name: "completion",
        doc: "Show the database's names at the cursor in a document bound to a database. Insert mode only.",
        run: completion,
        scope: Scope::Text,
    },
];

/// Rows the completion menu shows at most.
pub const MENU_ROWS: usize = 10;
/// Cells the completion menu is wide at most.
pub const MENU_CELLS: usize = 60;

/// When completion asks by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompletionSettings {
    pub auto: bool,
    /// Word chars before the cursor needed to ask.
    pub trigger_len: usize,
    /// Time without another key before asking.
    pub delay: Duration,
}

impl Default for CompletionSettings {
    fn default() -> Self {
        Self {
            auto: true,
            trigger_len: 2,
            delay: Duration::from_millis(250),
        }
    }
}

/// The hover popup: the diagnostics under the cursor, or a command's
/// information.
#[derive(Debug, Clone)]
pub struct HoverPopup {
    view: ViewId,
    document: DocumentId,
    anchor: usize,
    markup: Markup,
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
    start: usize,
    items: Vec<CompletionItem>,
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
    database: Option<DatabasePick>,
}

impl Menu {
    fn new(view: ViewId, document: DocumentId, start: usize, items: Vec<CompletionItem>) -> Self {
        Self {
            view,
            document,
            start,
            items,
            ranked: Vec::new(),
            query: String::new(),
            selected: 0,
            chosen: false,
            scroll: 0,
            width: 0,
            doc: None,
            version: u64::MAX,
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

    /// `items` in place of the database's, picked for `query`.
    fn set_database(&mut self, query: String, items: Vec<CompletionItem>, full: bool) {
        self.items = items;
        if let Some(pick) = &mut self.database {
            pick.query = query;
            pick.full = full;
        }
    }

    fn refilter(&mut self, query: String) {
        self.ranked = completion::rank(&self.items, &query);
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
            .filter_map(|&n| self.items.get(n))
            .map(|item| 3 + cells(item))
            .max()
            .unwrap_or(0)
            .min(MENU_CELLS);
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

/// Every popup and the requests waiting for answers.
#[derive(Debug, Default)]
pub struct Popups {
    pub(crate) settings: CompletionSettings,
    /// Columns and rows a popup may take.
    size: (usize, usize),
    hover: Option<HoverPopup>,
    menu: Option<Menu>,
    /// When a delayed completion request is due, for the view and
    /// document it was typed in.
    due: Option<(Instant, ViewId, DocumentId)>,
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
        self.hover.is_some() || self.menu.is_some()
    }

    fn close_menu(&mut self) {
        self.menu = None;
        self.due = None;
        self.database_wait = None;
    }

    pub(crate) fn close_completion(&mut self) {
        self.close_menu();
    }

    fn close_hover(&mut self) {
        self.hover = None;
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

/// Cells of an item's label and its detail after a space.
fn cells(item: &CompletionItem) -> usize {
    let detail = item.shown_detail().map_or(0, |d| d.chars().count() + 1);
    item.label.chars().count() + detail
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

    pub fn set_completion_settings(&mut self, settings: CompletionSettings) {
        for window in self.all_windows_mut() {
            window.popups.settings = settings;
        }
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
            return moved;
        }
        false
    }

    /// Closes every popup; answers still on their way are dropped.
    pub fn close_popups(&mut self) {
        self.window.popups.close_hover();
        self.window.popups.close_completion();
    }

    /// When `tick` has something to do: a delayed completion request or
    /// a save giving up on its formatting.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        [
            self.window.popups.due.map(|(at, _, _)| at),
            self.held_deadline(),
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
                self.ask_completion();
            }
        }
        self.release_held_saves(now);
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
            scroll: 0,
        });
        self.window.popups.clamp_hover();
    }

    pub(crate) fn primary_cursor(&self) -> usize {
        let view = self.focused_view();
        cursor::cursor_position(
            self.focused_document().text().slice(..),
            view.selection().primary(),
        )
    }

    /// The hover popup at the primary cursor with the diagnostics there.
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
            markup.push_paragraph(pieces);
        }
        if markup.is_empty() {
            self.set_message("no hover information");
            return;
        }
        self.window.popups.hover = Some(HoverPopup {
            view,
            document,
            anchor: pos,
            markup,
            scroll: 0,
        });
        self.window.popups.clamp_hover();
    }

    /// Opens the menu of the database's names at the primary cursor,
    /// ranked at once; nothing outside insert mode, in a document bound
    /// to no database, or with none matching. Finding none while the
    /// names are read, it waits for them.
    pub(crate) fn ask_completion(&mut self) {
        if self.window.mode != Mode::Insert {
            return;
        }
        let pos = self.primary_cursor();
        let text = self.focused_document().text();
        let start = word_start(text.slice(..), pos);
        let Some((database, items, loading)) = self.database_items(start) else {
            return;
        };
        let document = self.focused_view().document();
        if items.is_empty() {
            self.window.popups.close_completion();
            if loading {
                self.window.popups.database_wait = Some((self.window.focused, document, start));
            }
            return;
        }
        self.window.popups.close_completion();
        let mut menu = Menu::new(self.window.focused, document, start, items);
        menu.database = Some(database);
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
            .filter(|menu| menu.view == view && menu.document == document)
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
            self.ask_completion();
        }
    }

    /// Opens the menu of `items` on the word before the primary cursor,
    /// ranked as typed; nothing outside insert mode.
    pub fn offer_completions(&mut self, items: Vec<CompletionItem>) {
        if self.window.mode != Mode::Insert {
            return;
        }
        let pos = self.primary_cursor();
        let start = word_start(self.focused_document().text().slice(..), pos);
        self.open_menu_at(start, items);
    }

    fn open_menu_at(&mut self, start: usize, items: Vec<CompletionItem>) {
        self.window.popups.close_completion();
        let document = self.focused_view().document();
        let menu = Menu::new(self.window.focused, document, start, items);
        self.window.popups.menu = Some(menu);
        self.refilter_menu();
    }

    /// The menu filtered by the text from its query start to the cursor;
    /// closed when nothing matches. The database's names are picked again
    /// when the word left the query they were picked for.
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
        let word: String = text.slice(menu.start.min(pos)..pos).chars().collect();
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
        let Some(menu) = &mut self.window.popups.menu else {
            return;
        };
        menu.version = version;
        menu.refilter(word);
        if menu.is_empty() {
            self.window.popups.close_completion();
        } else {
            self.refresh_doc();
        }
    }

    fn refresh_doc(&mut self) {
        if let Some(menu) = &mut self.window.popups.menu {
            menu.doc = menu.item(menu.selected).and_then(|item| {
                let mut markup = Markup::default();
                if let Some(detail) = item.detail.as_deref().filter(|d| !d.is_empty()) {
                    markup.push_paragraph(vec![(detail.to_owned(), Role::Dim)]);
                }
                if let Some(doc) = &item.documentation {
                    markup.append(Markup::plain(doc));
                }
                (!markup.is_empty()).then_some(markup)
            });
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
                self.refresh_doc();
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
        None
    }

    /// Inserts the selected item at the primary cursor and at every other
    /// cursor with the same text before it, in the insert's undo step.
    fn accept_completion(&mut self, now: Instant) -> Result<(), EditorError> {
        let Some(menu) = self.window.popups.menu.take() else {
            return Ok(());
        };
        self.window.popups.close_completion();
        let Some(item) = menu.item(menu.selected).cloned() else {
            return Ok(());
        };
        let view = self.window.focused;
        let text = self.focused_document().text().clone();
        let slice = text.slice(..);
        let selection = self.focused_view().selection().clone();
        let primary = cursor::cursor_position(slice, selection.primary());
        let start = menu.start.min(primary);
        let new_text = item.new_text().to_owned();
        let offset = item.cursor.unwrap_or_else(|| new_text.chars().count());
        let cursors: Vec<usize> = selection
            .iter()
            .map(|&range| cursor::cursor_position(slice, range))
            .collect();
        let edits = completion::accept_edits(slice, start, primary, &cursors, &new_text);
        let landing: Vec<(usize, usize, usize)> = edits
            .iter()
            .map(|edit| (edit.from, edit.to, offset))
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
        Ok(())
    }

    /// After `text` was typed in insert mode: completion asked for as the
    /// settings say.
    pub(crate) fn popups_typed(&mut self, text: &str, now: Instant) {
        let document = self.focused_view().document();
        let Some(c) = text.chars().last() else {
            return;
        };
        if self.bind_console(document) {
            let word = class_of(c) == Class::Word;
            let settings = self.window.popups.settings;
            if word && settings.auto && self.window.popups.menu.is_none() {
                let pos = self.primary_cursor();
                let start = word_start(self.focused_document().text().slice(..), pos);
                if pos - start >= settings.trigger_len {
                    self.window.popups.due =
                        Some((now + settings.delay, self.window.focused, document));
                }
            } else if text == "." && settings.auto {
                self.window.popups.due =
                    Some((now + settings.delay, self.window.focused, document));
            } else if !word {
                self.window.popups.due = None;
            }
        }
    }

    /// After an insert-mode command other than typing changed the text,
    /// such as `backspace`.
    pub(crate) fn popups_edited(&mut self) {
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
                }
            } else {
                self.window.popups.close_completion();
            }
        }
    }

    /// After a key, typed text or a command: popups whose view lost focus
    /// or whose mode ended close, the completion closes once the cursor
    /// left its word and is filtered by what is typed now.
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
            return;
        }
        let focused = (self.window.focused, self.focused_view().document());
        let pos = self.primary_cursor();
        let text = self.focused_document().text().slice(..);
        let menu_ok = self.window.popups.menu.as_ref().is_none_or(|m| {
            (m.view, m.document) == focused && m.start <= pos && is_word(text, m.start, pos)
        });
        if !menu_ok {
            self.window.popups.close_menu();
            return;
        }
        self.refilter_menu();
    }
}

#[allow(clippy::unnecessary_wraps)]
fn hover(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_hover();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn completion(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().ask_completion();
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

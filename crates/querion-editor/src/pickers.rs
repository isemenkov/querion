//! The pickers the editor opens: their items per kind, the actions on
//! their rows and query histories.

use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroUsize;
use std::time::Instant;

use crate::command::Invocation;
use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::input::{KeyPress, has_command_modifier, printable};
use crate::jump::{Spot, Where};
use crate::layout::Axis;
use crate::mode::Mode;
use crate::picker::{
    ActionId, Cell, CellStyle, CommandEntry, Item, Items, KeyResult, Marks, Picker, PickerId,
    PickerKind, Ranked, Run, Target,
};
use crate::prompt::{self, HISTORY_LEN, Prompt, PromptKind};
use crate::request::{Place, Request};
use crate::typed::{self, ArgKind};

/// The smallest part a split of several rows may leave.
const MIN_SPLIT_ROWS: usize = 2;
const MIN_SPLIT_COLUMNS: usize = 10;

/// What the editor keeps about pickers beside the open one.
#[derive(Debug, Default)]
pub(crate) struct PickerState {
    /// The accepted queries of each kind, oldest first.
    pub(crate) history: BTreeMap<String, VecDeque<String>>,
}

impl Editor {
    /// The picker drawn over the panes, if one is open.
    #[must_use]
    pub const fn picker(&self) -> Option<&Picker> {
        self.window.picker.as_ref()
    }

    /// Opens a picker in place of any open prompt; nothing in insert mode.
    pub(crate) fn open_picker(
        &mut self,
        kind: PickerKind,
        items: Items,
        walking: bool,
    ) -> Option<PickerId> {
        self.open_picker_with(|id| Picker::new(id, kind, items, walking))
    }

    /// As `open_picker`, the picker made by `make` with its id.
    pub(crate) fn open_picker_with(
        &mut self,
        make: impl FnOnce(PickerId) -> Picker,
    ) -> Option<PickerId> {
        if self.window.mode == Mode::Insert {
            return None;
        }
        if self.window.prompt.is_some() {
            self.displace_question();
            self.window.prompt = None;
            self.end_preview();
        }
        self.window.picker = None;
        let id = PickerId(self.next_picker);
        self.next_picker += 1;
        let mut picker = make(id);
        picker.set_height(self.window.picker_height);
        self.window.picker = Some(picker);
        self.window.message = None;
        self.window.pending.clear();
        Some(id)
    }

    pub(crate) fn take_picker(&mut self) -> Option<Picker> {
        self.window.picker.take()
    }

    pub fn close_picker(&mut self) {
        self.take_picker();
        self.open_offer();
    }

    /// A picker of the files under the working directory, listed by the
    /// binary.
    pub(crate) fn file_picker(&mut self) {
        let root = self.working_dir.clone();
        let kind = PickerKind::Files { root: root.clone() };
        if let Some(picker) = self.open_picker(kind, Items::default(), true) {
            self.requests.push(Request::ListFiles { picker, root });
        }
    }

    /// A picker of the open documents, the most recently shown first.
    pub(crate) fn buffer_picker(&mut self) {
        let items = self.buffer_items();
        self.open_picker(PickerKind::Buffers, items, false);
    }

    fn buffer_items(&self) -> Items {
        let mut documents: Vec<(DocumentId, &Document)> = self.store.documents().collect();
        documents.sort_by_key(|&(id, doc)| (std::cmp::Reverse(doc.shown), id));
        documents
            .into_iter()
            .map(|(id, doc)| Item::new(self.buffer_cells(doc), Target::Document(id)))
            .collect()
    }

    /// Its name, `[+]` when modified, its errors and warnings counted.
    fn buffer_cells(&self, doc: &Document) -> [Cell; 5] {
        let count = |severity| {
            doc.diagnostics()
                .iter()
                .filter(|diagnostic| diagnostic.severity == severity)
                .count()
        };
        let counted = |letter: char, n: usize, style| {
            let text = if n == 0 {
                String::new()
            } else {
                format!("{letter}{n}")
            };
            Cell::styled(text, style)
        };
        let modified = if doc.is_modified() { "[+]" } else { "" };
        let name = self.document_name(doc);
        [
            Cell::file_icon(&name),
            Cell::matched(name),
            Cell::styled(modified, CellStyle::Modified),
            counted('E', count(crate::Severity::Error), CellStyle::Error),
            counted('W', count(crate::Severity::Warning), CellStyle::Warning),
        ]
    }

    /// The command palette: every registered command in name order with
    /// the keys bound to it in the current mode, then every `:` command
    /// with its aliases; while the query is empty the ones run from it
    /// come first, newest first. The chosen one gets `count` and
    /// `register`.
    pub(crate) fn command_palette(&mut self, count: Option<NonZeroUsize>, register: Option<char>) {
        if self.window.mode == Mode::Insert {
            return;
        }
        let (items, front) = self.command_items();
        if self
            .open_picker(PickerKind::Commands { count, register }, items, false)
            .is_some()
            && let Some(picker) = &mut self.window.picker
        {
            picker.set_front(front);
        }
    }

    fn command_items(&self) -> (Items, Vec<usize>) {
        let mut bound: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
        for (keys, name) in self.keymap.bindings(self.window.mode) {
            bound.entry(name).or_default().push(keys.to_string());
        }
        for (keys, name) in self.keymap.grid_bindings() {
            bound
                .entry(name)
                .or_default()
                .push(format!("{keys} (result)"));
        }
        let row = |name: String, entry: CommandEntry| {
            Item::new(
                [
                    Cell::matched(name),
                    Cell::styled(entry.keys.as_str(), CellStyle::Dim),
                    Cell::styled(entry.doc, CellStyle::Dim),
                ],
                Target::Command(entry),
            )
        };
        let registered = self
            .registry
            .iter()
            .filter(|command| self.command_on(command.name))
            .map(|command| {
                row(
                    command.name.to_owned(),
                    CommandEntry {
                        run: Run::Registered(command.name),
                        keys: bound
                            .get(command.name)
                            .map_or_default(|keys| keys.join(", ")),
                        doc: command.doc,
                    },
                )
            });
        let typed = typed::typed_commands()
            .iter()
            .filter(|command| self.command_on(command.name))
            .map(|command| {
                row(
                    format!(":{}", command.name),
                    CommandEntry {
                        run: Run::Typed {
                            name: command.name,
                            needs_argument: matches!(command.args, ArgKind::Required(_)),
                        },
                        keys: command
                            .aliases
                            .iter()
                            .map(|alias| format!(":{alias}"))
                            .collect::<Vec<_>>()
                            .join(", "),
                        doc: command.doc,
                    },
                )
            });
        let items: Vec<Item> = registered.chain(typed).collect();
        let front = self
            .histories
            .palette()
            .filter_map(|recent| items.iter().position(|item| *item.cells[0].text == *recent))
            .collect();
        (items.into_iter().collect(), front)
    }

    /// The kind's items built again, with the rows to show first; `None`
    /// for kinds whose items come from elsewhere.
    fn rebuilt(&self, kind: &PickerKind) -> Option<(Items, Vec<usize>)> {
        match kind {
            PickerKind::Buffers => Some((self.buffer_items(), Vec::new())),
            PickerKind::Commands { .. } => Some(self.command_items()),
            PickerKind::Files { .. }
            | PickerKind::Line { .. }
            | PickerKind::Prefixes
            | PickerKind::Passwords
            | PickerKind::Containers { .. }
            | PickerKind::Servers { .. }
            | PickerKind::ExportFormat => None,
            PickerKind::Connections { .. } => Some((self.connection_rows(), Vec::new())),
            PickerKind::ConnectionForm { .. } => Some((self.form_items(), Vec::new())),
        }
    }

    /// The rows the picker shows at once, from the layout; the list
    /// scrolls to keep the selected row among them.
    pub fn set_picker_room(&mut self, rows: usize) {
        self.window.picker_height = rows;
        if let Some(picker) = &mut self.window.picker {
            picker.set_height(rows);
        }
    }

    fn open_picker_id(&self, picker: PickerId) -> Option<&Picker> {
        self.window
            .picker
            .as_ref()
            .filter(|open| open.id() == picker)
    }

    /// Files listed for `Request::ListFiles`, as paths relative to the
    /// root, appended to the open picker if it is `picker`; `done` once
    /// the listing ended. True when taken.
    pub(crate) fn picker_items_here(
        &mut self,
        picker: PickerId,
        labels: Vec<String>,
        done: bool,
    ) -> bool {
        let Some(PickerKind::Files { root }) = self.open_picker_id(picker).map(Picker::kind) else {
            return false;
        };
        let items: Vec<Item> = labels
            .into_iter()
            .map(|label| {
                let path = root.join(&label);
                Item::new(
                    [Cell::file_icon(&label), Cell::matched(label)],
                    Target::Path(path),
                )
            })
            .collect();
        if let Some(open) = &mut self.window.picker {
            open.append(items, done);
        }
        true
    }

    /// The listing for `picker` failed; what it listed stays. True when
    /// `picker` is open.
    pub(crate) fn picker_error_here(&mut self, picker: PickerId, message: &str) -> bool {
        if self.open_picker_id(picker).is_none() {
            return false;
        }
        if let Some(open) = &mut self.window.picker {
            open.stop_walking();
        }
        self.set_message(format!("cannot list files: {message}"));
        true
    }

    /// The answer to `Request::RankPicker`; taken when `picker` is open
    /// and `generation` is newer than the ranking shown. True when taken.
    pub(crate) fn picker_ranked_here(
        &mut self,
        picker: PickerId,
        generation: u64,
        ranked: Ranked,
    ) -> bool {
        match &mut self.window.picker {
            Some(open) if open.id() == picker => open.take_ranking(generation, ranked),
            _ => false,
        }
    }

    pub(crate) fn queue_ranking(&mut self) {
        let Some(picker) = &mut self.window.picker else {
            return;
        };
        if let Some((generation, query)) = picker.wanted_ranking() {
            self.requests.push(Request::RankPicker {
                picker: picker.id(),
                generation,
                query,
                kind: picker.kind().clone(),
                items: picker.items().clone(),
                narrow: picker.narrow(),
            });
        }
    }

    /// A key while a picker is open; the keymap is not used.
    pub(crate) fn picker_key(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        let Some(picker) = &mut self.window.picker else {
            return Ok(());
        };
        let mut result = picker.key(press.key);
        if result == KeyResult::Other {
            if !has_command_modifier(press.key)
                && let Some(text) = printable(press.text.as_deref())
            {
                picker.insert(text);
                self.switch_typed_prefix();
                return Ok(());
            }
            if let Some(fallback) = press.fallback {
                result = picker.key(fallback);
            }
        }
        match result {
            KeyResult::DropPrefix => self.drop_prefix(),
            KeyResult::Action(id) => return self.picker_action(id, now),
            KeyResult::Close if matches!(picker.kind(), PickerKind::ConnectionForm { .. }) => {
                self.leave_form();
            }
            KeyResult::Close if matches!(picker.kind(), PickerKind::Servers { .. }) => {
                self.show_form();
            }
            KeyResult::Close => self.close_picker(),
            KeyResult::History(back) => {
                let name = picker.kind().name();
                let history = self.pickers.history.get(name).cloned().unwrap_or_default();
                picker.browse(&history, back);
                self.switch_typed_prefix();
            }
            KeyResult::Done => self.switch_typed_prefix(),
            KeyResult::Other => {}
        }
        Ok(())
    }

    /// The targets the action applies to: the marked rows for one of
    /// marked rows when some are marked, else the selected row.
    fn action_targets(&self, marks: Marks) -> Vec<Target> {
        let Some(picker) = &self.window.picker else {
            return Vec::new();
        };
        if marks == Marks::Many && picker.marked_count() > 0 {
            return picker.marked_targets();
        }
        picker.target().cloned().into_iter().collect()
    }

    /// Runs the open picker's action `id` on its rows.
    ///
    /// # Errors
    ///
    /// The command's own error; `NoRoom` for a split of one row.
    fn picker_action(&mut self, id: ActionId, now: Instant) -> Result<(), EditorError> {
        let Some(picker) = &self.window.picker else {
            return Ok(());
        };
        let kind = picker.kind().clone();
        let Some(action) = kind.actions().iter().find(|action| action.id == id) else {
            return Ok(());
        };
        if self.connections_action(id, &kind) {
            return Ok(());
        }
        let targets = self.action_targets(action.marks);
        let Some(picker) = &self.window.picker else {
            return Ok(());
        };
        if targets.is_empty() {
            return Ok(());
        }
        if action.stays_open {
            self.change_rows(id, &targets, now);
            self.rebuild_picker();
            return Ok(());
        }
        let selected = picker.target().cloned();
        let query = picker.query().to_owned();
        if !query.is_empty() {
            let history = self
                .pickers
                .history
                .entry(kind.name().to_owned())
                .or_default();
            prompt::remember(history, &query);
        }
        let place = match id {
            ActionId::Split(axis) => Place::Split {
                from: self.window.focused,
                axis,
            },
            _ => Place::Focused,
        };
        if let [target] = targets.as_slice() {
            return self.accept_target(&kind, target.clone(), place, now);
        }
        let first = selected
            .filter(|target| targets.contains(target))
            .unwrap_or_else(|| targets[0].clone());
        self.close_picker();
        if let Place::Split { axis, .. } = place {
            self.open_in_splits(targets, axis);
        } else {
            let rest: Vec<Target> = targets.into_iter().filter(|t| *t != first).collect();
            self.open_target(first, Place::Focused)?;
            for target in rest {
                self.open_target(target, Place::Tab)?;
            }
        }
        self.scroll_to_cursor(self.window.focused);
        Ok(())
    }

    /// Each target in a new split off the focused view while there is
    /// room, the rest as tabs.
    pub(crate) fn open_in_splits(&mut self, targets: Vec<Target>, axis: Axis) {
        let from = self.window.focused;
        let fit = self.splits_fitting(from, axis).min(targets.len());
        let over = targets.len() - fit;
        for (n, target) in targets.into_iter().enumerate() {
            let place = if n < fit {
                Place::Split { from, axis }
            } else {
                Place::Tab
            };
            if let Err(err) = self.open_target(target, place) {
                self.set_message(err.to_string());
            }
        }
        if over > 0 {
            let splits = if over == 1 { "split" } else { "splits" };
            self.set_message(format!("no room for {over} more {splits}; opened as tabs"));
        }
    }

    /// How many splits along `axis` `view` takes, each leaving the parts
    /// big enough to read; all of them while its size is not known.
    fn splits_fitting(&self, view: crate::view::ViewId, axis: Axis) -> usize {
        let Some(view) = self.store.view(view) else {
            return usize::MAX;
        };
        let (size, least) = match axis {
            Axis::Horizontal => (view.height, MIN_SPLIT_ROWS),
            Axis::Vertical => (view.width, MIN_SPLIT_COLUMNS),
        };
        if size == 0 {
            return usize::MAX;
        }
        size / (2 * least)
    }

    /// Opens a path, document or spot at `place`.
    ///
    /// # Errors
    ///
    /// `NoRoom` for a split.
    pub(crate) fn open_target(&mut self, target: Target, place: Place) -> Result<(), EditorError> {
        match target {
            Target::Path(path) => self.open_path(path, place),
            Target::Document(id) => match self.show_document_at(id, place) {
                Err(EditorError::UnknownDocument(_)) => {
                    self.set_message("buffer closed");
                    Ok(())
                }
                result => result,
            },
            Target::Spot(spot) => self.open_spot(spot, place),
            Target::Command(_)
            | Target::Prefix(_)
            | Target::Password(_)
            | Target::Connection(_)
            | Target::NewConnection
            | Target::Container(_)
            | Target::Server(_)
            | Target::ExportFormat(_)
            | Target::FormField(_) => Ok(()),
        }
    }

    /// Goes to `spot` at `place`, pushing a jump; as a tab its document
    /// is opened in no view.
    pub(crate) fn open_spot(&mut self, spot: Spot, place: Place) -> Result<(), EditorError> {
        match place {
            Place::Tab => {
                if let Where::Closed { path, .. } = spot.at {
                    return self.open_path(path, Place::Tab);
                }
                return Ok(());
            }
            Place::Split { from, axis } => {
                let from = if self.store.has_view(from) {
                    from
                } else {
                    self.window.focused
                };
                self.room(from, axis)?;
                self.focus(from)?;
                self.split_view(axis)?;
            }
            Place::Focused | Place::Restored => {}
        }
        self.push_jump(self.window.focused);
        self.go_to_spot(spot)
    }

    /// Opens one row's target at `place`, or runs its command, and closes
    /// the picker.
    ///
    /// # Errors
    ///
    /// The command's own error; `NoRoom` for a split.
    fn accept_target(
        &mut self,
        kind: &PickerKind,
        target: Target,
        place: Place,
        now: Instant,
    ) -> Result<(), EditorError> {
        match target {
            Target::Command(entry) => return self.accept_command(kind, entry.run, now),
            Target::Password(item) => {
                self.close_picker();
                self.ask_to_forget(item);
                return Ok(());
            }
            target @ (Target::Connection(_) | Target::Container(_)) => {
                self.database_target(kind, target);
                return Ok(());
            }
            Target::Server(found) => {
                self.server_picked(&found);
                return Ok(());
            }
            Target::ExportFormat(format) => {
                self.export_format_chosen(format);
                return Ok(());
            }
            target @ (Target::NewConnection | Target::FormField(_)) => {
                self.form_target(&target);
                return Ok(());
            }
            Target::Prefix(prefix) => {
                self.open_prefix(prefix, "", 0);
                return Ok(());
            }
            target @ (Target::Path(_) | Target::Document(_) | Target::Spot(_)) => {
                self.close_picker();
                self.open_target(target, place)?;
            }
        }
        self.scroll_to_cursor(self.window.focused);
        Ok(())
    }

    /// Runs the palette's chosen command with the palette's count and
    /// register, and closes the palette.
    fn accept_command(
        &mut self,
        kind: &PickerKind,
        run: Run,
        now: Instant,
    ) -> Result<(), EditorError> {
        let name = self
            .window
            .picker
            .as_ref()
            .and_then(Picker::selected_item)
            .map(|item| item.cells[0].text.to_string());
        self.take_picker();
        if let Some(name) = name {
            self.note_command(name);
        }
        let (count, register) = match *kind {
            PickerKind::Commands { count, register } => (count, register),
            _ => (None, None),
        };
        let invocation = Invocation {
            count,
            register,
            char: None,
            second_char: None,
            now,
        };
        self.run_entry(run, invocation)
    }

    /// Puts a palette label first among the recent commands.
    fn note_command(&mut self, label: String) {
        self.histories.note_palette(label);
    }

    /// An action that keeps the picker open, on `targets`.
    fn change_rows(&mut self, id: ActionId, targets: &[Target], now: Instant) {
        match id {
            ActionId::CloseBuffer => {
                let mut kept = 0;
                let mut to_scratch = false;
                for target in targets {
                    let Target::Document(document) = target else {
                        continue;
                    };
                    match self.close_buffer_of(*document, false) {
                        Ok(scratch) => to_scratch |= scratch,
                        Err(EditorError::Unsaved) => kept += 1,
                        Err(err) => self.set_message(err.to_string()),
                    }
                }
                match kept {
                    0 => {}
                    1 => self.set_message("1 buffer has unsaved changes"),
                    n => self.set_message(format!("{n} buffers have unsaved changes")),
                }
                if to_scratch && self.settings.dashboard_on_last_close() {
                    self.close_picker();
                    self.dashboard_after_last_close();
                }
            }
            ActionId::SaveBuffer => {
                for target in targets {
                    if let Target::Document(document) = target
                        && let Err(err) = self.save_document(*document, None, false, now)
                    {
                        self.set_message(err.to_string());
                    }
                }
            }
            ActionId::EditConnection => {
                if let [Target::Connection(name)] = targets {
                    self.edit_connection(name);
                }
            }
            ActionId::RemoveConnection => {
                if let [Target::Connection(name)] = targets {
                    self.ask_to_remove(name);
                }
            }
            ActionId::ChangeField => {
                if let [Target::FormField(field)] = targets {
                    self.change_field(*field);
                }
            }
            ActionId::Accept
            | ActionId::Split(_)
            | ActionId::AddConnection
            | ActionId::SaveConnection
            | ActionId::GivePassword
            | ActionId::TestConnection
            | ActionId::FillFromUrl
            | ActionId::FillFromEnv
            | ActionId::FindServers => {}
        }
    }

    /// The open picker's items built again, its query, selection and
    /// marks kept on the same targets.
    pub(crate) fn rebuild_picker(&mut self) {
        let Some(kind) = self
            .window
            .picker
            .as_ref()
            .map(|picker| picker.kind().clone())
        else {
            return;
        };
        let Some((items, _)) = self.rebuilt(&kind) else {
            return;
        };
        if let Some(picker) = &mut self.window.picker {
            picker.replace_items(items);
        }
    }

    /// A click on row `row` of those shown; a double click accepts it.
    ///
    /// # Errors
    ///
    /// As `ret`.
    pub fn click_picker(
        &mut self,
        row: usize,
        count: u32,
        now: Instant,
    ) -> Result<bool, EditorError> {
        let Some(picker) = &mut self.window.picker else {
            return Ok(false);
        };
        let n = picker.scroll() + row;
        if n >= picker.len() {
            return Ok(false);
        }
        picker.select(n);
        if count >= 2 {
            let first = picker.kind().actions().first();
            self.picker_action(first.map_or(ActionId::Accept, |action| action.id), now)?;
        }
        Ok(true)
    }

    /// The wheel over the list: scrolls it by `lines` rows.
    pub fn scroll_picker(&mut self, lines: isize) -> bool {
        let Some(picker) = &mut self.window.picker else {
            return false;
        };
        let before = (picker.scroll(), picker.selected());
        picker.scroll_by(lines);
        (picker.scroll(), picker.selected()) != before
    }

    /// Opens the `:` line with `name ` typed; a `:` command needing no
    /// argument runs at once.
    pub(crate) fn run_entry(
        &mut self,
        run: Run,
        invocation: Invocation,
    ) -> Result<(), EditorError> {
        match run {
            Run::Registered(name) => self.run(name, invocation),
            Run::Typed {
                name,
                needs_argument: false,
            } => self.run_typed(name, invocation.now),
            Run::Typed {
                name,
                needs_argument: true,
            } => {
                let input = format!("{name} ");
                self.open_prompt(Prompt::with_input(PromptKind::Command, ":", input));
                Ok(())
            }
        }
    }

    /// The accepted queries of each kind, oldest first, at most
    /// `HISTORY_LEN` each.
    pub(crate) fn picker_history(&self) -> BTreeMap<String, Vec<String>> {
        self.pickers
            .history
            .iter()
            .filter(|(_, queries)| !queries.is_empty())
            .map(|(kind, queries)| (kind.clone(), queries.iter().cloned().collect()))
            .collect()
    }

    pub(crate) fn seed_picker_history(&mut self, history: BTreeMap<String, Vec<String>>) {
        self.pickers.history = history
            .into_iter()
            .map(|(kind, queries)| {
                let skip = queries.len().saturating_sub(HISTORY_LEN);
                (kind, queries.into_iter().skip(skip).collect())
            })
            .collect();
    }
}

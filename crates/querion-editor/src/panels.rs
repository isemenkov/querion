//! The editor's docks and panels: focus moving between views and panels,
//! the panel keys and commands.

use std::time::Instant;

use crate::command::{Command, Context, Invocation, Scope};
use crate::dock::{DEFAULT_BOTTOM, DEFAULT_LEFT, DEFAULT_RIGHT, DockSide};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::input::{Action, KeyPress, has_command_modifier, printable};
use crate::layout::Direction;
use crate::mode::Mode;
use crate::panel::{FilterKey, Panel, PanelId, PanelKind};
use crate::view::ViewId;

/// What has the keys: a view or a panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    View(ViewId),
    Panel(PanelId),
}

/// The `[panels]` settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelSettings {
    pub left_size: u16,
    pub right_size: u16,
    pub bottom_size: u16,
    pub database: DockSide,
}

impl Default for PanelSettings {
    fn default() -> Self {
        Self {
            left_size: DEFAULT_LEFT,
            right_size: DEFAULT_RIGHT,
            bottom_size: DEFAULT_BOTTOM,
            database: DockSide::Left,
        }
    }
}

impl PanelSettings {
    pub(crate) const fn size(self, side: DockSide) -> u16 {
        match side {
            DockSide::Left => self.left_size,
            DockSide::Right => self.right_size,
            DockSide::Bottom => self.bottom_size,
        }
    }

    const fn side(self, kind: PanelKind) -> DockSide {
        match kind {
            PanelKind::Database => self.database,
        }
    }
}

const fn command(
    name: &'static str,
    doc: &'static str,
    run: fn(&mut Context<'_>) -> Result<(), EditorError>,
) -> Command {
    Command {
        name,
        doc,
        run,
        scope: Scope::Global,
    }
}

pub(crate) const BUILTIN: [Command; 19] = [
    command(
        "toggle_left_dock",
        "Show or hide the left dock.",
        toggle_left_dock,
    ),
    command(
        "toggle_right_dock",
        "Show or hide the right dock.",
        toggle_right_dock,
    ),
    command(
        "toggle_bottom_dock",
        "Show or hide the bottom dock.",
        toggle_bottom_dock,
    ),
    command(
        "grow_dock",
        "Make the focused or last focused dock bigger.",
        grow_dock,
    ),
    command(
        "shrink_dock",
        "Make the focused or last focused dock smaller.",
        shrink_dock,
    ),
    command("panel_down", "Select the next panel row.", panel_down),
    command("panel_up", "Select the previous panel row.", panel_up),
    command("panel_first", "Select the first panel row.", panel_first),
    command("panel_last", "Select the last panel row.", panel_last),
    command(
        "panel_page_down",
        "Select the panel row a page down.",
        panel_page_down,
    ),
    command(
        "panel_page_up",
        "Select the panel row a page up.",
        panel_page_up,
    ),
    command("panel_expand", "Expand the selected row.", panel_expand),
    command(
        "panel_collapse",
        "Collapse the selected row, or the selected row's parent.",
        panel_collapse,
    ),
    command(
        "panel_open",
        "Expand or collapse the selected row.",
        panel_open,
    ),
    command("panel_filter", "Filter the panel's rows.", panel_filter),
    command(
        "panel_next_tab",
        "Show the dock's next panel.",
        panel_next_tab,
    ),
    command(
        "panel_prev_tab",
        "Show the dock's previous panel.",
        panel_prev_tab,
    ),
    command("panel_close", "Hide the panel's dock.", panel_close),
    command(
        "panel_leave",
        "Return to the last focused view.",
        panel_leave,
    ),
];

impl Editor {
    /// What has the keys.
    #[must_use]
    pub fn focused_on(&self) -> Focus {
        self.window
            .panel_focus
            .map_or(Focus::View(self.window.focused), Focus::Panel)
    }

    #[must_use]
    pub const fn docks(&self) -> &crate::dock::Docks {
        &self.window.docks
    }

    #[must_use]
    pub fn panel(&self, id: PanelId) -> Option<&Panel> {
        self.window.panels.get(&id)
    }

    /// The panel of `kind`.
    #[must_use]
    pub fn panel_of(&self, kind: PanelKind) -> Option<&Panel> {
        self.window.panels.values().find(|panel| panel.kind == kind)
    }

    fn panel_id(&self, kind: PanelKind) -> Option<PanelId> {
        self.panel_of(kind).map(Panel::id)
    }

    #[must_use]
    pub const fn panel_settings(&self) -> &PanelSettings {
        &self.panel_settings
    }

    /// Takes the `[panels]` settings: panels move to their docks, and a
    /// size the settings changed applies.
    pub fn set_panel_settings(&mut self, settings: PanelSettings) {
        let old = self.panel_settings;
        for window in self.all_windows_mut() {
            for side in DockSide::ALL {
                if settings.size(side) != old.size(side) {
                    window.docks.resize(side, settings.size(side));
                }
            }
        }
        self.panel_settings = settings;
        self.place_panels();
    }

    /// Puts each panel in the dock its kind is set to.
    pub(crate) fn place_panels(&mut self) {
        let placed: Vec<(PanelId, DockSide)> = self
            .window
            .panels
            .values()
            .map(|panel| (panel.id, self.panel_settings.side(panel.kind)))
            .collect();
        for (id, side) in placed {
            if self.window.docks.side_of(id) == Some(side) {
                continue;
            }
            if let Some(from) = self.window.docks.side_of(id) {
                self.window.docks.get_mut(from).remove(id);
            }
            self.window.docks.get_mut(side).add(id);
        }
        if let Some(id) = self.window.panel_focus
            && !self
                .window
                .docks
                .get(self.window.docks.side_of(id).unwrap_or(DockSide::Bottom))
                .is_shown()
        {
            self.window.panel_focus = None;
        }
    }

    /// The rows and columns a frame draws a dock's list with; 0 rows
    /// when it is not drawn, which moves the focus in it to the view.
    pub fn set_dock_size(&mut self, side: DockSide, rows: usize, columns: usize) {
        self.settle_panels();
        let dock = self.window.docks.get_mut(side);
        dock.drawn = Some((rows, columns));
        let panels = dock.panels.clone();
        for id in panels {
            if let Some(panel) = self.window.panels.get_mut(&id) {
                panel.list.set_height(rows);
            }
        }
        if rows == 0
            && let Some(id) = self.window.panel_focus
            && self.window.docks.side_of(id) == Some(side)
        {
            self.leave_panel();
        }
    }

    /// Rebuilds the panels whose sources changed since the last call.
    pub fn settle_panels(&mut self) {
        self.build_tree();
    }

    /// Gives a panel the keys. The view keeps its place and draws
    /// unfocused; insert and select mode end.
    pub(crate) fn focus_panel(&mut self, id: PanelId) {
        let Some(side) = self.window.docks.side_of(id) else {
            return;
        };
        self.close_popups();
        if self.window.mode != Mode::Normal {
            self.set_mode(Mode::Normal);
            self.settle_view(self.window.focused);
        }
        self.seal_focused();
        self.window.pending.clear();
        let dock = self.window.docks.get_mut(side);
        dock.active = Some(id);
        dock.open = true;
        self.window.docks.last_focused = Some(side);
        self.window.panel_focus = Some(id);
    }

    /// The keys go back to the last focused view.
    pub(crate) fn leave_panel(&mut self) {
        if self.window.panel_focus.take().is_some() {
            self.window.pending.clear();
            self.settle_view(self.window.focused);
        }
    }

    /// Opens a closed dock and focuses its panel, or closes an open one.
    pub(crate) fn toggle_dock(&mut self, side: DockSide) {
        let dock = self.window.docks.get(side);
        if dock.open {
            self.window.docks.get_mut(side).open = false;
            if self
                .window
                .panel_focus
                .is_some_and(|id| self.window.docks.side_of(id) == Some(side))
            {
                self.leave_panel();
            }
            return;
        }
        if let Some(id) = dock.active {
            self.focus_panel(id);
            self.settle_tree();
        } else {
            self.window.docks.get_mut(side).open = true;
            self.set_message(format!("no panels in the {} dock", side.name()));
        }
    }

    /// Shows and focuses the panel of `kind`; on the focused panel,
    /// returns to the view.
    pub(crate) fn open_panel(&mut self, kind: PanelKind) {
        let Some(id) = self.panel_id(kind) else {
            return;
        };
        if self.window.panel_focus == Some(id) {
            self.leave_panel();
            return;
        }
        self.focus_panel(id);
        self.settle_tree();
    }

    /// The dock `grow_dock` and `shrink_dock` change: the focused one,
    /// else the one focused last, else the first open one.
    fn sized_dock(&self) -> Option<DockSide> {
        if let Some(id) = self.window.panel_focus {
            return self.window.docks.side_of(id);
        }
        self.window.docks.last_focused.or_else(|| {
            [DockSide::Bottom, DockSide::Left, DockSide::Right]
                .into_iter()
                .find(|&side| self.window.docks.get(side).is_shown())
        })
    }

    /// Sets a dock's size in cells, clamped; by a drag on its edge.
    pub fn resize_dock(&mut self, side: DockSide, cells: u16) -> bool {
        let before = self.window.docks.get(side).size;
        self.window.docks.resize(side, cells);
        self.window.docks.get(side).size != before
    }

    fn grow(&mut self, count: usize, grow: bool) {
        let Some(side) = self.sized_dock() else {
            self.set_message("no dock to resize");
            return;
        };
        let cells = i64::from(side.step()) * i64::try_from(count).unwrap_or(i64::MAX);
        self.window
            .docks
            .grow(side, if grow { cells } else { cells.saturating_neg() });
    }

    /// `focus_direction` from a panel: back to the views at the dock's
    /// edge, the one focused last.
    pub(crate) fn panel_direction(&mut self, panel: PanelId, direction: Direction) {
        let Some(side) = self.window.docks.side_of(panel) else {
            return;
        };
        let edge = match (side, direction) {
            (DockSide::Left, Direction::Right) => Direction::Left,
            (DockSide::Right, Direction::Left) => Direction::Right,
            (DockSide::Bottom, Direction::Up) => Direction::Down,
            _ => return,
        };
        let best = self
            .window
            .layout
            .on_edge(edge)
            .into_iter()
            .max_by_key(|id| self.views.get(id).map_or(0, |view| view.focused_at));
        self.leave_panel();
        if let Some(id) = best {
            self.focus(id).ok();
            self.settle_view(id);
        }
    }

    /// The open dock a move from the window's edge towards `direction`
    /// continues into.
    pub(crate) fn dock_towards(&self, direction: Direction) -> Option<PanelId> {
        let side = match direction {
            Direction::Left => DockSide::Left,
            Direction::Right => DockSide::Right,
            Direction::Down => DockSide::Bottom,
            Direction::Up => return None,
        };
        let dock = self.window.docks.get(side);
        dock.is_visible().then_some(dock.active).flatten()
    }

    fn focused_panel_mut(&mut self) -> Option<&mut Panel> {
        let id = self.window.panel_focus?;
        self.window.panels.get_mut(&id)
    }

    /// A key while a panel has focus: its filter line takes it, else the
    /// `[panel]` keys, which reach only global commands.
    pub(crate) fn panel_key(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        let Some(panel) = self.focused_panel_mut() else {
            return Ok(());
        };
        if panel.list.is_filtering() {
            if !has_command_modifier(press.key)
                && let Some(text) = printable(press.text.as_deref())
            {
                panel.list.filter_insert(text);
            } else if panel.list.filter_key(press.key) == FilterKey::Other
                && let Some(fallback) = press.fallback
            {
                panel.list.filter_key(fallback);
            }
            return Ok(());
        }
        let layer = (panel.kind == PanelKind::Database).then_some(crate::keymap::KeyLayer::Tree);
        match self.window.pending.feed_panel(&self.keymap, press, layer) {
            Action::Run {
                name,
                char,
                second_char,
                ..
            } => {
                let result = self.run(
                    name,
                    Invocation {
                        count: None,
                        register: None,
                        char,
                        second_char,
                        now,
                    },
                );
                self.window.pending.forget_ran();
                self.settle_tree();
                result
            }
            Action::Type(_) | Action::Wait | Action::Drop => Ok(()),
            Action::UnknownRegister(name) => Err(EditorError::UnknownRegister(name)),
        }
    }

    /// Runs `change` on the focused panel's list.
    fn panel_move(&mut self, change: impl FnOnce(&mut crate::panel::PanelList)) {
        if let Some(panel) = self.focused_panel_mut() {
            change(&mut panel.list);
        }
    }

    fn panel_open_selected(&mut self) {
        if let Some(panel) = self.focused_panel_mut()
            && panel.list.selected_is_branch()
        {
            panel.list.toggle();
        }
    }

    fn panel_tab(&mut self, forward: bool) {
        let Some(id) = self.window.panel_focus else {
            return;
        };
        let Some(side) = self.window.docks.side_of(id) else {
            return;
        };
        if let Some(next) = self.window.docks.get(side).step(forward) {
            self.focus_panel(next);
        }
    }

    /// Hides the focused panel's dock.
    fn close_panel_dock(&mut self) {
        let Some(side) = self
            .window
            .panel_focus
            .and_then(|id| self.window.docks.side_of(id))
        else {
            return;
        };
        self.window.docks.get_mut(side).open = false;
        self.leave_panel();
    }

    /// A click on row `row` of the dock's shown rows: selects it and
    /// focuses the panel; a second click opens it.
    ///
    /// # Errors
    ///
    /// As `panel_open`.
    pub fn click_panel(
        &mut self,
        side: DockSide,
        row: usize,
        count: u32,
    ) -> Result<bool, EditorError> {
        let Some(id) = self.window.docks.get(side).active else {
            return Ok(false);
        };
        if self.window.panel_focus != Some(id) {
            self.focus_panel(id);
        }
        let Some(panel) = self.window.panels.get(&id) else {
            return Ok(true);
        };
        let n = panel.list.scroll() + row;
        if n >= panel.list.row_count() {
            return Ok(true);
        }
        self.panel_move(|list| list.select(n));
        if count >= 2 {
            self.panel_open_selected();
        }
        self.settle_tree();
        Ok(true)
    }

    /// A click on a dock's tab: shows and focuses that panel.
    pub fn click_panel_tab(&mut self, panel: PanelId) -> bool {
        if self.window.panels.contains_key(&panel) {
            self.focus_panel(panel);
            return true;
        }
        false
    }

    /// The wheel over a dock scrolls its list by `lines`.
    pub fn scroll_panel(&mut self, side: DockSide, lines: isize) -> bool {
        let Some(id) = self.window.docks.get(side).active else {
            return false;
        };
        self.window
            .panels
            .get_mut(&id)
            .is_some_and(|panel| panel.list.scroll_by(lines))
    }
}

#[allow(clippy::unnecessary_wraps)]
fn toggle_left_dock(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().toggle_dock(DockSide::Left);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn toggle_right_dock(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().toggle_dock(DockSide::Right);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn toggle_bottom_dock(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().toggle_dock(DockSide::Bottom);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn grow_dock(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    ctx.editor_mut().grow(count, true);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn shrink_dock(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    ctx.editor_mut().grow(count, false);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_move(|list| list.step(1));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_move(|list| list.step(-1));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_first(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_move(|list| list.select(0));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_last(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_move(|list| list.select(usize::MAX));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_page_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_move(|list| list.page(true));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_page_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_move(|list| list.page(false));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_expand(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_move(|list| {
        list.expand();
    });
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_collapse(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut()
        .panel_move(crate::panel::PanelList::collapse);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_open(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_open_selected();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_filter(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if let Some(panel) = ctx.editor_mut().focused_panel_mut() {
        panel.list.start_filter();
    }
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_next_tab(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_tab(true);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_prev_tab(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().panel_tab(false);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_close(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().close_panel_dock();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn panel_leave(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().leave_panel();
    Ok(())
}

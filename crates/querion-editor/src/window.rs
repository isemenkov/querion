use std::collections::BTreeMap;
use std::fmt;

use crate::dashboard::Shown;
use crate::editor::{Editor, PendingJump, Preview, Waiting, Wanted};
use crate::error::EditorError;
use crate::input::Pending;
use crate::layout::Layout;
use crate::mode::Mode;
use crate::mouse::Drag;
use crate::panels::dock::Docks;
use crate::panels::panel::{Panel, PanelId, PanelKind};
use crate::picker::{Picker, PickerId};
use crate::popup::Popups;
use crate::prompt::Prompt;
use crate::search::Hits;
use crate::view::ViewId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub(crate) u32);

impl fmt::Display for WindowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What the window shows and is typing.
#[derive(Debug)]
pub(crate) struct WindowState {
    pub(crate) id: WindowId,
    pub(crate) layout: Layout,
    pub(crate) focused: ViewId,
    pub(crate) mode: Mode,
    pub(crate) pending: Pending,
    pub(crate) message: Option<String>,
    pub(crate) prompt: Option<Prompt>,
    pub(crate) picker: Option<Picker>,
    /// The picker rows the layout has room for.
    pub(crate) picker_height: usize,
    pub(crate) docks: Docks,
    pub(crate) panels: BTreeMap<PanelId, Panel>,
    /// The panel with the keys; `None` while a view has them.
    pub(crate) panel_focus: Option<PanelId>,
    pub(crate) popups: Popups,
    pub(crate) preview: Option<Preview>,
    pub(crate) pending_jump: Option<PendingJump>,
    /// The pointer press a drag extends from.
    pub(crate) drag: Option<Drag>,
    pub(crate) dashboard: Option<Shown>,
    pub(crate) hits: Option<Hits>,
    /// Whether hits are drawn; off after `esc` until the next search.
    pub(crate) hits_on: bool,
    pub(crate) wanted: Option<Wanted>,
    pub(crate) waiting: Option<Waiting>,
    /// The recovery question, waiting for an open prompt to close.
    pub(crate) offer: Option<String>,
    /// The connection form, kept while a prompt of it is up.
    pub(crate) form: Option<crate::database::Form>,
    /// The last popup request asked.
    popup_seq: u64,
}

impl WindowState {
    pub(crate) fn new(id: WindowId, view: ViewId) -> Self {
        Self {
            id,
            layout: Layout::new(view),
            focused: view,
            mode: Mode::Normal,
            pending: Pending::default(),
            message: None,
            prompt: None,
            picker: None,
            picker_height: 0,
            docks: Docks::default(),
            panels: PanelKind::ALL
                .into_iter()
                .zip(0..)
                .map(|(kind, n)| (PanelId(n), Panel::new(PanelId(n), kind)))
                .collect(),
            panel_focus: None,
            popups: Popups::default(),
            preview: None,
            pending_jump: None,
            drag: None,
            dashboard: None,
            hits: None,
            hits_on: false,
            wanted: None,
            waiting: None,
            offer: None,
            form: None,
            popup_seq: 0,
        }
    }

    pub(crate) const fn next_popup_seq(&mut self) -> u64 {
        self.popup_seq += 1;
        self.popup_seq
    }
}

impl Editor {
    /// The window commands and keys act in.
    #[must_use]
    pub const fn active_window(&self) -> WindowId {
        self.window.id
    }

    /// The ids whose `Request::ListFiles` the picker still wants.
    #[must_use]
    pub fn listing_ids(&self) -> Vec<PickerId> {
        self.window
            .picker
            .as_ref()
            .map(Picker::id)
            .into_iter()
            .collect()
    }

    /// The id of the open picker.
    #[must_use]
    pub fn overlay_id(&self) -> Option<PickerId> {
        self.window.picker.as_ref().map(crate::picker::Picker::id)
    }

    /// The window whose layout holds the view.
    #[must_use]
    pub fn window_of_view(&self, view: ViewId) -> Option<WindowId> {
        self.window.layout.contains(view).then_some(self.window.id)
    }

    /// The window whose picker has the id.
    #[must_use]
    pub fn window_of_picker(&self, picker: PickerId) -> Option<WindowId> {
        (self.window.picker.as_ref().map(Picker::id) == Some(picker)).then_some(self.window.id)
    }

    pub(crate) fn all_windows(&self) -> impl Iterator<Item = &WindowState> {
        std::iter::once(&self.window)
    }

    pub(crate) fn all_windows_mut(&mut self) -> impl Iterator<Item = &mut WindowState> {
        std::iter::once(&mut self.window)
    }

    /// Runs `f` when `id` is the window; `None` for an unknown window.
    pub(crate) fn in_window<R>(
        &mut self,
        id: WindowId,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        (id == self.window.id).then(|| f(self))
    }

    /// How many views the window holds.
    pub(crate) fn window_view_count(&self) -> usize {
        self.window.layout.leaves().len()
    }

    /// Closes the focused view while the window has others; false on the
    /// last view, which quitting closes.
    ///
    /// # Errors
    ///
    /// As `close_view`.
    pub(crate) fn close_focused_view(&mut self) -> Result<bool, EditorError> {
        if self.window_view_count() > 1 {
            self.close_view(self.window.focused)?;
            return Ok(true);
        }
        Ok(false)
    }
}

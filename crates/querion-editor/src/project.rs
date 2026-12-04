//! Leaving the project for another one in the same run.

use querion_core::Rope;

use crate::dock::DockSide;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::request::Request;
use crate::view::{View, ViewId};
use crate::window::WindowState;

impl Editor {
    /// Closes every document, every window but the active one and, in
    /// that one, every view, popup, picker, panel and the explorer; the
    /// marks, jump lists, locations, a pending restore and the asks
    /// waiting for answers go too. The active window keeps its id and
    /// shows one empty scratch. History, registers, settings, the theme,
    /// the recent projects and the explorer's place per root stay, and so
    /// does every id counter, so a late answer for what was closed
    /// matches nothing.
    pub fn leave_project(&mut self) {
        self.leave_databases();
        let documents: Vec<DocumentId> = self.documents.keys().copied().collect();
        for id in documents {
            self.remove_document(id);
        }
        for window in std::mem::take(&mut self.parked).into_keys() {
            self.requests.push(Request::CloseWindow { window });
        }
        self.views.clear();
        self.marks = crate::jump::Marks::default();
        self.locations.places.clear();
        self.locations.current = None;
        self.locations.touched();
        self.restoring = crate::session::Restoring::default();
        self.asks.leave();
        self.file_ops.leave();
        self.pickers.leave();
        self.git_status.leave();
        self.commit_files.leave();
        self.git_commit.leave();
        self.git_reword.leave();
        self.git_sync.leave();
        self.git_branch.leave();
        self.git_conflict = crate::git_conflict::ConflictState::default();
        self.explorer_taken = None;
        self.problem_cache.clear();
        self.forget_view_caches();
        let document = self.open_document(Rope::new(), None);
        let view = ViewId(self.next_view);
        self.next_view += 1;
        self.views.insert(view, View::new(document));
        let id = self.window.id;
        let mut window = WindowState::new(id, view);
        window.explorer_state = std::mem::take(&mut self.window.explorer_state);
        window.popups.settings = self.window.popups.settings;
        for side in DockSide::ALL {
            window.docks.resize(side, self.panel_settings.size(side));
        }
        self.window = window;
        self.typing = id;
        self.place_panels();
        self.stamp_focus();
        self.diagnostics_serial += 1;
    }
}

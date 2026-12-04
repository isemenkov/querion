//! The start dashboard: a menu of commands and the recent projects,
//! drawn over the panes without being a document.

use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_config::{Key, KeyCode, Modifiers};
use querion_core::Rope;
use querion_git::{Head, Repo};

use crate::command::Invocation;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::layout::Layout;
use crate::mode::Mode;
use crate::picker::Run;
use crate::projects::ProjectAt;
use crate::request::{ProjectOpen, Request};
use crate::typed;
use crate::view::ViewId;

/// Recent projects the dashboard lists at most, keyed `1` to `9`.
pub const DASHBOARD_PROJECTS: usize = 9;

/// The project Querion has open, as the dashboard names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentProject {
    /// The root as the project rows show it.
    pub label: String,
    /// `HEAD` of the root's repository once read; `None` before that and
    /// outside a repository.
    pub head: Option<Head>,
}

/// The newest `HEAD` read of the project root's repository.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProjectHead {
    /// The number of the last read asked for.
    seq: u64,
    /// The root `repo` and `head` were read for.
    root: PathBuf,
    repo: Option<Repo>,
    head: Option<Head>,
}

/// What choosing a dashboard row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DashboardAction {
    Run(Run),
    /// Goes to the project, as the project picker does.
    Project(ProjectAt),
    /// Closes the dashboard on an empty scratch document.
    NewFile,
}

/// One row: the key that chooses it on the dashboard, its label, the
/// keys that run it elsewhere (empty when none) and what it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardRow {
    pub key: char,
    pub label: String,
    pub keys: String,
    pub action: DashboardAction,
}

/// The menu rows, then the project rows, one of them selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dashboard {
    rows: Vec<DashboardRow>,
    menu: usize,
    selected: usize,
}

/// What a key does to the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Moved,
    Run(usize),
    /// Opens the project of row `n` in a new window.
    NewWindow(usize),
    Close,
    /// Not a dashboard key: the keymap gets it.
    Pass,
}

impl Dashboard {
    #[must_use]
    pub fn new(menu: Vec<DashboardRow>, projects: Vec<DashboardRow>) -> Self {
        let count = menu.len();
        let mut rows = menu;
        rows.extend(projects);
        Self {
            rows,
            menu: count,
            selected: 0,
        }
    }

    #[must_use]
    pub fn rows(&self) -> &[DashboardRow] {
        &self.rows
    }

    #[must_use]
    pub fn menu(&self) -> &[DashboardRow] {
        &self.rows[..self.menu]
    }

    #[must_use]
    pub fn projects(&self) -> &[DashboardRow] {
        &self.rows[self.menu..]
    }

    /// The selected row's index in `rows`.
    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }

    /// Selects row `n`; false when it is already selected or there is no
    /// such row.
    pub(crate) fn select(&mut self, n: usize) -> bool {
        if n >= self.rows.len() || n == self.selected {
            return false;
        }
        self.selected = n;
        true
    }

    fn step(&mut self, forward: bool) {
        let len = self.rows.len();
        if len == 0 {
            return;
        }
        self.selected = if forward {
            (self.selected + 1) % len
        } else {
            (self.selected + len - 1) % len
        };
    }

    /// `j` / `down` / `tab` / `C-n` and `k` / `up` / `S-tab` / `C-p` move
    /// the selection, wrapping; `ret` runs it; a row's own key runs that
    /// row; `C-o` opens the selected project in a new window and does
    /// nothing on a menu row; `esc` closes. Any other key passes.
    pub(crate) fn key(&mut self, key: Key) -> Step {
        let plain = key.mods == Modifiers::NONE;
        let shift = key.mods == Modifiers::SHIFT;
        let ctrl = key.mods == Modifiers::CTRL;
        match key.code {
            KeyCode::Char('n') if ctrl => self.step(true),
            KeyCode::Char('p') if ctrl => self.step(false),
            KeyCode::Char('o') if ctrl => {
                let project = (self.menu..self.rows.len()).contains(&self.selected);
                return if project {
                    Step::NewWindow(self.selected)
                } else {
                    Step::Moved
                };
            }
            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') if plain => self.step(true),
            KeyCode::Up | KeyCode::Char('k') if plain => self.step(false),
            KeyCode::Tab if shift => self.step(false),
            KeyCode::Enter if plain => {
                return if self.rows.is_empty() {
                    Step::Moved
                } else {
                    Step::Run(self.selected)
                };
            }
            KeyCode::Esc if plain => return Step::Close,
            KeyCode::Char(c) if plain => {
                return self
                    .rows
                    .iter()
                    .position(|row| row.key == c)
                    .map_or(Step::Pass, Step::Run);
            }
            _ => return Step::Pass,
        }
        Step::Moved
    }
}

/// What the panes under the dashboard look like; when it changes the
/// dashboard closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Under {
    view: ViewId,
    document: DocumentId,
    version: u64,
    layout: Layout,
    mode: Mode,
}

/// The dashboard shown and the panes it was shown over.
#[derive(Debug, Clone)]
pub(crate) struct Shown {
    dashboard: Dashboard,
    under: Under,
}

/// The menu: its key, label and command.
const MENU: [(char, &str, Menu); 6] = [
    ('f', "Find file", Menu::Registered("file_picker")),
    ('e', "File explorer", Menu::Registered("file_explorer")),
    ('o', "Recent projects", Menu::Registered("project_picker")),
    ('p', "Command palette", Menu::Registered("command_palette")),
    ('n', "New file", Menu::NewFile),
    ('q', "Quit", Menu::Typed("quit-all")),
];

#[derive(Debug, Clone, Copy)]
enum Menu {
    Registered(&'static str),
    Typed(&'static str),
    NewFile,
}

impl Editor {
    /// The dashboard drawn over the panes, if shown.
    #[must_use]
    pub fn dashboard(&self) -> Option<&Dashboard> {
        self.window.dashboard.as_ref().map(|shown| &shown.dashboard)
    }

    /// Shows the dashboard over the panes in normal mode: the menu with
    /// the normal-mode keys of each command (a `:` command's shortest
    /// name), then up to
    /// `DASHBOARD_PROJECTS` recent projects as the project picker lists
    /// them. It stays until `esc`, or until a key or a landed request
    /// changes the focused view, its document or that document's
    /// version, the layout or the mode. With a project open it asks for
    /// the project's `HEAD`.
    pub fn show_dashboard(&mut self) {
        if self.window.mode != Mode::Normal {
            self.set_mode(Mode::Normal);
        }
        self.close_popups();
        let menu = MENU
            .iter()
            .map(|&(key, label, item)| {
                let (keys, action) = match item {
                    Menu::Registered(name) => (
                        self.bound_keys(name),
                        DashboardAction::Run(Run::Registered(name)),
                    ),
                    Menu::Typed(name) => (
                        typed_keys(name),
                        DashboardAction::Run(Run::Typed {
                            name,
                            needs_argument: false,
                        }),
                    ),
                    Menu::NewFile => (String::new(), DashboardAction::NewFile),
                };
                DashboardRow {
                    key,
                    label: label.to_owned(),
                    keys,
                    action,
                }
            })
            .collect();
        let projects = self
            .shown_projects()
            .into_iter()
            .take(DASHBOARD_PROJECTS)
            .zip('1'..='9')
            .map(|(at, key)| DashboardRow {
                key,
                label: self.project_label(&at),
                keys: String::new(),
                action: DashboardAction::Project(at),
            })
            .collect();
        self.window.dashboard = Some(Shown {
            dashboard: Dashboard::new(menu, projects),
            under: self.under(),
        });
        self.read_project_head();
    }

    /// The open project: `None` when the root is empty, `/` or the home
    /// directory, as for recording a project.
    #[must_use]
    pub fn current_project(&self) -> Option<CurrentProject> {
        let root = &self.project_root;
        let open = !root.as_os_str().is_empty()
            && root != Path::new("/")
            && self.home.as_ref().is_none_or(|home| root != home);
        if !open {
            return None;
        }
        let read = &self.project_head;
        Some(CurrentProject {
            label: self.root_label(root),
            head: (read.root == *root).then(|| read.head.clone()).flatten(),
        })
    }

    /// Reads the project's `HEAD` again while a window shows the
    /// dashboard.
    pub fn refresh_project_head(&mut self) {
        if self.any_dashboard() {
            self.read_project_head();
        }
    }

    fn any_dashboard(&self) -> bool {
        self.window.dashboard.is_some()
            || self
                .parked
                .values()
                .any(|window| window.dashboard.is_some())
    }

    /// Queues one read of the project's `HEAD`, in place of one queued
    /// before.
    fn read_project_head(&mut self) {
        if self.current_project().is_none() {
            return;
        }
        self.requests
            .retain(|request| !matches!(request, Request::ProjectHead { .. }));
        self.project_head.seq += 1;
        self.requests.push(Request::ProjectHead {
            seq: self.project_head.seq,
            root: self.project_root.clone(),
        });
    }

    /// The answer to `Request::ProjectHead`: the repository holding
    /// `root` and its `HEAD`, `None` outside one or when it could not be
    /// read. Dropped unless it is the newest read and `root` is still the
    /// project root; true when taken.
    pub fn set_project_head(
        &mut self,
        seq: u64,
        root: &Path,
        read: Option<(Repo, Option<Head>)>,
    ) -> bool {
        if seq != self.project_head.seq || root != self.project_root {
            return false;
        }
        let (repo, head) = read.map_or((None, None), |(repo, head)| (Some(repo), head));
        self.project_head.root = root.to_path_buf();
        self.project_head.repo = repo;
        self.project_head.head = head;
        true
    }

    /// The project's repository while a window shows the dashboard, to
    /// watch for `HEAD` moves.
    #[must_use]
    pub fn project_repo(&self) -> Option<&Repo> {
        let read = &self.project_head;
        if !self.any_dashboard() || read.root != self.project_root {
            return None;
        }
        read.repo.as_ref()
    }

    pub fn close_dashboard(&mut self) {
        self.window.dashboard = None;
    }

    /// Closes the dashboard when the panes under it changed since it was
    /// shown; `key` does this itself, the binary after it lands a
    /// request's result.
    pub fn settle_dashboard(&mut self) {
        if self
            .window
            .dashboard
            .as_ref()
            .is_some_and(|shown| shown.under != self.under())
        {
            self.window.dashboard = None;
        }
    }

    /// The pointer is over dashboard row `n`: it is selected. True when
    /// that changed the selection.
    pub fn hover_dashboard(&mut self, n: usize) -> bool {
        self.window
            .dashboard
            .as_mut()
            .is_some_and(|shown| shown.dashboard.select(n))
    }

    /// A click on dashboard row `n` selects and runs it; a project row
    /// opens `how` asked.
    ///
    /// # Errors
    ///
    /// As the row's command.
    pub fn click_dashboard(
        &mut self,
        n: usize,
        how: ProjectOpen,
        now: Instant,
    ) -> Result<bool, EditorError> {
        if self
            .dashboard()
            .is_none_or(|dashboard| n >= dashboard.rows().len())
        {
            return Ok(false);
        }
        self.hover_dashboard(n);
        self.run_dashboard_row(n, how, now)?;
        self.settle_dashboard();
        Ok(true)
    }

    /// The dashboard's answer to a key, when it is shown and nothing is
    /// pending; `None` passes the key on.
    pub(crate) fn dashboard_key(
        &mut self,
        key: Key,
        now: Instant,
    ) -> Option<Result<(), EditorError>> {
        if !self.pending().is_empty() {
            return None;
        }
        let shown = self.window.dashboard.as_mut()?;
        match shown.dashboard.key(key) {
            Step::Moved => Some(Ok(())),
            Step::Close => {
                self.window.dashboard = None;
                Some(Ok(()))
            }
            Step::Run(n) => Some(self.run_dashboard_row(n, ProjectOpen::Switch, now)),
            Step::NewWindow(n) => Some(self.run_dashboard_row(n, ProjectOpen::NewWindow, now)),
            Step::Pass => None,
        }
    }

    fn run_dashboard_row(
        &mut self,
        n: usize,
        how: ProjectOpen,
        now: Instant,
    ) -> Result<(), EditorError> {
        let Some(row) = self.dashboard().and_then(|d| d.rows().get(n)).cloned() else {
            return Ok(());
        };
        match row.action {
            DashboardAction::Run(run) => self.run_entry(run, Invocation::new(now)),
            DashboardAction::Project(project) => {
                self.requests.push(Request::OpenProject { project, how });
                Ok(())
            }
            DashboardAction::NewFile => {
                self.window.dashboard = None;
                let doc = self.focused_document();
                let blank = doc.path().is_none() && doc.text().len_chars() == 0;
                if !blank {
                    let id = self.open_document(Rope::new(), None);
                    self.show_document(id)?;
                }
                Ok(())
            }
        }
    }

    fn under(&self) -> Under {
        let view = self.focused_view();
        Under {
            view: self.window.focused,
            document: view.document(),
            version: self.focused_document().version(),
            layout: self.window.layout.clone(),
            mode: self.window.mode,
        }
    }

    /// The normal-mode keys bound to `name` with the fewest keys, the
    /// first of those in key order; empty when unbound.
    fn bound_keys(&self, name: &str) -> String {
        self.keymap()
            .bindings(Mode::Normal)
            .filter(|&(_, bound)| bound == name)
            .min_by_key(|(keys, _)| keys.keys().len())
            .map_or_default(|(keys, _)| keys.to_string())
    }
}

/// `:` and the `:` command's shortest name.
fn typed_keys(name: &str) -> String {
    let shortest = typed::find(name)
        .and_then(|command| command.aliases.iter().min_by_key(|alias| alias.len()))
        .copied()
        .filter(|alias| alias.len() < name.len())
        .unwrap_or(name);
    format!(":{shortest}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> Key {
        let sequence =
            querion_config::KeySequence::parse(text).unwrap_or_else(|err| panic!("{err}"));
        sequence.keys()[0]
    }

    fn row(key: char, action: DashboardAction) -> DashboardRow {
        DashboardRow {
            key,
            label: key.to_string(),
            keys: String::new(),
            action,
        }
    }

    fn dashboard() -> Dashboard {
        Dashboard::new(
            vec![
                row('f', DashboardAction::Run(Run::Registered("file_picker"))),
                row('n', DashboardAction::NewFile),
            ],
            ['1', '2', '3']
                .into_iter()
                .map(|n| {
                    row(
                        n,
                        DashboardAction::Project(ProjectAt::local(PathBuf::from(format!("/p{n}")))),
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn rows_are_the_menu_then_the_projects() {
        let dashboard = dashboard();
        assert_eq!(dashboard.rows().len(), 5);
        assert_eq!(dashboard.menu().len(), 2);
        assert_eq!(
            dashboard.projects()[2].action,
            DashboardAction::Project(ProjectAt::local(PathBuf::from("/p3")))
        );
        assert_eq!(dashboard.selected(), 0);
    }

    #[test]
    fn moves_wrap_both_ways() {
        let mut dashboard = dashboard();
        assert_eq!(dashboard.key(key("k")), Step::Moved);
        assert_eq!(dashboard.selected(), 4);
        assert_eq!(dashboard.key(key("j")), Step::Moved);
        assert_eq!(dashboard.selected(), 0);
        dashboard.key(key("tab"));
        dashboard.key(key("down"));
        assert_eq!(dashboard.selected(), 2);
        dashboard.key(key("S-tab"));
        assert_eq!(dashboard.selected(), 1);
        dashboard.key(key("up"));
        dashboard.key(key("up"));
        assert_eq!(dashboard.selected(), 4);
    }

    #[test]
    fn row_keys_and_enter_run_and_esc_closes() {
        let mut dashboard = dashboard();
        assert_eq!(dashboard.key(key("n")), Step::Run(1));
        assert_eq!(dashboard.key(key("2")), Step::Run(3));
        dashboard.key(key("j"));
        assert_eq!(dashboard.key(key("ret")), Step::Run(1));
        assert_eq!(dashboard.key(key("esc")), Step::Close);
    }

    #[test]
    fn c_o_opens_a_selected_project_in_a_new_window() {
        let mut dashboard = dashboard();
        assert_eq!(dashboard.key(key("C-o")), Step::Moved);
        dashboard.key(key("k"));
        assert_eq!(dashboard.key(key("C-o")), Step::NewWindow(4));
        dashboard.key(key("j"));
        dashboard.key(key("j"));
        assert_eq!(dashboard.key(key("C-o")), Step::Moved);
        assert_eq!(dashboard.selected(), 1);
    }

    #[test]
    fn other_keys_pass() {
        let mut dashboard = dashboard();
        for other in [
            "x", ":", "4", "space", "C-j", "C-k", "C-up", "A-f", "J", "C-ret", "C-esc", "S-esc",
        ] {
            assert_eq!(dashboard.key(key(other)), Step::Pass, "{other}");
        }
        assert_eq!(dashboard.selected(), 0);
    }

    #[test]
    fn selecting_a_row() {
        let mut dashboard = dashboard();
        assert!(dashboard.select(3));
        assert!(!dashboard.select(3));
        assert!(!dashboard.select(5));
        assert_eq!(dashboard.selected(), 3);
        let mut empty = Dashboard::new(Vec::new(), Vec::new());
        assert_eq!(empty.key(key("j")), Step::Moved);
        assert_eq!(empty.key(key("ret")), Step::Moved);
        assert_eq!(empty.selected(), 0);
    }

    #[test]
    fn typed_commands_show_their_shortest_name() {
        assert_eq!(typed_keys("quit"), ":q");
        assert_eq!(typed_keys("quit-all"), ":qa");
        assert_eq!(typed_keys("log"), ":log");
        assert_eq!(typed_keys("no-such"), ":no-such");
    }
}

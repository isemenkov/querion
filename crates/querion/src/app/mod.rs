use std::ffi::OsStr;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use log::{LevelFilter, debug, info, warn};
use querion_config::{Config, Databases, Languages};
use querion_core::ChangeSet;
use querion_editor::{DockSide, DocumentId, Editor, Keymap, Place, Request, Workspace};
use querion_render::{Gpu, Image, TextSystem};
use querion_ui::{
    Compositor, DashboardBox, DockPane, Minibuffer, Panes, Picker as PickerBox, Popup,
    TabBar as TabBarBox, Theme,
};
use wayland_client::Connection;
use wgpu::PresentMode;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, Ime, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
use winit::window::{ActivationToken, WindowId};

use crate::activity::{self, ActivityEvent, Group, Loader};
use crate::blink::Blink;
use crate::clipboard::{Clipboard, ClipboardEvent};
use crate::config_files::{Read, Settings};
use crate::config_watch::ConfigKey;
use crate::database::{Database, DatabaseDone};
use crate::disk::{Checked, Disk, SaveDone};
use crate::file::{self as file_io, Loaded, SaveError};
use crate::find::{FindDone, FindJob, Latest};
use crate::groups::Groups;
use crate::logo::Logo;
use crate::mouse::{self, Pointer};
use crate::parse::{ParseDone, Parses};
use crate::recovery::{Recovered, Recovery, Restored, Shared, WriteDone};
use crate::session::{self, Saver, SessionWrite};
use crate::walk::{Listed, RankDone, RankJob};
use crate::watch::Changed;
use crate::workers::{WakeFn, Workers};

mod config;
mod databases;
mod draw;
mod input;
mod jobs;
mod recover;
mod windows;

use config::{ConfigState, apply_settings, measure, options, text_settings, theme};
use draw::Saves;
use input::{ImeState, InputState, PasteWait};
use jobs::Listings;
use querion_render::convert;
use recover::RecoveryState;
use windows::Running;

const TAB_WIDTH: u16 = 4;

const WORKER_THREADS: usize = 2;

/// How long one step of a spinner shows.
const SPIN_STEP: Duration = Duration::from_millis(100);

/// How long quitting waits for the database helper to exit before the
/// children's process groups are killed.
const HELPER_EXIT_WAIT: Duration = Duration::from_secs(1);

pub(crate) fn run(
    started: Instant,
    forced: Option<PresentMode>,
    config_files: ConfigFiles,
    editor: Editor,
    keymap: Keymap,
    file: Option<PathBuf>,
    state: StateFiles,
) -> Result<(), String> {
    let StateFiles {
        log,
        recovery: shared,
        groups,
        session,
        workspace,
        activation,
        instance,
    } = state;
    let event_loop = EventLoop::<Wake>::with_user_event()
        .build()
        .map_err(|e| format!("cannot connect to the Wayland display: {e}"))?;
    let proxy = event_loop.create_proxy();
    let wake: WakeFn = Arc::new(move || {
        // Closed only once the event loop has exited, when no result is wanted.
        proxy.send_event(Wake).ok();
    });
    let workers = Workers::new(WORKER_THREADS, wake)?;
    if let Some(listening) = &instance {
        let spawner = workers.spawner();
        listening.deliver(move |joined| spawner.deliver(Outcome::Joined(joined)));
    }
    let clipboard = connect_clipboard(&workers);
    let mut editor = editor;
    editor.set_clipboard_available(clipboard.available());
    let config_state = ConfigState::new(config_files);
    let settings = &config_state.settings;
    let config = &settings.config;
    apply_settings(&mut editor, config);
    load_fonts(&workers, config)?;
    let opening = file.is_some();
    let theme = theme(&config.colors, &settings.syntax);
    let (editor, mut compositor) = start_editor(editor, keymap, theme, file, workspace);
    compositor.set_options(options(config));
    let loader = {
        let spawner = workers.spawner();
        Loader::new(Arc::new(move |event| {
            spawner.deliver(Outcome::Activity(event));
        }))
    };
    let mut app = App {
        started,
        forced,
        workers,
        text: None,
        gpu: None,
        running: None,
        blink: Blink::new(Instant::now()),
        editor,
        compositor,
        input: InputState {
            modifiers: ModifiersState::empty(),
            pointer: Pointer::default(),
            pointer_on: config.mouse.enabled,
            scroll_lines: config.mouse.scroll_lines,
            ime: ImeState::default(),
            key_at: None,
        },
        fatal: None,
        disk: Disk::default(),
        log,
        quitting: None,
        clipboard,
        paste: PasteWait::default(),
        recovery: RecoveryState {
            files: Recovery::new(shared.clone()),
            found: Vec::new(),
            held_offer: None,
        },
        opening,
        finder: Latest::default(),
        ranker: Latest::default(),
        listings: Listings::default(),
        parses: Parses::default(),
        database: Database::new(groups.clone()),
        groups,
        saver: Saver::new(session),
        quit_write: None,
        activation,
        _instance: instance,
        logo: Logo::default(),
        config: config_state,
        restoring: loader.group(activity::restored),
        loader,
        saves: Saves::default(),
        spin: None,
    };
    app.share_loader();
    app.watch_config();
    app.requests();
    app.scan_recovery(false);
    let ran = event_loop
        .run_app(&mut app)
        .map_err(|e| format!("the event loop failed: {e}"));
    finish(app, ran, shared)
}

/// Loads the fonts on a thread of their own.
fn load_fonts(workers: &Workers<Outcome>, config: &Config) -> Result<(), String> {
    let text = text_settings(config);
    workers.blocking(
        move || Outcome::Fonts(Ok(Box::new(TextSystem::new(text)))),
        |message| Outcome::Fonts(Err(message)),
    )
}

/// Stops the servers once the event loop is gone, writes the session
/// taken at quit and ends the recovery session.
fn finish(
    mut app: App,
    ran: Result<(), String>,
    shared: Option<Arc<Shared>>,
) -> Result<(), String> {
    app.stop_helpers();
    let saving = app.disk.busy();
    let fatal = app.fatal.take();
    let quit_write = app.quit_write.take();
    drop(app);
    ran?;
    if let Some(message) = fatal {
        return Err(message);
    }
    if let Some(job) = quit_write
        && let Err(err) = job.run()
    {
        warn!("cannot save the session: {err}");
    }
    if let Some(shared) = shared {
        end_session(&shared, saving);
    }
    Ok(())
}

/// The config dir, the `QUERION_LOG` level, which wins over `log-level`,
/// and the settings loaded at start.
#[derive(Debug)]
pub(crate) struct ConfigFiles {
    pub(crate) dir: Option<PathBuf>,
    pub(crate) env_level: Option<LevelFilter>,
    pub(crate) settings: Settings,
    /// The languages as the files give them, before experiments add to
    /// them.
    pub(crate) languages: Languages,
}

/// Where the log goes, the recovery session and the session files, all
/// in the state dir, the workspace read to restore, the children's
/// process groups the panic hook kills, and the activation
/// token the window takes the focus with.
#[derive(Debug)]
pub(crate) struct StateFiles {
    pub(crate) log: Option<PathBuf>,
    pub(crate) recovery: Option<Arc<Shared>>,
    pub(crate) groups: Groups,
    pub(crate) session: Option<session::Files>,
    pub(crate) workspace: Option<Workspace>,
    pub(crate) activation: Option<ActivationToken>,
    /// The socket later starts hand their files to.
    pub(crate) instance: Option<crate::instance::Listening>,
}

/// A quit removes the session's recovery files, unless a save was cut
/// short: then they stay, brought up to date, for the next start.
fn end_session(shared: &Shared, saving: bool) {
    if !saving {
        shared.quit();
        return;
    }
    match shared.keep() {
        Ok(kept) => info!("a save was still running, {kept} documents kept for recovery"),
        Err(err) => warn!("cannot write recovery files: {err}"),
    }
}

/// The system clipboard on a Wayland connection of its own; without one
/// `+` and `*` stay inside Querion.
fn connect_clipboard(workers: &Workers<Outcome>) -> Clipboard {
    let connected = Connection::connect_to_env()
        .map_err(|e| format!("cannot connect to the Wayland display: {e}"))
        .and_then(|conn| Clipboard::connect(conn, Arc::new(workers.spawner())));
    match connected {
        Ok(clipboard) => clipboard,
        Err(message) => {
            warn!("{message}, the system clipboard is not available");
            Clipboard::unavailable()
        }
    }
}

/// `None` when unset or empty.
pub(crate) fn parse_present_mode(value: Option<&OsStr>) -> Result<Option<PresentMode>, String> {
    match value {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(value) => match value.to_str().map(str::to_ascii_lowercase).as_deref() {
            Some("mailbox") => Ok(Some(PresentMode::Mailbox)),
            Some("fifo") => Ok(Some(PresentMode::Fifo)),
            _ => Err(value.to_string_lossy().into_owned()),
        },
    }
}

/// The tab bar over the views shown by the panes, each with its status
/// line, the docks beside and under them, above the minibuffer, with the
/// dashboard over the panes and the popups and the picker over them. With a file it keeps the empty
/// scratch and queues the file's opening, which replaces it; else with a
/// workspace it restores it; else, and when every restored file fails,
/// it shows the dashboard over the empty scratch.
fn start_editor(
    mut editor: Editor,
    keymap: Keymap,
    theme: Theme,
    file: Option<PathBuf>,
    workspace: Option<Workspace>,
) -> (Editor, Compositor) {
    editor.set_keymap(keymap);
    let started = match (file, workspace) {
        (Some(path), _) => {
            editor.request(Request::Open {
                path,
                place: Place::Focused,
            });
            true
        }
        (None, Some(workspace)) => {
            editor.restore_session(workspace);
            editor.is_restoring()
        }
        (None, None) => false,
    };
    if !started {
        editor.show_dashboard();
    }
    (editor, new_compositor(theme))
}

/// A compositor with every component of a window.
fn new_compositor(theme: Theme) -> Compositor {
    let mut compositor = Compositor::new(theme);
    compositor.push(Box::new(TabBarBox::new()));
    compositor.push(Box::new(Panes::new()));
    compositor.push(Box::new(DockPane::new(DockSide::Left)));
    compositor.push(Box::new(DockPane::new(DockSide::Right)));
    compositor.push(Box::new(DockPane::new(DockSide::Bottom)));
    compositor.push(Box::new(DashboardBox::new()));
    compositor.push(Box::new(Minibuffer::new()));
    compositor.push(Box::new(Popup::new()));
    compositor.push(Box::new(PickerBox::new()));
    compositor
}

fn failure(message: String) -> Result<file_io::Stamp, SaveError> {
    Err(SaveError::Io(io::Error::other(message)))
}

/// The OS window's title.
const TITLE: &str = "Querion";

/// Wakes the event loop to take worker results.
#[derive(Debug, Clone, Copy)]
struct Wake;

/// A finished worker job.
#[derive(Debug)]
enum Outcome {
    Fonts(Result<Box<TextSystem>, String>),
    Opened {
        path: PathBuf,
        place: Place,
        result: io::Result<Loaded>,
    },
    Saved(SaveDone),
    Checked(Vec<Checked>),
    Clipboard(ClipboardEvent),
    RecoveryWritten(WriteDone),
    /// Documents crashed sessions left; `manual` for `:recover`.
    Scanned {
        manual: bool,
        found: Vec<Recovered>,
    },
    Restored(Restored),
    Found(FindDone),
    /// A directory's entries for path completion, for `seq`.
    PathListed {
        seq: u64,
        entries: Vec<querion_editor::DirEntry>,
    },
    Listed(Listed),
    Ranked(RankDone),
    Parsed(ParseDone),
    Database(DatabaseDone),
    /// The path of `databases.toml`, or why it cannot be made.
    DatabasesMade(Result<PathBuf, String>),
    /// Change `id` written into `databases.toml` and the file read again
    /// with the problems found, or why not; `done` is said once applied.
    DatabasesEdited {
        id: u64,
        read: Result<(Databases, Vec<String>), String>,
        done: String,
    },
    /// A console file made, or why not.
    ConsoleMade(Result<PathBuf, String>),
    /// Where an export goes and whether a file is there, for check `id`.
    ExportPath {
        id: u64,
        checked: Result<(PathBuf, bool), String>,
    },
    /// A `.env` file read for the connection form `id`, or why not.
    EnvRead {
        id: u64,
        read: Result<querion_editor::Answer, String>,
    },
    SessionWritten(Result<(), String>),
    Logo(Result<Image, String>),
    /// The logo resized to a width and height in physical pixels.
    LogoResized((u32, u32), Result<Image, String>),
    /// A later start handed over its files.
    Joined(crate::instance::Joined),
    /// The config files read again; `asked` by a command.
    ConfigRead {
        asked: bool,
        read: Result<Box<Read>, String>,
    },
    /// The theme `:theme` asked for, as its `seq`-th switch.
    ThemeRead {
        seq: u64,
        name: String,
        result: Result<querion_config::Theme, Vec<String>>,
    },
    ConfigWatched(Changed<ConfigKey>),
    /// Work that shows started, went on or ended.
    Activity(ActivityEvent),
    /// A document's text formatted for request `seq`, as the change to
    /// make, or why not.
    Formatted {
        document: DocumentId,
        seq: u64,
        result: Result<ChangeSet, String>,
    },
    /// The ssh config's hosts, read for the prompt of read `seq`.
    SshHosts {
        seq: u64,
        hosts: Vec<String>,
    },
}

impl From<DatabaseDone> for Outcome {
    fn from(done: DatabaseDone) -> Self {
        Self::Database(done)
    }
}

impl From<ClipboardEvent> for Outcome {
    fn from(event: ClipboardEvent) -> Self {
        Self::Clipboard(event)
    }
}

#[derive(Debug)]
struct App {
    started: Instant,
    forced: Option<PresentMode>,
    workers: Workers<Outcome>,
    text: Option<TextSystem>,
    /// The device the window draws with.
    gpu: Option<Gpu>,
    /// The OS window, once open.
    running: Option<Running>,
    blink: Blink,
    editor: Editor,
    compositor: Compositor,
    input: InputState,
    fatal: Option<String>,
    disk: Disk,
    log: Option<PathBuf>,
    /// A quit asked for and waiting for saves; true when forced.
    quitting: Option<bool>,
    clipboard: Clipboard,
    paste: PasteWait,
    recovery: RecoveryState,
    /// The file named on the command line is still being read.
    opening: bool,
    finder: Latest<FindJob>,
    ranker: Latest<RankJob>,
    /// The running file listing's picker and its stop flag.
    listings: Listings,
    parses: Parses,
    database: Database,
    /// The children's process groups, killed at quit.
    groups: Groups,
    saver: Saver,
    /// The session write taken at quit, run once the event loop is gone.
    quit_write: Option<SessionWrite>,
    /// Given to the window when it opens.
    activation: Option<ActivationToken>,
    /// Answers the starts that join this Querion; dropped, its socket goes.
    _instance: Option<crate::instance::Listening>,
    logo: Logo,
    config: ConfigState,
    loader: Loader,
    /// The files of a restored session, shown as one activity.
    restoring: Group,
    saves: Saves,
    /// When the shown spinners move on.
    spin: Option<Instant>,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, message: String) {
        self.fatal.get_or_insert(message);
        self.running = None;
        event_loop.exit();
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() || self.fatal.is_some() {
            return;
        }
        self.open_window(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, Wake: Wake) {
        for outcome in self.workers.take() {
            self.finished(event_loop, outcome);
        }
        self.requests();
        if self.editor.dashboard().is_some() {
            self.editor.settle_dashboard();
            if self.editor.dashboard().is_none() {
                self.redraw_soon();
            }
        }
        self.recovery
            .files
            .sync(&self.editor, Instant::now(), false);
        self.settle(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if !self.is_window(window_id) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                info!("window close requested");
                self.close_requested(event_loop);
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            WindowEvent::Resized(size) => {
                if let (Some(running), Some(gpu)) = (&mut self.running, &self.gpu) {
                    running.surface.resize(gpu, (size.width, size.height));
                    running.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                debug!("scale factor {scale_factor}");
                if let (Some(running), Some(gpu)) = (&mut self.running, &self.gpu) {
                    let scale = convert::f32_from_f64(scale_factor);
                    running.scale = scale;
                    let size = running.window.inner_size();
                    running.surface.resize(gpu, (size.width, size.height));
                    running.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.input.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(running) = &self.running {
                    let at = mouse::logical(position, running.scale);
                    self.pointer_moved(at, Instant::now());
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.input.pointer.held.is_none() {
                    self.input.pointer.at = None;
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.pointer_button(button, state, Instant::now());
            }
            WindowEvent::MouseWheel { delta, .. } => self.pointer_wheel(delta, Instant::now()),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let now = Instant::now();
                self.key(&event, now);
                self.after_input(now);
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                let now = Instant::now();
                if let Err(error) = self.editor.insert_text(&text, now) {
                    warn!("input method: {error}");
                    self.editor.set_message(error.to_string());
                }
                self.after_input(now);
            }
            WindowEvent::Occluded(occluded) => debug!("window occluded {occluded}"),
            WindowEvent::Focused(focused) => {
                debug!("window focused {focused}");
                if focused {
                    self.check_files();
                    self.requests();
                    self.redraw_soon();
                }
            }
            _ => {}
        }
        self.settle(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        self.paste_timed_out(now);
        self.autoscroll(now);
        if self.blink.on_time(now)
            && let Some(running) = &self.running
        {
            running.window.request_redraw();
        }
        self.settle(event_loop);
        self.write_recovery(now);
        self.write_session(now);
        if self.editor.deadline().is_some_and(|due| due <= now) {
            self.editor.tick(now);
            self.requests();
            self.redraw_soon();
        }
        self.follow();
        self.animate(now);
        let paste = self.paste.deadline.map(|(_, at)| at);
        let deadline = [
            self.blink.next_deadline(),
            paste,
            self.recovery.files.deadline(),
            self.saver.deadline(),
            self.editor.deadline(),
            self.spin,
            self.editor.activity_deadline(now),
            self.input.pointer.autoscroll,
        ]
        .into_iter()
        .flatten()
        .min();
        event_loop.set_control_flow(match deadline {
            Some(deadline) => ControlFlow::WaitUntil(deadline),
            None => ControlFlow::Wait,
        });
    }
}

#[cfg(test)]
mod tests;

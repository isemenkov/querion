use std::collections::BTreeMap;
use std::env;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use log::{LevelFilter, debug, info, warn};
use querion_config::{
    Color, Colors, Config, Databases, Languages, LineNumbers, PanelDock, TabBar, Threshold,
};
use querion_core::{ChangeSet, Rope};
use querion_editor::{
    CompletionSettings, DockSide, DocumentId, Editor, EditorError, Focus, FormatSource,
    InlineDiagnostics, Keymap, Measure, Mode, PanelSettings, PasteError, PickerId, Place,
    PromptKind, Request, SelectionTarget, Severity, Unit, Workspace, grapheme_column,
};
use querion_render::{
    Drawn, Gpu, Image, Rect, Renderer, Rgba, TextSettings, TextSystem, Viewport, WindowSurface,
};
use querion_ui::{
    Bar, Compositor, DashboardBox, DockPane, FrameInput, HBar, Hit, LineNumbers as UiLineNumbers,
    Minibuffer, Options, Panes, Picker as PickerBox, Popup, TabBar as TabBarBox, TabBarMode, Theme,
    Viewport as PaneViewport,
};
use wayland_client::Connection;
use wgpu::PresentMode;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::window::{ActivationToken, CursorIcon, Window, WindowId};

use crate::activity::{self, ActivityEvent, Group, Guard, Handle, Loader};
use crate::blink::Blink;
use crate::clipboard::{Clipboard, ClipboardEvent, PASTE_TIMEOUT};
use crate::config_files::{self, Changes, Loaded as ConfigLoaded, Read, Settings};
use crate::config_watch::{self, ConfigKey, Reloads};
use crate::database::{Database, DatabaseDone};
use crate::disk::{self, Checked, Disk, QuitStep, SaveDone, SaveJob};
use crate::file::{self as file_io, Loaded, SaveError};
use crate::find::{FindDone, FindJob, Latest};
use crate::groups::Groups;
use crate::list_dir;
use crate::logo::{self, Logo};
use crate::mouse::{self, Held, Pointer, Shape};
use crate::parse::{ParseDone, ParseJob, Parses};
use crate::recovery::{self, OpenDoc, Recovered, Recovery, Restored, Shared, WriteDone};
use crate::session::{self, Saver, SessionWrite};
use crate::ssh::config as ssh_config;
use crate::walk::{FILE_CAP, Listed, RankDone, RankJob, Walk};
use crate::watch::{self, Changed, Watcher};
use crate::workers::{self, WakeFn, Workers};
use crate::{keys, log_file, paths};

const TAB_WIDTH: u16 = 4;
const WORKER_THREADS: usize = 2;
/// How long one step of a spinner shows.
const SPIN_STEP: Duration = Duration::from_millis(100);
/// How long quitting waits for the database helper to exit before the
/// children's process groups are killed.
const SERVER_EXIT_WAIT: Duration = Duration::from_secs(1);

#[allow(clippy::too_many_lines)]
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
        modifiers: ModifiersState::empty(),
        pointer: Pointer::default(),
        pointer_on: config.mouse,
        scroll_lines: config.scroll_lines,
        ime: ImeState::default(),
        key_at: None,
        fatal: None,
        disk: Disk::default(),
        log,
        quitting: None,
        clipboard,
        paste_deadline: None,
        recovery: Recovery::new(shared.clone()),
        found: Vec::new(),
        held_offer: None,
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
        instance,
        logo: Logo::default(),
        config: config_state,
        restoring: loader.group(activity::restored),
        loader,
        pasting: None,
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
    app.stop_servers();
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

/// `font-size × line-height` rounded to whole logical pixels.
pub(crate) fn line_height(font_size: f32, factor: f32) -> f32 {
    (font_size * factor).round()
}

pub(crate) fn text_settings(config: &Config) -> TextSettings {
    TextSettings {
        family: config.font_family.clone(),
        font_size: config.font_size,
        line_height: line_height(config.font_size, config.line_height),
        tab_width: TAB_WIDTH,
        ligatures: config.ligatures,
    }
}

/// How the editor measures text for wrapping, as `text` lays it out.
fn measure(text: &TextSystem) -> Measure {
    let advances = Arc::new(text.advances());
    let (tab, cell) = (advances.tab(), advances.cell());
    Measure::new(move |grapheme| advances.advance(grapheme), tab, cell)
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

fn completion_settings(config: &Config) -> CompletionSettings {
    CompletionSettings {
        auto: config.auto_completion,
        trigger_len: usize::from(config.completion_trigger_len),
        delay: Duration::from_millis(u64::from(config.completion_delay)),
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn theme(
    colors: &Colors,
    syntax: &BTreeMap<String, querion_config::SyntaxStyle>,
) -> Theme {
    const fn rgba(Color(channels): Color) -> Rgba {
        Rgba(channels)
    }
    Theme {
        syntax: syntax
            .iter()
            .map(|(name, style)| {
                let style = querion_ui::SyntaxStyle {
                    color: style.color.map(rgba),
                    bold: style.bold,
                    italic: style.italic,
                };
                (name.clone(), style)
            })
            .collect(),
        background: rgba(colors.background),
        foreground: rgba(colors.foreground),
        current_line: rgba(colors.current_line),
        selection: rgba(colors.selection),
        search_hit: rgba(colors.search_hit),
        cursor: rgba(colors.cursor),
        secondary_cursor: rgba(colors.secondary_cursor),
        status_background: rgba(colors.status_background),
        status_foreground: rgba(colors.status_foreground),
        status_inactive_foreground: rgba(colors.status_inactive_foreground),
        separator: rgba(colors.separator),
        border: rgba(colors.border),
        error: rgba(colors.error),
        warning: rgba(colors.warning),
        info: rgba(colors.info),
        hint: rgba(colors.hint),
        picker_background: rgba(colors.picker_background),
        picker_match: rgba(colors.picker_match),
        gutter_background: rgba(colors.gutter_background),
        line_number: rgba(colors.line_number),
        line_number_current: rgba(colors.line_number_current),
        scrollbar: rgba(colors.scrollbar),
        scrollbar_focused: rgba(colors.scrollbar_focused),
        scrollbar_hit: rgba(colors.scrollbar_hit),
        popup_background: rgba(colors.popup_background),
        panel_background: rgba(colors.panel_background),
        file_icons: [
            rgba(colors.file_icon),
            rgba(colors.file_icon_config),
            rgba(colors.file_icon_json),
        ],
    }
}

/// The `[panels]` settings of `config.toml`.
/// Hands `editor` the settings of `config` it reads.
fn apply_settings(editor: &mut Editor, config: &Config) {
    editor.set_primary_selection(config.primary_selection);
    editor.set_auto_pairs(config.auto_pairs);
    editor.set_soft_wrap(config.soft_wrap);
    editor.set_dashboard_on_last_close(config.dashboard_on_last_close);
    editor.set_auto_format(config.auto_format);
    editor.set_panel_settings(panel_settings(config));
    editor.set_completion_settings(completion_settings(config));
    editor.set_inline_diagnostics(inline_diagnostics(config));
    editor.set_experiments(config.experimental.clone());
}

/// The `[diagnostics]` settings of `config.toml`.
pub(crate) const fn inline_diagnostics(config: &Config) -> InlineDiagnostics {
    const fn lowest(threshold: Threshold) -> Option<Severity> {
        match threshold {
            Threshold::Error => Some(Severity::Error),
            Threshold::Warning => Some(Severity::Warning),
            Threshold::Info => Some(Severity::Info),
            Threshold::Hint => Some(Severity::Hint),
            Threshold::Off => None,
        }
    }
    let diagnostics = &config.diagnostics;
    InlineDiagnostics {
        cursor_line: lowest(diagnostics.cursor_line),
        other_lines: lowest(diagnostics.other_lines),
        end_of_line: lowest(diagnostics.end_of_line),
    }
}

pub(crate) const fn panel_settings(config: &Config) -> PanelSettings {
    const fn side(dock: PanelDock) -> DockSide {
        match dock {
            PanelDock::Left => DockSide::Left,
            PanelDock::Right => DockSide::Right,
            PanelDock::Bottom => DockSide::Bottom,
        }
    }
    let panels = &config.panels;
    PanelSettings {
        left_size: panels.left_size,
        right_size: panels.right_size,
        bottom_size: panels.bottom_size,
        database: side(panels.database),
    }
}

/// The drawing settings of `config.toml`.
pub(crate) const fn options(config: &Config) -> Options {
    Options {
        line_numbers: match config.line_numbers {
            LineNumbers::Absolute => UiLineNumbers::Absolute,
            LineNumbers::Relative => UiLineNumbers::Relative,
            LineNumbers::Off => UiLineNumbers::Off,
        },
        tab_bar: match config.tab_bar {
            TabBar::Multiple => TabBarMode::Multiple,
            TabBar::Always => TabBarMode::Always,
            TabBar::Never => TabBarMode::Never,
        },
        picker_hints: config.picker_hints,
        icons: config.icons,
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

/// Whether the input method may take a prompt's text. A secret never
/// reaches it, since it sees and may store what is typed; one-key answers
/// would sit in its preedit.
const fn ime_prompt(kind: &PromptKind) -> bool {
    match kind {
        PromptKind::Command
        | PromptKind::Search(_)
        | PromptKind::DatabaseFile
        | PromptKind::Statement(_)
        | PromptKind::Answer
        | PromptKind::ContainerUser
        | PromptKind::ExportPath
        | PromptKind::EnvFile
        | PromptKind::FormField(_) => true,
        PromptKind::Quit { .. }
        | PromptKind::Recover
        | PromptKind::Secret
        | PromptKind::FormSecret(_)
        | PromptKind::KeepPassword
        | PromptKind::KeepFormPassword
        | PromptKind::ForgetPassword(_)
        | PromptKind::DiscardForm
        | PromptKind::RemoveConnection(_)
        | PromptKind::DatabaseQuestion
        | PromptKind::DatabaseRollback(_)
        | PromptKind::ExportReplace => false,
    }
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
    modifiers: ModifiersState,
    pointer: Pointer,
    /// Whether pointer buttons and the wheel do anything.
    pointer_on: bool,
    scroll_lines: u8,
    ime: ImeState,
    key_at: Option<Instant>,
    fatal: Option<String>,
    disk: Disk,
    log: Option<PathBuf>,
    /// A quit asked for and waiting for saves; true when forced.
    quitting: Option<bool>,
    clipboard: Clipboard,
    /// The system paste input waits for, and when it gives up.
    paste_deadline: Option<(u64, Instant)>,
    recovery: Recovery,
    /// What the last scan found, for the answer to the offer.
    found: Vec<Recovered>,
    /// A scan result waiting for the start-up file's open result.
    held_offer: Option<Vec<Recovered>>,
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
    #[allow(dead_code)]
    instance: Option<crate::instance::Listening>,
    logo: Logo,
    config: ConfigState,
    loader: Loader,
    /// The files of a restored session, shown as one activity.
    restoring: Group,
    /// Shows while input waits for a system paste.
    pasting: Option<Guard>,
    saves: Saves,
    /// When the shown spinners move on.
    spin: Option<Instant>,
}

/// What waits for the saves running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SaveWait {
    #[default]
    Nothing,
    Quit,
}

impl SaveWait {
    fn label(self, name: &str) -> String {
        match self {
            Self::Nothing => format!("saving {name}"),
            Self::Quit => format!("quitting once {name} is saved"),
        }
    }
}

/// The saves running by document, with the file's name and what says so.
#[derive(Debug, Default)]
struct Saves {
    wait: SaveWait,
    running: BTreeMap<DocumentId, (String, Handle)>,
}

/// The settings in use and what reloads them.
#[derive(Debug)]
struct ConfigState {
    settings: Settings,
    /// The languages as the files give them, which a reload reads over;
    /// the editor has them with what experiments add.
    languages: Languages,
    dir: Option<PathBuf>,
    env_level: Option<LevelFilter>,
    reloads: Reloads,
    watcher: Option<Watcher<ConfigKey>>,
    /// Raised by each `:theme` and config reload; an older theme read is
    /// dropped.
    theme_seq: u64,
}

impl ConfigState {
    fn new(files: ConfigFiles) -> Self {
        Self {
            settings: files.settings,
            languages: files.languages,
            dir: files.dir,
            env_level: files.env_level,
            reloads: Reloads::default(),
            watcher: None,
            theme_seq: 0,
        }
    }
}

/// The file listings running, by picker, with what stops each.
#[derive(Debug, Default)]
struct Listings {
    walk: BTreeMap<PickerId, Arc<AtomicBool>>,
}

/// What the window was last told about the input method.
#[derive(Debug, Default)]
struct ImeState {
    allowed: bool,
    area: Option<Rect>,
}

#[derive(Debug)]
struct Running {
    surface: WindowSurface<Arc<Window>>,
    window: Arc<Window>,
    renderer: Renderer,
    scale: f32,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, message: String) {
        self.fatal.get_or_insert(message);
        self.running = None;
        event_loop.exit();
    }

    fn open(
        &mut self,
        event_loop: &ActiveEventLoop,
        token: Option<ActivationToken>,
    ) -> Result<Running, String> {
        let mut attributes = Window::default_attributes()
            .with_title(TITLE)
            .with_name("querion", "querion");
        if let Some(token) = token {
            attributes = attributes.with_activation_token(token);
        }
        let window = event_loop
            .create_window(attributes)
            .map_err(|e| format!("cannot open a window: {e}"))?;
        let window = Arc::new(window);
        let size = window.inner_size();
        let size = (size.width, size.height);
        let surface = if let Some(gpu) = &self.gpu {
            WindowSurface::attach(gpu, Arc::clone(&window), size, self.forced)
                .map_err(|e| e.to_string())?
        } else {
            let (gpu, surface) = WindowSurface::open(
                Box::new(event_loop.owned_display_handle()),
                Arc::clone(&window),
                size,
                self.forced,
            )
            .map_err(|e| e.to_string())?;
            self.gpu = Some(gpu);
            surface
        };
        let Some(gpu) = &self.gpu else {
            return Err("no GPU device".to_owned());
        };
        let renderer = Renderer::new(gpu, surface.format());
        #[allow(clippy::cast_possible_truncation)]
        let scale = window.scale_factor() as f32;
        debug!("scale factor {scale}");
        Ok(Running {
            surface,
            window,
            renderer,
            scale,
        })
    }

    /// Opens the OS window; the start fails when it cannot.
    fn open_window(&mut self, event_loop: &ActiveEventLoop) {
        let token = self.activation.take();
        match self.open(event_loop, token) {
            Ok(running) => {
                running.window.request_redraw();
                self.running = Some(running);
            }
            Err(message) => self.fail(event_loop, message),
        }
    }

    /// Opens a start's files that joined, the first focused and the
    /// others as tabs, and raises the window.
    fn joined(&mut self, joined: &crate::instance::Joined) {
        info!("another start joined with {} files", joined.files.len());
        for (n, file) in joined.files.iter().enumerate() {
            let place = if n == 0 { Place::Focused } else { Place::Tab };
            self.editor.request(Request::Open {
                path: file.clone(),
                place,
            });
        }
        if let Some(running) = &self.running {
            running.window.focus_window();
        }
        self.requests();
    }

    /// Whether the OS window has the id.
    fn is_window(&self, id: WindowId) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| running.window.id() == id)
    }

    #[allow(clippy::too_many_lines)]
    fn finished(&mut self, event_loop: &ActiveEventLoop, outcome: Outcome) {
        match outcome {
            Outcome::Fonts(Ok(text)) => {
                debug!(
                    "fonts ready {} µs after start",
                    self.started.elapsed().as_micros()
                );
                let mut text = *text;
                text.set_settings(text_settings(&self.config.settings.config));
                self.editor.set_measure(measure(&text));
                self.text = Some(text);
                self.redraw_soon();
            }
            Outcome::Fonts(Err(message)) => {
                self.fail(event_loop, format!("cannot load fonts: {message}"));
            }
            Outcome::Opened {
                path,
                place,
                result,
            } => self.opened(path, place, result),
            Outcome::Saved(done) => self.saved(done),
            Outcome::Checked(results) => {
                self.disk.checked(&mut self.editor, results);
                self.redraw_soon();
            }
            Outcome::Clipboard(event) => self.clipboard(event),
            Outcome::RecoveryWritten(done) => {
                if let Some(message) = self.recovery.finish(done) {
                    self.editor.set_message(message);
                    self.redraw_soon();
                }
            }
            Outcome::Scanned { manual, found } => {
                if !manual && self.waiting_opens() {
                    self.held_offer = Some(found).filter(|found| !found.is_empty());
                } else if manual || !found.is_empty() {
                    self.offer(found);
                }
                self.redraw_soon();
            }
            Outcome::Restored(restored) => {
                self.restored(restored);
                self.redraw_soon();
            }
            Outcome::Found(done) => self.found(done),
            Outcome::Listed(listed) => self.listed(listed),
            Outcome::PathListed { seq, entries } => self.path_listed(seq, &entries),
            Outcome::Ranked(done) => self.ranked(done),
            Outcome::Parsed(done) => self.parsed(done),
            Outcome::Database(done) => {
                self.database
                    .finished(&mut self.editor, done, Instant::now());
                self.requests();
                self.redraw_soon();
            }
            Outcome::ExportPath { id, checked } => self.editor.export_path_checked(id, checked),
            Outcome::DatabasesMade(made) | Outcome::ConsoleMade(made) => {
                self.databases_made(made);
                self.requests();
                self.redraw_soon();
            }
            Outcome::DatabasesEdited { id, read, done } => {
                self.databases_edited(id, read, done);
                self.requests();
                self.redraw_soon();
            }
            Outcome::EnvRead { id, read } => {
                self.editor.database_env_read(id, read);
                self.requests();
                self.redraw_soon();
            }
            Outcome::SessionWritten(result) => {
                if let Some(message) = self.saver.finish(result) {
                    self.editor.set_message(message);
                    self.redraw_soon();
                }
            }
            Outcome::Logo(result) => {
                self.logo.decoded(result);
                self.redraw_soon();
            }
            Outcome::LogoResized(size, result) => {
                self.logo.resized(size, result);
                self.redraw_soon();
            }
            Outcome::ConfigRead { asked, read } => self.config_read(asked, read),
            Outcome::ThemeRead { seq, name, result } => self.theme_read(seq, &name, result),
            Outcome::ConfigWatched(changed) => self.config_watched(changed),
            Outcome::Joined(joined) => self.joined(&joined),
            Outcome::Activity(event) => event.apply(&mut self.editor),
            Outcome::SshHosts { seq, hosts } => self.editor.set_ssh_hosts(seq, hosts),
            Outcome::Formatted {
                document,
                seq,
                result,
            } => {
                if self
                    .editor
                    .format_result(document, seq, result, Instant::now())
                {
                    self.requests();
                }
                self.redraw_soon();
            }
        }
    }

    fn opened(&mut self, path: PathBuf, place: Place, result: io::Result<Loaded>) {
        self.disk.opened(&mut self.editor, path, place, result);
        self.requests();
        self.opening = false;
        self.release_offer();
        self.redraw_soon();
    }

    fn clipboard(&mut self, event: ClipboardEvent) {
        match event {
            ClipboardEvent::Pasted {
                seq,
                target,
                result,
            } => self.pasted(seq, target, result),
            ClipboardEvent::Lost(target) => {
                debug!("another app took the {target:?} selection");
                self.editor.set_selection_owned(target, false);
            }
            ClipboardEvent::Disconnected => self.editor.set_clipboard_available(false),
        }
    }

    /// Watches the config dir, unless there is none.
    fn watch_config(&mut self) {
        let Some(dir) = self.config.dir.clone() else {
            return;
        };
        let spawner = self.workers.spawner();
        let sink: watch::Sink<ConfigKey> =
            Arc::new(move |changed| spawner.deliver(Outcome::ConfigWatched(changed)));
        match Watcher::start(sink) {
            Ok((watcher, task)) => {
                self.workers.spawn(
                    async move {
                        task.await;
                        Outcome::ConfigWatched(Changed::Stopped)
                    },
                    |_| Outcome::ConfigWatched(Changed::Stopped),
                );
                watcher.watch(ConfigKey(dir.clone()), config_watch::spec(&dir));
                self.config.watcher = Some(watcher);
            }
            Err(err) => warn!("cannot watch the config dir, use :config-reload: {err}"),
        }
    }

    /// A config file changed; a new `themes` dir is watched too.
    fn config_watched(&mut self, changed: Changed<ConfigKey>) {
        match changed {
            Changed::Paths(key, paths) => {
                if paths.contains(&key.0.join(config_files::THEMES_DIR))
                    && let Some(watcher) = &self.config.watcher
                {
                    let spec = config_watch::spec(&key.0);
                    watcher.watch(key, spec);
                }
                self.reload_config(false);
            }
            Changed::Overflow => self.reload_config(false),
            Changed::Stopped => {
                if self.config.watcher.take().is_some() {
                    warn!("config files are no longer watched, use :config-reload");
                }
            }
        }
    }

    /// Opens `databases.toml`, made on a worker when there is none.
    fn make_databases(&mut self) {
        let Some(dir) = self.config.dir.clone() else {
            self.editor.set_message("no config dir");
            return;
        };
        let started = self.workers.blocking(
            move || Outcome::DatabasesMade(config_files::make_databases(&dir)),
            |message| Outcome::DatabasesMade(Err(message)),
        );
        if let Err(message) = started {
            self.editor.set_message(message);
        }
    }

    /// Looks up on a worker where the export typed as `path` goes.
    fn check_export_path(&mut self, id: u64, path: PathBuf, base: Option<PathBuf>) {
        let home = env::var_os("HOME");
        let started = self.workers.blocking(
            move || Outcome::ExportPath {
                id,
                checked: paths::export_target(&path, base.as_deref(), home.as_deref()),
            },
            move |message| Outcome::ExportPath {
                id,
                checked: Err(message),
            },
        );
        if let Err(message) = started {
            self.editor.set_message(message);
        }
    }

    /// Makes the console file at `path` when missing, then opens it.
    fn make_console(&mut self, path: PathBuf) {
        let started = self.workers.blocking(
            move || Outcome::ConsoleMade(config_files::make_console(&path)),
            |message| Outcome::ConsoleMade(Err(message)),
        );
        if let Err(message) = started {
            self.editor.set_message(message);
        }
    }

    /// Reads the `.env` file at `path` on a worker for the connection
    /// form.
    fn read_env(&mut self, id: u64, path: PathBuf) {
        let started = self.workers.blocking(
            move || Outcome::EnvRead {
                id,
                read: crate::database::env::read(&path),
            },
            move |message| Outcome::EnvRead {
                id,
                read: Err(message),
            },
        );
        if let Err(message) = started {
            self.editor.database_env_read(id, Err(message));
        }
    }

    /// Reads the hosts of the ssh config on a worker for the prompt of
    /// read `seq`; one that fails offers none.
    fn read_ssh_hosts(&self, seq: u64) {
        let home = env::var_os("HOME").map(PathBuf::from);
        let started = self.workers.blocking(
            move || Outcome::SshHosts {
                seq,
                hosts: ssh_config::hosts(home.as_deref(), Path::new(ssh_config::SYSTEM)),
            },
            move |message| {
                debug!("cannot read the ssh hosts: {message}");
                Outcome::SshHosts {
                    seq,
                    hosts: Vec::new(),
                }
            },
        );
        if let Err(message) = started {
            debug!("{message}");
        }
    }

    /// Runs the document's external formatter on a worker.
    fn start_format(&mut self, document: DocumentId, seq: u64, text: Rope, source: FormatSource) {
        let FormatSource::External { command, args, dir } = source;
        let name = self
            .editor
            .document(document)
            .map_or_else(|_| String::new(), querion_editor::Document::name);
        let groups = self.groups.clone();
        let started = self.workers.blocking_held(
            self.loader.start(format!("formatting {name}")),
            move || Outcome::Formatted {
                document,
                seq,
                result: crate::format::external(
                    &command,
                    &args,
                    &dir,
                    &text,
                    &groups,
                    crate::format::FORMAT_TIMEOUT,
                ),
            },
            move |message| Outcome::Formatted {
                document,
                seq,
                result: Err(message),
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.editor
                .format_result(document, seq, Err(message), Instant::now());
        }
    }

    /// Writes `edit` into `databases.toml` on a worker, then reads the file
    /// as a reload does. Refused while this Querion has unsaved changes to it.
    fn edit_databases(&mut self, id: u64, edit: querion_config::DatabaseEdit, done: String) {
        let Some(dir) = self.config.dir.clone() else {
            self.editor
                .database_edited(id, None, "no config dir".to_owned());
            return;
        };
        let path = dir.join(config_files::DATABASES_FILE);
        if crate::database::edit::unsaved(&self.editor, &path) {
            self.editor
                .database_edited(id, None, "databases.toml has unsaved changes".to_owned());
            return;
        }
        let previous = self.editor.databases().clone();
        let started = self.workers.blocking(
            move || {
                let read = crate::database::edit::write(&path, &edit).map(|()| {
                    let mut problems = Vec::new();
                    let databases = config_files::load_databases(&dir, &previous, &mut problems);
                    (databases, problems)
                });
                Outcome::DatabasesEdited { id, read, done }
            },
            move |message| Outcome::DatabasesEdited {
                id,
                read: Err(message),
                done: String::new(),
            },
        );
        if let Err(message) = started {
            self.editor.database_edited(id, None, message);
        }
    }

    fn databases_edited(
        &mut self,
        id: u64,
        read: Result<(Databases, Vec<String>), String>,
        done: String,
    ) {
        match read {
            Ok((databases, problems)) => {
                for problem in &problems {
                    warn!("{problem}");
                }
                let message = problems.into_iter().next().unwrap_or(done);
                self.editor.database_edited(id, Some(databases), message);
            }
            Err(message) => self.editor.database_edited(id, None, message),
        }
    }

    fn databases_made(&mut self, made: Result<PathBuf, String>) {
        match made {
            Ok(path) => self.open_file(&path, Place::Focused),
            Err(message) => self.editor.set_message(message),
        }
    }

    /// Reads the config files again on a worker; `asked` by a command.
    fn reload_config(&mut self, asked: bool) {
        if self.config.dir.is_none() {
            if asked {
                self.editor.set_message("no config dir, nothing to reload");
            }
            return;
        }
        if let Some(asked) = self.config.reloads.request(asked) {
            self.start_reload(asked);
        }
    }

    fn start_reload(&mut self, asked: bool) {
        let mut next = Some(asked);
        while let Some(asked) = next.take() {
            self.config.theme_seq += 1;
            let dir = self.config.dir.clone();
            let previous = self.config.settings.clone();
            let languages = self.config.languages.clone();
            let databases = self.editor.databases().clone();
            let started = self.workers.blocking(
                move || {
                    let read =
                        config_files::read_all(dir.as_deref(), &previous, &languages, &databases);
                    Outcome::ConfigRead {
                        asked,
                        read: Ok(Box::new(read)),
                    }
                },
                move |message| Outcome::ConfigRead {
                    asked,
                    read: Err(message),
                },
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.config.reloads.finished();
                }
            }
        }
    }

    /// Applies a config read, then starts the one waiting, which reads
    /// over what this one applied.
    fn config_read(&mut self, asked: bool, read: Result<Box<Read>, String>) {
        match read {
            Ok(read) => self.apply_read(*read, asked),
            Err(message) => {
                warn!("cannot read the config files: {message}");
                self.editor
                    .set_message(format!("cannot read the config files: {message}"));
            }
        }
        if let Some(next) = self.config.reloads.finished() {
            self.start_reload(next);
        }
        self.requests();
        self.redraw_soon();
    }

    fn apply_read(&mut self, read: Read, asked: bool) {
        let loaded = config_files::resolve(read, self.editor.registry(), self.editor.keymap());
        for problem in &loaded.problems {
            warn!("{problem}");
        }
        let changes = Changes::between(
            &loaded,
            &self.config.settings,
            self.editor.keymap(),
            &self.config.languages,
            self.editor.databases(),
        );
        let ConfigLoaded {
            settings,
            keymap,
            languages,
            databases,
            theme_names,
            problems,
            ..
        } = loaded;
        let theme = settings.config.theme.clone();
        self.apply_config(settings);
        if changes.keymap {
            self.editor.set_keymap(keymap);
        }
        if languages != *self.editor.languages() {
            self.editor.set_languages(languages.clone());
        }
        self.config.languages = languages;
        self.editor.set_databases(databases);
        self.editor.set_theme_names(theme_names);
        let message = config_files::reload_message(&problems, changes, &theme, asked);
        if changes != Changes::default()
            && let Some(message) = &message
        {
            info!("{message}");
        }
        if let Some(message) = message {
            self.editor.set_message(message);
        }
    }

    /// Takes `settings` in place of the ones in use, handing on what
    /// changed.
    fn apply_config(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.config.settings, settings);
        let config = self.config.settings.config.clone();
        if old.config != config {
            apply_settings(&mut self.editor, &config);
            log::set_max_level(log_file::effective_level(
                self.config.env_level,
                config.log_level,
            ));
            self.pointer_on = config.mouse;
            self.scroll_lines = config.scroll_lines;
            self.saver.set_restore(config.restore_session);
            if let Some(text) = &mut self.text
                && text_settings(&old.config) != text_settings(&config)
            {
                text.set_settings(text_settings(&config));
                self.editor.set_measure(measure(text));
            }
            let ui_options = options(&config);
            if ui_options != self.compositor.options() {
                self.compositor.set_options(ui_options);
            }
        }
        if old.config.colors != config.colors || old.syntax != self.config.settings.syntax {
            let theme = theme(&config.colors, &self.config.settings.syntax);
            self.compositor.set_theme(theme);
        }
        self.editor.set_theme_name(config.theme);
    }

    /// Reads the theme `name` on a worker for `:theme`.
    fn switch_theme(&mut self, name: String) {
        self.config.theme_seq += 1;
        let seq = self.config.theme_seq;
        let dir = self.config.dir.clone();
        let job_name = name.clone();
        let started = self.workers.blocking(
            move || {
                let result = config_files::switch_theme(dir.as_deref(), &job_name);
                Outcome::ThemeRead {
                    seq,
                    name: job_name,
                    result,
                }
            },
            move |message| Outcome::ThemeRead {
                seq,
                name,
                result: Err(vec![message]),
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.editor.set_message(message);
        }
    }

    /// The theme of the newest `:theme` goes under the `[colors]` of
    /// `config.toml` until the next config reload.
    fn theme_read(
        &mut self,
        seq: u64,
        name: &str,
        result: Result<querion_config::Theme, Vec<String>>,
    ) {
        if seq != self.config.theme_seq {
            return;
        }
        match result {
            Ok(theme) => {
                let settings = self.config.settings.with_theme(name, theme);
                self.apply_config(settings);
                self.editor.set_message(format!("theme {name}"));
            }
            Err(problems) => {
                for problem in &problems {
                    warn!("{problem}");
                }
                if let Some(message) = config_files::startup_message(&problems) {
                    self.editor.set_message(message);
                }
            }
        }
        self.redraw_soon();
    }

    fn saved(&mut self, done: SaveDone) {
        self.saves.running.remove(&done.document);
        if let Some(next) = self.disk.saved(&mut self.editor, done) {
            self.start_save(next);
        }
        self.redraw_soon();
    }

    /// Hands a tree to the editor and starts the waiting parse of the
    /// same document.
    fn parsed(&mut self, done: ParseDone) {
        let (document, version, changed) = (done.document, done.version, done.changed);
        match done.tree {
            Ok(tree) => match self.editor.parse_result(document, version, tree, changed) {
                Ok(replaced) => {
                    self.parses.free(replaced);
                    self.redraw_soon();
                }
                Err(tree) => self.parses.free(tree),
            },
            Err(message) => warn!("cannot parse document {document}: {message}"),
        }
        if let Some(next) = self.parses.finished(document) {
            self.start_parse(next);
        }
    }

    /// Starts decoding the logo when the dashboard shows, resizes it to
    /// the pixels the dashboard covers in a frame of `input`, hands each
    /// copy to the renderer in place of the last and frees it when the
    /// dashboard closes.
    fn sync_logo(&mut self, input: FrameInput) {
        let (Some(running), Some(gpu)) = (&mut self.running, &self.gpu) else {
            return;
        };
        self.compositor.set_logo_source(self.logo.source_size());
        let wanted = self
            .text
            .as_ref()
            .and_then(|text| self.compositor.logo_size(&self.editor, text, input));
        match self.logo.step(self.editor.dashboard().is_some(), wanted) {
            logo::Step::Nothing => {}
            logo::Step::Decode => {
                let started = self.workers.blocking(
                    move || Outcome::Logo(logo::builtin()),
                    move |message| Outcome::Logo(Err(message)),
                );
                if let Err(message) = started {
                    self.logo.decoded(Err(message));
                }
            }
            logo::Step::Resize(source, size) => {
                let started = self.workers.blocking(
                    move || {
                        let image = querion_render::resize(&source, size.0, size.1);
                        Outcome::LogoResized(size, Ok(image))
                    },
                    move |message| Outcome::LogoResized(size, Err(message)),
                );
                if let Err(message) = started {
                    self.logo.resized(size, Err(message));
                }
            }
            logo::Step::Upload(image) => {
                let id = running.renderer.add_image(gpu, &image);
                if let Some(old) = self.logo.uploaded(id) {
                    running.renderer.remove_image(old);
                }
                self.compositor.set_logo(Some(id));
            }
            logo::Step::Remove(id) => {
                running.renderer.remove_image(id);
                self.compositor.set_logo(None);
            }
        }
    }

    /// A frame of the window as it is now, before anything is drawn.
    fn frame_input(&self, cursor_visible: bool, spinner: usize) -> Option<FrameInput> {
        let running = self.running.as_ref()?;
        let size = running.surface.size();
        let scale = running.scale;
        #[allow(clippy::cast_precision_loss)]
        let logical = (size.0 as f32 / scale, size.1 as f32 / scale);
        Some(FrameInput {
            size: logical,
            cursor_visible,
            spinner,
            scale,
        })
    }

    /// Whether the start-up file or restored files are still being read.
    fn waiting_opens(&self) -> bool {
        self.opening || self.editor.is_restoring()
    }

    /// Makes the recovery offer held for the start-up opens once they are
    /// answered.
    fn release_offer(&mut self) {
        if !self.waiting_opens()
            && let Some(found) = self.held_offer.take()
        {
            self.offer(found);
        }
    }

    /// Writes the session on a worker when its time has come.
    fn write_session(&mut self, now: Instant) {
        let Some(job) = self.saver.start(&self.editor, now) else {
            return;
        };
        let started = self.workers.blocking(
            move || Outcome::SessionWritten(job.run().map_err(|err| err.to_string())),
            |message| Outcome::SessionWritten(Err(message)),
        );
        if let Err(message) = started
            && let Some(message) = self.saver.finish(Err(message))
        {
            self.editor.set_message(message);
        }
    }

    /// Hands search hits to the editor and starts the waiting search.
    fn found(&mut self, done: FindDone) {
        match done.result {
            Ok((ranges, capped)) => {
                let taken = self.editor.search_result(
                    done.document,
                    done.version,
                    done.generation,
                    ranges,
                    capped,
                );
                if taken {
                    self.redraw_soon();
                }
            }
            Err(message) => debug!("search hits: {message}"),
        }
        if let Some(next) = self.finder.finished() {
            self.start_find(next);
        }
    }

    /// Hands listed files to the picker, then stops the walk if its
    /// picker is gone.
    fn listed(&mut self, listed: Listed) {
        let taken = match listed {
            Listed::Batch { picker, labels } => self.editor.picker_items(picker, labels, false),
            Listed::Done {
                picker,
                labels,
                capped,
            } => {
                self.listings.walk.remove(&picker);
                let taken = self.editor.picker_items(picker, labels, true);
                if taken && capped {
                    self.editor
                        .set_message(format!("listed the first {FILE_CAP} files"));
                }
                taken
            }
            Listed::Failed { picker, message } => {
                warn!("cannot list files: {message}");
                self.listings.walk.remove(&picker);
                self.editor.picker_error(picker, &message)
            }
        };
        if taken {
            self.requests();
            self.redraw_soon();
        }
        self.check_walk();
    }

    /// Reads a directory path completion lists on a worker; one that
    /// cannot start or fails answers with no entries.
    fn start_path_dir(&mut self, seq: u64, dir: PathBuf) {
        let started = self.workers.blocking(
            move || Outcome::PathListed {
                seq,
                entries: list_dir::path_entries(&dir),
            },
            move |message| {
                debug!("path completion: {message}");
                Outcome::PathListed {
                    seq,
                    entries: Vec::new(),
                }
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.path_listed(seq, &[]);
        }
    }

    fn path_listed(&mut self, seq: u64, entries: &[querion_editor::DirEntry]) {
        if self.editor.path_dir_result(seq, entries) {
            self.redraw_soon();
        }
    }

    /// Hands a ranking to the picker and starts the waiting one.
    fn ranked(&mut self, done: RankDone) {
        if let Some(ranked) = done.ranked
            && self
                .editor
                .picker_ranked(done.picker, done.generation, ranked)
        {
            self.redraw_soon();
        }
        if let Some(next) = self.ranker.finished() {
            self.start_rank(next);
        }
    }

    /// Stops the file listing once the open picker is no longer its own.
    fn check_walk(&mut self) {
        let listing = self.editor.listing_ids();
        self.listings.walk.retain(|picker, stop| {
            let wanted = listing.contains(picker);
            if !wanted {
                stop.store(true, Ordering::Relaxed);
            }
            wanted
        });
    }

    /// Lists the files under `root` on a worker, stopping the listing
    /// that runs for the same picker.
    fn start_walk(&mut self, picker: PickerId, root: PathBuf) {
        let stop = Arc::new(AtomicBool::new(false));
        if let Some(old) = self.listings.walk.insert(picker, Arc::clone(&stop)) {
            old.store(true, Ordering::Relaxed);
        }
        let walk = Walk::new(picker, root);
        let failed = walk.clone();
        let spawner = self.workers.spawner();
        let started = self.workers.blocking(
            move || {
                let last = walk.run(&stop, |batch| {
                    spawner.deliver(Outcome::Listed(batch));
                });
                Outcome::Listed(last)
            },
            move |message| Outcome::Listed(failed.failed(message)),
        );
        if let Err(message) = started {
            warn!("{message}");
            self.listings.walk.remove(&picker);
            self.editor.picker_error(picker, &message);
        }
    }

    /// Ranks on a worker; one that cannot start lets the waiting one try.
    fn start_rank(&mut self, job: RankJob) {
        let mut next = Some(job);
        while let Some(job) = next.take() {
            let panicked = job.clone();
            let started = self.workers.blocking(
                move || Outcome::Ranked(job.run()),
                move |_| Outcome::Ranked(panicked.done(None)),
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.ranker.finished();
                }
            }
        }
    }

    /// Asks the database helper to exit, waits for it at most
    /// `SERVER_EXIT_WAIT`, then kills the children's process groups.
    fn stop_servers(&mut self) {
        self.database.shutdown();
        let deadline = Instant::now() + SERVER_EXIT_WAIT;
        while self.database.running() && Instant::now() < deadline {
            for outcome in self.workers.take() {
                if let Outcome::Database(done) = outcome {
                    self.database
                        .finished(&mut self.editor, done, Instant::now());
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.groups.kill_all();
    }

    /// Looks for crashed sessions' documents on a worker.
    fn scan_recovery(&mut self, manual: bool) {
        let Some(shared) = self.recovery.shared() else {
            if manual {
                self.editor.offer_recovery(&[]);
            }
            return;
        };
        let root = shared.root().to_path_buf();
        let own = shared.name().to_owned();
        let started = self.workers.blocking(
            move || Outcome::Scanned {
                manual,
                found: recovery::scan(&root, &own),
            },
            move |_| Outcome::Scanned {
                manual,
                found: Vec::new(),
            },
        );
        if let Err(message) = started {
            warn!("{message}");
        }
    }

    fn offer(&mut self, found: Vec<Recovered>) {
        let names: Vec<String> = found.iter().map(Recovered::name).collect();
        if !found.is_empty() {
            info!("{} unsaved documents from a crash", found.len());
        }
        self.found = found;
        self.editor.offer_recovery(&names);
    }

    /// The answer to the offer: restore on a worker, or remove the files.
    fn recover(&mut self, restore: bool) {
        let found = std::mem::take(&mut self.found);
        if found.is_empty() {
            return;
        }
        if !restore {
            info!("discarding {} recovered documents", found.len());
            let files: Vec<PathBuf> = found.into_iter().map(|r| r.file).collect();
            let started = workers::detached(move || {
                if let Err(err) = recovery::retire(&files) {
                    warn!("cannot remove recovery files: {err}");
                }
            });
            if let Err(message) = started {
                warn!("{message}");
            }
            return;
        }
        let open: BTreeMap<PathBuf, OpenDoc> = found
            .iter()
            .filter_map(|recovered| {
                let path = recovered.header.path.clone()?;
                let id = self.editor.document_at(&path)?;
                let doc = self.editor.document(id).ok()?;
                let open = OpenDoc {
                    id,
                    version: doc.version(),
                    text: doc.text().clone(),
                };
                Some((path, open))
            })
            .collect();
        let started = self.workers.blocking_held(
            self.loader.start("restoring documents"),
            move || Outcome::Restored(recovery::restore(found, &open)),
            |message| {
                Outcome::Restored(Restored {
                    failures: vec![format!("cannot restore: {message}")],
                    ..Restored::default()
                })
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.editor.set_message(message);
        }
    }

    /// Opens the restored documents; their files go once this session
    /// wrote them.
    fn restored(&mut self, restored: Restored) {
        let mut notes = restored.failures;
        let mut retire = restored.saved_files;
        let mut count = 0;
        for item in restored.items {
            let name = item.path.as_deref().map_or_else(
                || "[scratch]".to_owned(),
                |path| {
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                },
            );
            let mut document = None;
            let mut failed = None;
            for (n, step) in item.steps.iter().enumerate() {
                let rebased = match item.open {
                    Some((id, version)) if n == 0 && !self.editor.is_current(id, version) => self
                        .editor
                        .document(id)
                        .ok()
                        .map(|doc| file_io::diff(doc.text(), &step.text)),
                    _ => None,
                };
                let changes = rebased.as_ref().unwrap_or(&step.changes);
                match self.editor.restore(
                    item.path.clone(),
                    item.base.clone(),
                    changes,
                    item.encoding,
                ) {
                    Ok(id) => document = Some(id),
                    Err(err) => {
                        failed = Some(err);
                        break;
                    }
                }
            }
            if let Some(err) = failed {
                warn!("cannot restore {name}: {err}");
                notes.push(format!("cannot restore {name}: {err}"));
                continue;
            }
            if let Some(id) = document {
                self.disk.restored(id, item.stamp);
                count += 1;
            }
            notes.extend(item.notes);
            retire.extend(item.files);
        }
        info!(
            "restored {count} documents, {} already saved",
            restored.saved
        );
        let mut parts = Vec::new();
        match count {
            0 => {}
            1 => parts.push("restored 1 document".to_owned()),
            n => parts.push(format!("restored {n} documents")),
        }
        if restored.saved > 0 {
            parts.push(format!("{} were already saved", restored.saved));
        }
        parts.extend(notes);
        if parts.is_empty() {
            parts.push("nothing to recover".to_owned());
        }
        self.editor.set_message(parts.join("; "));
        self.recovery.restored(retire, Instant::now());
        self.recovery.sync(&self.editor, Instant::now(), false);
    }

    /// Starts the writer when its time has come.
    fn write_recovery(&mut self, now: Instant) {
        if self.recovery.deadline().is_none_or(|at| at > now) {
            return;
        }
        let Some(job) = self.recovery.start() else {
            return;
        };
        let unstarted = job.clone();
        let panicked = job.clone();
        let started = self.workers.blocking(
            move || Outcome::RecoveryWritten(job.run()),
            move |message| Outcome::RecoveryWritten(panicked.failed(&message)),
        );
        if let Err(message) = started
            && let Some(message) = self.recovery.finish(unstarted.failed(&message))
        {
            self.editor.set_message(message);
        }
    }

    /// Hands a system paste to the editor, which then runs the input held
    /// while it waited.
    fn pasted(&mut self, seq: u64, target: SelectionTarget, result: Result<String, PasteError>) {
        if let Some((waited, _)) = self.paste_deadline
            && waited == seq
        {
            self.paste_deadline = None;
        }
        if result == Err(PasteError::Unavailable) {
            self.editor.set_clipboard_available(false);
        }
        let now = Instant::now();
        if let Err(error) = self.editor.paste_result(seq, target, result, now) {
            warn!("paste: {error}");
            self.editor.set_message(error.to_string());
        }
        self.after_input(now);
    }

    /// Gives up a paste past its deadline.
    fn paste_timed_out(&mut self, now: Instant) {
        let Some((seq, at)) = self.paste_deadline else {
            return;
        };
        if now < at {
            return;
        }
        self.paste_deadline = None;
        if let Err(error) = self.editor.paste_timeout(seq) {
            warn!("paste: {error}");
            self.editor.set_message(error.to_string());
        }
        self.after_input(now);
    }

    /// Logs how long the newest key took to show.
    fn presented(&mut self) {
        if let Some(key_at) = self.key_at.take() {
            debug!("key to present {} µs", key_at.elapsed().as_micros());
        }
    }

    fn redraw_soon(&self) {
        if let Some(running) = &self.running {
            running.window.request_redraw();
        }
    }

    /// Carries out the requests the editor queued.
    #[allow(clippy::too_many_lines)]
    fn requests(&mut self) {
        for request in self.editor.take_requests() {
            match request {
                Request::Open { path, place } => self.open_file(&path, place),
                request @ Request::Save { .. } => {
                    let home = env::var_os("HOME");
                    if let Some(job) = self.disk.save(&mut self.editor, request, home.as_deref()) {
                        self.start_save(job);
                    }
                }
                Request::Quit { force } => {
                    self.quitting = Some(force || self.quitting.unwrap_or(false));
                }
                Request::SshHosts { seq } => self.read_ssh_hosts(seq),
                Request::OpenLog => match self.log.clone() {
                    Some(path) => self.open_file(&path, Place::Focused),
                    None => self.editor.set_message("no log file, logging to stderr"),
                },
                Request::DatabaseConfig => self.make_databases(),
                Request::DatabaseEdit { id, edit, done } => self.edit_databases(id, edit, done),
                Request::DatabaseConsole { path } => self.make_console(path),
                Request::DatabaseEnv { id, path } => self.read_env(id, path),
                Request::SetSelection { target, text } => match self.clipboard.set(target, text) {
                    Ok(()) => self.editor.set_selection_owned(target, true),
                    Err(error) => {
                        debug!("{target:?} selection: {error}");
                        self.editor.set_clipboard_available(false);
                    }
                },
                Request::Paste { target, seq } => match self.clipboard.paste(target, seq) {
                    Ok(()) => self.paste_deadline = Some((seq, Instant::now() + PASTE_TIMEOUT)),
                    Err(error) => self.pasted(seq, target, Err(error)),
                },
                Request::ScanRecovery => self.scan_recovery(true),
                Request::ReloadConfig => self.reload_config(true),
                Request::SetTheme { name } => self.switch_theme(name),
                Request::Recover { restore } => self.recover(restore),
                Request::DatabaseExportPath { id, path, base } => {
                    self.check_export_path(id, path, base);
                }
                request @ (Request::DatabaseOpen { .. }
                | Request::DatabaseConnect { .. }
                | Request::DatabaseRun { .. }
                | Request::DatabaseExport { .. }
                | Request::DatabaseSchema { .. }
                | Request::DatabaseSetCommit { .. }
                | Request::DatabaseMore { .. }
                | Request::DatabaseCancel { .. }
                | Request::DatabaseCloseRun { .. }
                | Request::DatabaseClose { .. }
                | Request::DatabaseRestart
                | Request::DatabaseAnswer { .. }
                | Request::DatabaseSshAnswer { .. }
                | Request::DatabaseKeep { .. }
                | Request::DatabasePasswords
                | Request::DatabaseForget { .. }
                | Request::DatabaseStore { .. }
                | Request::DatabaseHas { .. }
                | Request::DatabaseDockerList { .. }
                | Request::DatabaseDockerAccount { .. }) => {
                    let home = env::var_os("HOME");
                    self.database.request(
                        &mut self.editor,
                        &self.workers,
                        request,
                        home.as_deref(),
                    );
                }
                Request::Format {
                    document,
                    seq,
                    text,
                    source,
                    ..
                } => self.start_format(document, seq, text, source),
                request @ (Request::FindAll { .. }
                | Request::Parse { .. }
                | Request::ListFiles { .. }
                | Request::ListPathDir { .. }
                | Request::RankPicker { .. }) => self.job(request),
            }
        }
    }

    /// Starts the worker job a request asks for, or queues it behind the
    /// running one of its kind.
    #[allow(clippy::too_many_lines)]
    fn job(&mut self, request: Request) {
        match request {
            Request::FindAll {
                document,
                version,
                generation,
                pattern,
                text,
            } => {
                let job = FindJob {
                    document,
                    version,
                    generation,
                    pattern,
                    text,
                };
                if let Some(job) = self.finder.request(job) {
                    self.start_find(job);
                }
            }
            request @ Request::Parse { .. } => {
                if let Some(job) = ParseJob::of(request).and_then(|job| self.parses.request(job)) {
                    self.start_parse(job);
                }
            }
            Request::ListFiles { picker, root } => self.start_walk(picker, root),
            Request::ListPathDir { seq, dir } => self.start_path_dir(seq, dir),
            Request::RankPicker {
                picker,
                generation,
                query,
                kind,
                items,
                narrow,
            } => {
                let job = RankJob {
                    picker,
                    generation,
                    query,
                    kind,
                    items,
                    narrow,
                };
                if let Some(job) = self.ranker.request(job) {
                    self.start_rank(job);
                }
            }
            _ => {}
        }
    }

    /// Shows the document open at the resolved path at `place`, or reads
    /// the file on a worker.
    fn open_file(&mut self, typed: &std::path::Path, place: Place) {
        let path = match paths::typed(typed, env::var_os("HOME").as_deref()) {
            Ok(path) => path,
            Err(err) => {
                warn!("cannot open {}: {err}", typed.display());
                if place == Place::Restored {
                    self.editor.restore_failed(typed);
                    self.release_offer();
                } else {
                    self.editor
                        .set_message(format!("cannot open {}: {err}", typed.display()));
                }
                return;
            }
        };
        if let Some(document) = self.editor.document_at(&path) {
            if let Err(err) = self.editor.show_document_at(document, place) {
                self.editor.set_message(err.to_string());
            }
            return;
        }
        let failed = path.clone();
        let restored = path.clone();
        let label = activity::opening(&path);
        let shown = if place == Place::Restored {
            (None, Some(self.restoring.part(label)))
        } else {
            (Some(self.loader.start(label)), None)
        };
        let started = self.workers.blocking_held(
            shown,
            move || {
                let result = file_io::read(&path);
                Outcome::Opened {
                    path,
                    place,
                    result,
                }
            },
            move |message| Outcome::Opened {
                path: failed,
                place,
                result: Err(io::Error::other(message)),
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            if place == Place::Restored {
                self.editor.restore_failed(&restored);
                self.release_offer();
            } else {
                self.editor.set_message(message);
            }
        }
    }

    /// Goes on with a waiting quit.
    fn settle(&mut self, event_loop: &ActiveEventLoop) {
        self.settle_quit(event_loop);
        self.say_saves();
    }

    /// What waits for the saves running says so in their place.
    fn say_saves(&mut self) {
        let wait = if self.quitting.is_some() {
            SaveWait::Quit
        } else {
            SaveWait::Nothing
        };
        if std::mem::replace(&mut self.saves.wait, wait) != wait {
            for (name, says) in self.saves.running.values() {
                says.progress(wait.label(name));
            }
        }
    }

    /// Gives the job runners what shows their work.
    fn share_loader(&mut self) {
        self.database.set_loader(self.loader.clone());
    }

    /// Starts and ends what shows while input waits for a paste.
    fn follow(&mut self) {
        if self.paste_deadline.is_none() {
            self.pasting = None;
        } else if self.pasting.is_none() {
            self.pasting = Some(self.loader.start("pasting"));
        }
    }

    /// Brings the loader and what loads up to `now` and asks for a frame
    /// of the focused window every `SPIN_STEP` while a spinner shows;
    /// every window gets one when what is said changed.
    fn animate(&mut self, now: Instant) {
        let changed = self.editor.tick_activities(now);
        if changed {
            self.redraw_soon();
        }
        if !self.editor.is_animated() {
            self.spin = None;
        } else if self.spin.is_none_or(|due| due <= now) {
            self.spin = Some(now + SPIN_STEP);
            self.redraw_soon();
        }
    }

    /// The step of the spinners at `now`.
    fn spinner(&self, now: Instant) -> usize {
        let steps = now.saturating_duration_since(self.started).as_millis() / SPIN_STEP.as_millis();
        usize::try_from(steps % querion_ui::SPINNER_STEPS as u128).unwrap_or_default()
    }

    /// Exits for a pending quit once no save runs, unless it is not
    /// forced and documents are still modified, which cancels it.
    fn settle_quit(&mut self, event_loop: &ActiveEventLoop) {
        let Some(force) = self.quitting else {
            return;
        };
        match self.disk.quit_step(&self.editor, force) {
            QuitStep::Wait => {}
            QuitStep::Exit => self.exit(event_loop),
            QuitStep::Cancel(names) => {
                let message = format!("not quit: {names} not saved");
                info!("{message}");
                self.quitting = None;
                self.editor.set_message(message);
                self.redraw_soon();
            }
        }
    }

    fn exit(&mut self, event_loop: &ActiveEventLoop) {
        info!("quit");
        self.quit_write = self.saver.quit(&self.editor);
        self.quitting = None;
        self.running = None;
        event_loop.exit();
    }

    /// Closing the window asks as `:quit-all` does; closing it again
    /// while that question is open or a quit waits for saves exits at
    /// once.
    fn close_requested(&mut self, event_loop: &ActiveEventLoop) {
        let asking = self.editor.prompt().is_some_and(|prompt| {
            matches!(
                prompt.kind(),
                PromptKind::Quit { .. }
                    | PromptKind::DatabaseRollback(querion_editor::RollbackThen::Quit)
            )
        });
        if asking || self.quitting.is_some() {
            warn!("window closed again, quitting without waiting");
            self.exit(event_loop);
            return;
        }
        let now = Instant::now();
        if let Err(error) = self.editor.run_typed("quit-all", now) {
            warn!("quit: {error}");
            self.editor.set_message(error.to_string());
        }
        self.after_input(now);
    }

    /// Finds the hits of a search on a worker; one that cannot start lets
    /// the waiting one try.
    fn start_find(&mut self, job: FindJob) {
        let mut next = Some(job);
        while let Some(job) = next.take() {
            let panicked = job.clone();
            let started = self.workers.blocking(
                move || Outcome::Found(job.run()),
                move |message| Outcome::Found(panicked.done(Err(message))),
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.finder.finished();
                }
            }
        }
    }

    /// Parses on a worker; one that cannot start lets the waiting one
    /// of the same document text try.
    fn start_parse(&mut self, job: ParseJob) {
        let mut next = Some(job);
        while let Some(job) = next.take() {
            let document = job.document;
            let panicked = job.clone();
            let started = self.workers.blocking(
                move || Outcome::Parsed(job.run()),
                move |message| Outcome::Parsed(panicked.done(Err(message))),
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.parses.finished(document);
                }
            }
        }
    }

    fn start_save(&mut self, job: SaveJob) {
        let unstarted = job.clone();
        let panicked = job.clone();
        let name = activity::name(&job.path);
        let shown = self.loader.start(self.saves.wait.label(&name));
        self.saves
            .running
            .insert(job.document, (name, shown.handle()));
        let started = self.workers.blocking_held(
            shown,
            move || Outcome::Saved(job.run()),
            move |message| Outcome::Saved(panicked.done(failure(message))),
        );
        if let Err(message) = started {
            let done = unstarted.done(failure(message));
            self.saves.running.remove(&done.document);
            if let Some(next) = self.disk.saved(&mut self.editor, done) {
                self.start_save(next);
            }
        }
    }

    /// Compares the open files with the disk on a worker.
    fn check_files(&self) {
        let checks = self.disk.checks(&self.editor);
        if checks.is_empty() {
            return;
        }
        let started = self.workers.blocking_held(
            self.loader.start("checking open files"),
            move || Outcome::Checked(disk::check(checks)),
            |_| Outcome::Checked(Vec::new()),
        );
        if let Err(message) = started {
            warn!("{message}");
        }
    }

    fn key(&mut self, event: &KeyEvent, now: Instant) {
        let Some(press) = keys::press(
            &event.logical_key,
            event.physical_key,
            event.text.as_deref(),
            self.modifiers,
        ) else {
            return;
        };
        if let Err(error) = self.editor.key(&press, now) {
            warn!("{}: {error}", press.key);
            self.editor.set_message(error.to_string());
        }
    }

    /// What the last frame has under the pointer.
    fn hit(&self) -> Hit {
        match (&self.text, self.pointer.at) {
            (Some(text), Some(at)) => self.compositor.hit(&self.editor, text, at),
            _ => Hit::None,
        }
    }

    fn report(&mut self, result: Result<bool, EditorError>) -> bool {
        result.unwrap_or_else(|error| {
            warn!("pointer: {error}");
            self.editor.set_message(error.to_string());
            true
        })
    }

    fn set_shape(&mut self, shape: Shape) {
        if shape != self.pointer.shape
            && let Some(running) = &self.running
        {
            running.window.set_cursor(match shape {
                Shape::Arrow => CursorIcon::Default,
                Shape::Text => CursorIcon::Text,
                Shape::ColumnResize => CursorIcon::ColResize,
                Shape::RowResize => CursorIcon::RowResize,
            });
            self.pointer.shape = shape;
        }
    }

    fn pointer_moved(&mut self, at: (f32, f32), now: Instant) {
        self.pointer.at = Some(at);
        let Some(held) = self.pointer.held else {
            let hit = self.hit();
            self.set_shape(match hit {
                Hit::Text { .. } => Shape::Text,
                Hit::DockEdge {
                    side: DockSide::Bottom,
                } => Shape::RowResize,
                Hit::DockEdge { .. } => Shape::ColumnResize,
                _ => Shape::Arrow,
            });
            if let Hit::Dashboard { row: Some(row) } = hit
                && self.editor.hover_dashboard(row)
            {
                self.redraw_soon();
            }
            return;
        };
        if self.drag(held, at) {
            self.after_input(now);
        }
        self.pointer.autoscroll = match held {
            Held::Text { view, .. }
                if self.past_text(view, at).is_some() || self.past_side(view, at).is_some() =>
            {
                self.pointer.autoscroll.or(Some(now))
            }
            Held::Text { .. } | Held::Thumb { .. } | Held::HThumb { .. } | Held::Edge { .. } => {
                None
            }
        };
    }

    /// The held drag follows the pointer at `at`.
    fn drag(&mut self, held: Held, at: (f32, f32)) -> bool {
        let Some(text) = &self.text else {
            return false;
        };
        match held {
            Held::Text { view, .. } => {
                let Some(pos) = self.compositor.text_at(&self.editor, text, view, at) else {
                    return false;
                };
                if let Ok(v) = self.editor.view(view)
                    && let Ok(doc) = self.editor.document(v.document())
                {
                    let column = grapheme_column(doc.text().slice(..), pos);
                    self.pointer.held = Some(Held::Text { view, column });
                }
                let dragged = self.editor.drag(view, pos);
                self.report(dragged)
            }
            Held::Thumb { view, grab } => {
                let Some(top) = self.compositor.scrollbar_top(view, at.1, grab) else {
                    return false;
                };
                let scrolled = self.editor.scroll_view_to(view, top);
                self.report(scrolled)
            }
            Held::HThumb { view, grab } => {
                let Some(left) = self.compositor.scrollbar_left(view, at.0, grab) else {
                    return false;
                };
                let scrolled = self.editor.scroll_view_x_to(view, left);
                self.report(scrolled)
            }
            Held::Edge { side } => self
                .compositor
                .dock_cells_at(text, side, at)
                .is_some_and(|cells| self.editor.resize_dock(side, cells)),
        }
    }

    /// The start of `line` in the view's text, its end past the last line.
    fn line_start(&self, view: querion_editor::ViewId, line: usize) -> Option<usize> {
        let v = self.editor.view(view).ok()?;
        let text = self.editor.document(v.document()).ok()?.text();
        Some(if line < text.len_lines() {
            text.line_to_char(line)
        } else {
            text.len_chars()
        })
    }

    /// How far above (negative) or below the view's text the pointer is.
    fn past_text(&self, view: querion_editor::ViewId, (_, y): (f32, f32)) -> Option<f32> {
        let area = self.compositor.text_area(view)?;
        if y < area.y {
            Some(y - area.y)
        } else if y >= area.y + area.height {
            Some(y - (area.y + area.height) + 1.0)
        } else {
            None
        }
    }

    /// How far left (negative) or right of the view's text the pointer
    /// is.
    fn past_side(&self, view: querion_editor::ViewId, (x, _): (f32, f32)) -> Option<f32> {
        let area = self.compositor.text_area(view)?;
        if x < area.x {
            Some(x - area.x)
        } else if x >= area.x + area.width {
            Some(x - (area.x + area.width) + 1.0)
        } else {
            None
        }
    }

    /// One autoscroll step when it is due: lines past the top or bottom,
    /// cells past the left or right edge.
    fn autoscroll(&mut self, now: Instant) {
        let (Some(due), Some(Held::Text { view, column }), Some(at)) =
            (self.pointer.autoscroll, self.pointer.held, self.pointer.at)
        else {
            self.pointer.autoscroll = None;
            return;
        };
        if now < due {
            return;
        }
        let (past, side) = (self.past_text(view, at), self.past_side(view, at));
        if past.is_none() && side.is_none() {
            self.pointer.autoscroll = None;
            return;
        }
        let (line_height, cell) = self.text.as_ref().map_or((0.0, 0.0), |text| {
            (text.settings().line_height, text.cell_width())
        });
        let mut changed = false;
        if let Some(side) = side {
            #[allow(clippy::cast_precision_loss)]
            let cells = mouse::autoscroll_lines(side.abs(), cell) as f32;
            let dx = cells * cell * side.signum();
            let scrolled = self.editor.scroll_view_x(view, dx);
            changed |= self.report(scrolled);
        }
        if let Some(past) = past {
            let lines = mouse::autoscroll_lines(past.abs(), line_height);
            #[allow(clippy::cast_possible_wrap)]
            let lines = if past < 0.0 {
                -(lines as isize)
            } else {
                lines as isize
            };
            let dragged = self.editor.drag_lines(view, lines, column);
            changed |= self.report(dragged);
        } else if let Some(text) = &self.text
            && let Some(pos) = self.compositor.text_at(&self.editor, text, view, at)
        {
            let dragged = self.editor.drag(view, pos);
            changed |= self.report(dragged);
        }
        if changed {
            self.after_input(now);
        }
        self.pointer.autoscroll = Some(now + mouse::AUTOSCROLL_STEP);
    }

    fn pointer_button(&mut self, button: MouseButton, state: ElementState, now: Instant) {
        if !self.pointer_on {
            return;
        }
        if state == ElementState::Released {
            if button == MouseButton::Left && self.pointer.held.take().is_some() {
                self.pointer.autoscroll = None;
                self.editor.release();
                self.after_input(now);
            }
            return;
        }
        let Some(at) = self.pointer.at else {
            return;
        };
        let count = self.pointer.clicks.press(now, at, button);
        let hit = self.hit();
        let closed = self.editor.popups().is_open();
        self.editor.close_popups();
        let changed = closed
            | match button {
                MouseButton::Left => self.left_press(hit, count, now),
                MouseButton::Middle => match hit {
                    Hit::Tab { document } => {
                        let closed = self.editor.close_tab(document);
                        self.report(closed)
                    }
                    _ => false,
                },
                _ => false,
            };
        if changed {
            self.after_input(now);
        }
    }

    fn left_press(&mut self, hit: Hit, count: u32, now: Instant) -> bool {
        if self.editor.picker().is_some() {
            let result = match hit {
                Hit::Picker { row: Some(row) } => self.editor.click_picker(row, count, now),
                Hit::Picker { row: None } => Ok(false),
                _ => {
                    self.editor.close_picker();
                    Ok(true)
                }
            };
            return self.report(result);
        }
        let kind = mouse::click_kind(self.modifiers);
        let (result, held) = match hit {
            Hit::Text { view, pos } => (
                self.editor.click(view, pos, Unit::of_clicks(count), kind),
                Some(Held::Text { view, column: 0 }),
            ),
            Hit::Gutter { view, line } => (
                self.editor.click_line(view, line, kind),
                Some(Held::Text { view, column: 0 }),
            ),
            Hit::Virtual { view, line, .. } => (
                self.line_start(view, line).map_or(Ok(false), |pos| {
                    self.editor.click(view, pos, Unit::Grapheme, kind)
                }),
                Some(Held::Text { view, column: 0 }),
            ),
            Hit::Scrollbar { view, part } => {
                let (result, grab) = match part {
                    Bar::Thumb { grab } => (Ok(false), grab),
                    Bar::Track { top, grab } => (self.editor.scroll_view_to(view, top), grab),
                };
                (result, Some(Held::Thumb { view, grab }))
            }
            Hit::HScrollbar { view, part } => {
                let (result, grab) = match part {
                    HBar::Thumb { grab } => (Ok(false), grab),
                    HBar::Track { left, grab } => (self.editor.scroll_view_x_to(view, left), grab),
                };
                (result, Some(Held::HThumb { view, grab }))
            }
            Hit::Status { view } => (self.editor.click_status(view), None),
            Hit::Tab { document } | Hit::TabEdge { document, .. } => {
                (self.editor.click_tab(document), None)
            }
            Hit::Dashboard { row: Some(row) } => (self.editor.click_dashboard(row, now), None),
            Hit::Panel { side, row } => (self.editor.click_panel(side, row, count), None),
            Hit::PanelTab { panel, .. } => (Ok(self.editor.click_panel_tab(panel)), None),
            Hit::DockEdge { side } => (Ok(false), Some(Held::Edge { side })),
            Hit::Minibuffer
            | Hit::Picker { .. }
            | Hit::Popup
            | Hit::Dashboard { row: None }
            | Hit::None => (Ok(false), None),
        };
        let keep = match result {
            Ok(true) => true,
            Ok(false) => matches!(
                held,
                Some(Held::Thumb { .. } | Held::HThumb { .. } | Held::Edge { .. })
            ),
            Err(_) => false,
        };
        if keep {
            self.pointer.held = held;
        }
        self.report(result)
    }

    fn pointer_wheel(&mut self, delta: MouseScrollDelta, now: Instant) {
        if !self.pointer_on {
            return;
        }
        match self.hit() {
            Hit::Popup => {
                self.popup_wheel(delta, now);
                return;
            }
            Hit::Picker { .. } => {
                self.picker_wheel(delta, now);
                return;
            }
            Hit::Panel { side, .. } | Hit::PanelTab { side, .. } => {
                self.panel_wheel(side, delta, now);
                return;
            }
            _ => {}
        }
        let (Hit::Text { view, .. }
        | Hit::Gutter { view, .. }
        | Hit::Virtual { view, .. }
        | Hit::Scrollbar { view, .. }
        | Hit::HScrollbar { view, .. }
        | Hit::Status { view }) = self.hit()
        else {
            return;
        };
        let (Some(text), Some(running)) = (&self.text, &self.running) else {
            return;
        };
        let line_height = text.settings().line_height;
        let cell = text.cell_width();
        let scale = running.scale;
        let editor = &self.editor;
        self.pointer.wheel.keep(|view| editor.view(view).is_ok());
        let shift = self.modifiers.shift_key();
        let dx = self
            .pointer
            .wheel
            .pixels(view, delta, shift, self.scroll_lines, cell, scale);
        let notch = matches!(delta, MouseScrollDelta::LineDelta(..));
        let lines = if shift && notch {
            0
        } else {
            self.pointer
                .wheel
                .lines(view, delta, self.scroll_lines, line_height, scale)
        };
        let mut changed = false;
        if dx != 0.0 {
            let scrolled = self.editor.scroll_view_x(view, dx);
            changed |= self.report(scrolled);
        }
        if lines != 0 {
            let scrolled = self.editor.scroll_view(view, lines);
            changed |= self.report(scrolled);
        }
        if changed {
            self.after_input(now);
        }
    }

    /// The wheel over the picker scrolls its list, in steps of the
    /// focused view's wheel count.
    fn picker_wheel(&mut self, delta: MouseScrollDelta, now: Instant) {
        let (Some(text), Some(running)) = (&self.text, &self.running) else {
            return;
        };
        let line_height = text.settings().line_height;
        let scale = running.scale;
        let view = self.editor.focused();
        let lines = self
            .pointer
            .wheel
            .lines(view, delta, self.scroll_lines, line_height, scale);
        let scrolled = lines != 0 && self.editor.scroll_picker(lines);
        if scrolled {
            self.after_input(now);
        }
    }

    /// The wheel over a dock scrolls its rows, in steps of the focused
    /// view's wheel count.
    fn panel_wheel(&mut self, side: DockSide, delta: MouseScrollDelta, now: Instant) {
        let (Some(text), Some(running)) = (&self.text, &self.running) else {
            return;
        };
        let line_height = text.settings().line_height;
        let scale = running.scale;
        let view = self.editor.focused();
        let lines = self
            .pointer
            .wheel
            .lines(view, delta, self.scroll_lines, line_height, scale);
        if lines != 0 && self.editor.scroll_panel(side, lines) {
            self.after_input(now);
        }
    }

    /// The wheel over a popup scrolls it, in steps of the focused view's
    /// wheel count.
    fn popup_wheel(&mut self, delta: MouseScrollDelta, now: Instant) {
        let (Some(text), Some(running)) = (&self.text, &self.running) else {
            return;
        };
        let line_height = text.settings().line_height;
        let scale = running.scale;
        let view = self.editor.focused();
        let lines = self
            .pointer
            .wheel
            .lines(view, delta, self.scroll_lines, line_height, scale);
        if lines != 0 && self.editor.scroll_popup(lines) {
            self.after_input(now);
        }
    }

    fn after_input(&mut self, now: Instant) {
        self.editor.settle_dashboard();
        self.requests();
        self.check_walk();
        self.recovery.sync(&self.editor, now, true);
        self.saver.input(now);
        self.key_at.get_or_insert(now);
        self.blink.on_input(now);
        let Some(running) = &self.running else {
            return;
        };
        let prompting = self
            .editor
            .prompt()
            .is_some_and(|prompt| ime_prompt(prompt.kind()));
        let panel_filtering = match self.editor.focused_on() {
            Focus::Panel(id) => self
                .editor
                .panel(id)
                .is_some_and(|panel| panel.list().is_filtering()),
            Focus::View(_) => false,
        };
        let allowed = self.editor.mode() == Mode::Insert
            || prompting
            || panel_filtering
            || self.editor.picker().is_some();
        if allowed != self.ime.allowed {
            running.window.set_ime_allowed(allowed);
            self.ime = ImeState {
                allowed,
                area: None,
            };
        }
        self.redraw_soon();
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let start = Instant::now();
        let cursor_visible = self.blink.visible();
        let spinner = self.spinner(start);
        let Some(input) = self.frame_input(cursor_visible, spinner) else {
            return;
        };
        self.sync_logo(input);
        let (Some(running), Some(text), Some(gpu)) = (&mut self.running, &mut self.text, &self.gpu)
        else {
            return;
        };
        let size = running.surface.size();
        let scale = running.scale;
        for (side, rows, columns) in self.compositor.dock_sizes(&self.editor, text, input) {
            self.editor.set_dock_size(side, rows, columns);
        }
        for PaneViewport {
            view,
            rows,
            columns,
            width,
        } in self.compositor.viewports(&self.editor, text, input)
        {
            if let Err(error) = self.editor.set_view_size(view, rows, columns) {
                warn!("{error}");
            }
            if let Err(error) = self.editor.set_view_width(view, width) {
                warn!("{error}");
            }
        }
        if let Some(rows) = self.compositor.picker_rows(&self.editor, text, input) {
            self.editor.set_picker_room(rows);
        }
        if let Some((columns, rows)) = self.compositor.popup_size(&self.editor, text, input) {
            self.editor.set_popup_size(columns, rows);
        }
        self.compositor.shape(&self.editor, text, input);
        for (view, measured) in self.compositor.follows(&self.editor, text) {
            if let Err(error) = self.editor.follow_x(view, measured) {
                warn!("{error}");
            }
        }
        let scene = self.compositor.render(&self.editor, text);
        let caret = self.compositor.caret();
        if self.ime.allowed
            && caret != self.ime.area
            && let Some(rect) = caret
        {
            running.window.set_ime_cursor_area(
                LogicalPosition::new(rect.x, rect.y),
                LogicalSize::new(rect.width, rect.height),
            );
            self.ime.area = caret;
        }
        let stats = self.compositor.stats();
        let prepared = running
            .renderer
            .prepare(gpu, text, &scene, Viewport { size, scale });
        if stats.shaped > 0 {
            debug!(
                "top line {}: shaped {} lines ({} cached, {} evicted), {} lines in the cache, {} glyphs",
                self.editor.focused_view().top(),
                stats.shaped,
                stats.hits,
                stats.evicted,
                text.cached_lines(),
                running.renderer.glyphs()
            );
        }
        let window = &running.window;
        let renderer = &running.renderer;
        let mut render_result = Ok(());
        let drawn = running.surface.draw(
            gpu,
            scene.background,
            |pass| render_result = renderer.render(pass),
            || window.pre_present_notify(),
        );
        if let Err(error) = prepared.and(render_result) {
            warn!("{error}");
        }
        match drawn {
            Ok(Drawn::Presented) => self.presented(),
            Ok(Drawn::Skipped) => {}
            Ok(Drawn::Retry) => window.request_redraw(),
            Err(error) => self.fail(event_loop, error.to_string()),
        }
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
        self.recovery.sync(&self.editor, Instant::now(), false);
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
                    #[allow(clippy::cast_possible_truncation)]
                    let scale = scale_factor as f32;
                    running.scale = scale;
                    let size = running.window.inner_size();
                    running.surface.resize(gpu, (size.width, size.height));
                    running.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(running) = &self.running {
                    let at = mouse::logical(position, running.scale);
                    self.pointer_moved(at, Instant::now());
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.pointer.held.is_none() {
                    self.pointer.at = None;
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
        let paste = self.paste_deadline.map(|(_, at)| at);
        let deadline = [
            self.blink.next_deadline(),
            paste,
            self.recovery.deadline(),
            self.saver.deadline(),
            self.editor.deadline(),
            self.spin,
            self.editor.activity_deadline(now),
            self.pointer.autoscroll,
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
mod tests {
    use super::*;
    use querion_core::Rope;

    #[test]
    fn the_input_method_takes_text_prompts_only() {
        use querion_editor::SearchKind;

        for kind in [
            PromptKind::Command,
            PromptKind::Search(SearchKind::Forward),
            PromptKind::Answer,
        ] {
            assert!(ime_prompt(&kind), "{kind:?}");
        }
        for kind in [
            PromptKind::Quit { save: true },
            PromptKind::Recover,
            PromptKind::Secret,
            PromptKind::FormSecret(querion_editor::FormSecret::Url),
            PromptKind::KeepPassword,
            PromptKind::ForgetPassword(querion_db_protocol::KeyringItem::default()),
        ] {
            assert!(!ime_prompt(&kind), "{kind:?}");
        }
    }

    #[test]
    fn line_height_is_the_font_size_times_the_factor() {
        for (size, factor, height) in [
            (11.5, 1.2, 14.0),
            (14.0, 1.2, 17.0),
            (6.0, 1.2, 7.0),
            (72.0, 1.2, 86.0),
            (11.5, 1.4, 16.0),
            (11.5, 2.0, 23.0),
            (6.0, 1.0, 6.0),
        ] {
            assert!(
                (line_height(size, factor) - height).abs() < f32::EPSILON,
                "{size} × {factor}"
            );
        }
    }

    #[test]
    fn config_maps_to_text_settings() {
        let config = Config {
            font_family: "Iosevka".to_owned(),
            font_size: 16.0,
            ligatures: false,
            ..Config::defaults()
        };
        assert_eq!(
            text_settings(&config),
            TextSettings {
                family: "Iosevka".to_owned(),
                font_size: 16.0,
                line_height: 19.0,
                tab_width: TAB_WIDTH,
                ligatures: false,
            }
        );
        assert!(text_settings(&Config::defaults()).ligatures);
        assert!((text_settings(&Config::defaults()).line_height - 14.0).abs() < f32::EPSILON);
        let tall = Config {
            line_height: 1.5,
            ..config
        };
        assert!((text_settings(&tall).line_height - 24.0).abs() < f32::EPSILON);
    }

    #[test]
    fn default_colors_are_the_default_theme() {
        assert_eq!(
            theme(&Colors::default(), &BTreeMap::new()),
            Theme::default()
        );
        let defaults = Settings::defaults();
        assert_eq!(
            theme(&defaults.config.colors, &BTreeMap::new()),
            Theme::default()
        );
    }

    #[test]
    fn inline_diagnostics_come_from_the_config_and_reload_keeps_the_toggle() {
        let mut editor = Editor::with_builtin_commands();
        let mut config = Config::defaults();
        apply_settings(&mut editor, &config);
        assert_eq!(editor.inline_diagnostics(), InlineDiagnostics::default());
        config.diagnostics = querion_config::Diagnostics {
            cursor_line: Threshold::Hint,
            other_lines: Threshold::Error,
            end_of_line: Threshold::Off,
        };
        editor.set_inline_diagnostics_shown(false);
        apply_settings(&mut editor, &config);
        assert_eq!(
            editor.inline_diagnostics(),
            InlineDiagnostics {
                cursor_line: Some(Severity::Hint),
                other_lines: Some(Severity::Error),
                end_of_line: None,
            }
        );
        assert!(!editor.inline_diagnostics_shown());
        config.diagnostics.other_lines = Threshold::Info;
        config.diagnostics.cursor_line = Threshold::Warning;
        assert_eq!(
            inline_diagnostics(&config).other_lines,
            Some(Severity::Info)
        );
        assert_eq!(
            inline_diagnostics(&config).cursor_line,
            Some(Severity::Warning)
        );
    }

    #[test]
    fn panel_settings_come_from_the_config() {
        assert_eq!(
            panel_settings(&Config::defaults()),
            PanelSettings::default()
        );
        let config = Config {
            panels: querion_config::Panels {
                left_size: 20,
                right_size: 50,
                bottom_size: 8,
                database: PanelDock::Bottom,
            },
            ..Config::defaults()
        };
        assert_eq!(
            panel_settings(&config),
            PanelSettings {
                left_size: 20,
                right_size: 50,
                bottom_size: 8,
                database: DockSide::Bottom,
            }
        );
    }

    #[test]
    fn drawing_options_come_from_the_config() {
        assert_eq!(options(&Config::defaults()), Options::default());
        let config = Config {
            line_numbers: LineNumbers::Relative,
            tab_bar: TabBar::Always,
            ..Config::defaults()
        };
        assert_eq!(
            options(&config),
            Options {
                line_numbers: UiLineNumbers::Relative,
                tab_bar: TabBarMode::Always,
                picker_hints: true,
                icons: true,
            }
        );
        let config = Config {
            line_numbers: LineNumbers::Off,
            tab_bar: TabBar::Never,
            picker_hints: false,
            icons: false,
            ..Config::defaults()
        };
        assert_eq!(
            options(&config),
            Options {
                line_numbers: UiLineNumbers::Off,
                tab_bar: TabBarMode::Never,
                picker_hints: false,
                icons: false,
            }
        );
        assert_eq!(
            options(&Config {
                tab_bar: TabBar::Multiple,
                line_numbers: LineNumbers::Absolute,
                ..Config::defaults()
            }),
            Options::default()
        );
    }

    #[test]
    fn syntax_styles_map_by_name() {
        let syntax = BTreeMap::from([
            (
                "keyword".to_owned(),
                querion_config::SyntaxStyle::from(Color::rgba(1, 2, 3, 4)),
            ),
            (
                "constant".to_owned(),
                querion_config::SyntaxStyle {
                    color: None,
                    bold: true,
                    italic: true,
                },
            ),
        ]);
        let theme = theme(&Colors::default(), &syntax);
        assert_eq!(
            theme.syntax_style("keyword.control"),
            Some(querion_ui::SyntaxStyle::from(Rgba::new(1, 2, 3, 4)))
        );
        assert_eq!(
            theme.syntax_style("constant"),
            Some(querion_ui::SyntaxStyle {
                color: None,
                bold: true,
                italic: true,
            })
        );
        assert_eq!(theme.syntax.len(), 2);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn each_color_maps_to_its_theme_field() {
        let colors = Colors {
            background: Color::rgba(1, 0, 0, 1),
            foreground: Color::rgba(2, 0, 0, 2),
            current_line: Color::rgba(3, 0, 0, 3),
            selection: Color::rgba(4, 0, 0, 4),
            search_hit: Color::rgba(9, 0, 0, 9),
            cursor: Color::rgba(5, 0, 0, 5),
            secondary_cursor: Color::rgba(6, 0, 0, 6),
            status_background: Color::rgba(7, 0, 0, 7),
            status_foreground: Color::rgba(8, 0, 0, 8),
            status_inactive_foreground: Color::rgba(16, 0, 0, 16),
            separator: Color::rgba(17, 0, 0, 17),
            border: Color::rgba(66, 0, 0, 66),
            error: Color::rgba(10, 0, 0, 10),
            warning: Color::rgba(11, 0, 0, 11),
            info: Color::rgba(12, 0, 0, 12),
            hint: Color::rgba(13, 0, 0, 13),
            picker_background: Color::rgba(14, 0, 0, 14),
            picker_match: Color::rgba(15, 0, 0, 15),
            gutter_background: Color::rgba(65, 0, 0, 65),
            line_number: Color::rgba(18, 0, 0, 18),
            line_number_current: Color::rgba(19, 0, 0, 19),
            scrollbar: Color::rgba(21, 0, 0, 21),
            scrollbar_focused: Color::rgba(22, 0, 0, 22),
            scrollbar_hit: Color::rgba(23, 0, 0, 23),
            popup_background: Color::rgba(24, 0, 0, 24),
            panel_background: Color::rgba(32, 0, 0, 32),
            file_icon: Color::rgba(67, 0, 0, 67),
            file_icon_config: Color::rgba(68, 0, 0, 68),
            file_icon_json: Color::rgba(69, 0, 0, 69),
        };
        assert_eq!(
            theme(&colors, &BTreeMap::new()),
            Theme {
                background: Rgba::new(1, 0, 0, 1),
                foreground: Rgba::new(2, 0, 0, 2),
                current_line: Rgba::new(3, 0, 0, 3),
                selection: Rgba::new(4, 0, 0, 4),
                search_hit: Rgba::new(9, 0, 0, 9),
                cursor: Rgba::new(5, 0, 0, 5),
                secondary_cursor: Rgba::new(6, 0, 0, 6),
                status_background: Rgba::new(7, 0, 0, 7),
                status_foreground: Rgba::new(8, 0, 0, 8),
                status_inactive_foreground: Rgba::new(16, 0, 0, 16),
                separator: Rgba::new(17, 0, 0, 17),
                border: Rgba::new(66, 0, 0, 66),
                error: Rgba::new(10, 0, 0, 10),
                warning: Rgba::new(11, 0, 0, 11),
                info: Rgba::new(12, 0, 0, 12),
                hint: Rgba::new(13, 0, 0, 13),
                picker_background: Rgba::new(14, 0, 0, 14),
                picker_match: Rgba::new(15, 0, 0, 15),
                gutter_background: Rgba::new(65, 0, 0, 65),
                line_number: Rgba::new(18, 0, 0, 18),
                line_number_current: Rgba::new(19, 0, 0, 19),
                scrollbar: Rgba::new(21, 0, 0, 21),
                scrollbar_focused: Rgba::new(22, 0, 0, 22),
                scrollbar_hit: Rgba::new(23, 0, 0, 23),
                popup_background: Rgba::new(24, 0, 0, 24),
                panel_background: Rgba::new(32, 0, 0, 32),
                file_icons: std::array::from_fn(|n| {
                    let n = u8::try_from(n).map_or(0, |n| n + 67);
                    Rgba::new(n, 0, 0, n)
                }),
                syntax: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_file_on_the_command_line_is_opened_instead_of_the_dashboard() {
        let editor = Editor::with_builtin_commands();
        let keymap = crate::config_files::builtin_keymap(editor.registry());
        let path = PathBuf::from("/tmp/a.txt");
        let (mut editor, _) =
            start_editor(editor, keymap, Theme::default(), Some(path.clone()), None);
        assert_eq!(editor.focused_document().text().len_chars(), 0);
        assert_eq!(
            editor.take_requests(),
            [Request::Open {
                path,
                place: Place::Focused
            }]
        );
    }

    #[test]
    fn a_bare_start_shows_the_dashboard_over_an_empty_scratch() {
        let editor = Editor::with_builtin_commands();
        let keymap = crate::config_files::builtin_keymap(editor.registry());
        let (mut editor, compositor) = start_editor(editor, keymap, Theme::default(), None, None);
        assert!(editor.dashboard().is_some());
        assert_eq!(editor.take_requests(), Vec::new());
        assert_eq!(compositor.theme(), &Theme::default());
        assert!(!editor.keymap().is_empty());
        assert_eq!(editor.documents().count(), 1);
        assert_eq!(editor.layout().leaves(), [editor.focused()]);
        let document = editor.focused_document();
        assert!(document.path().is_none());
        assert_eq!(document.text().len_chars(), 0);
    }

    fn saved_workspace(path: &str) -> Workspace {
        let mut saved = Editor::with_builtin_commands();
        saved.set_working_dir(PathBuf::from("/p"));
        saved.open_file(
            PathBuf::from(path),
            querion_editor::FileText::new(Rope::from_str("a\n")),
            Place::Focused,
        );
        saved.session().unwrap_or_else(|| panic!("no workspace"))
    }

    #[test]
    fn a_workspace_is_restored_instead_of_the_dashboard() {
        let editor = Editor::with_builtin_commands();
        let keymap = crate::config_files::builtin_keymap(editor.registry());
        let workspace = saved_workspace("/p/a.txt");
        let (mut editor, _) = start_editor(editor, keymap, Theme::default(), None, Some(workspace));
        assert!(editor.is_restoring());
        assert_eq!(editor.focused_document().text().len_chars(), 0);
        assert_eq!(
            editor.take_requests(),
            [Request::Open {
                path: PathBuf::from("/p/a.txt"),
                place: Place::Restored
            }]
        );
    }

    #[test]
    fn a_file_on_the_command_line_wins_over_the_workspace() {
        let editor = Editor::with_builtin_commands();
        let keymap = crate::config_files::builtin_keymap(editor.registry());
        let workspace = saved_workspace("/p/a.txt");
        let path = PathBuf::from("/tmp/b.txt");
        let (mut editor, _) = start_editor(
            editor,
            keymap,
            Theme::default(),
            Some(path.clone()),
            Some(workspace),
        );
        assert!(!editor.is_restoring());
        assert_eq!(
            editor.take_requests(),
            [Request::Open {
                path,
                place: Place::Focused
            }]
        );
    }

    #[test]
    fn a_file_or_a_workspace_shows_no_dashboard() {
        let editor = Editor::with_builtin_commands();
        let keymap = crate::config_files::builtin_keymap(editor.registry());
        let path = PathBuf::from("/tmp/a.txt");
        let (editor, _) = start_editor(editor, keymap, Theme::default(), Some(path), None);
        assert!(editor.dashboard().is_none());
        let editor = Editor::with_builtin_commands();
        let keymap = crate::config_files::builtin_keymap(editor.registry());
        let workspace = saved_workspace("/p/a.txt");
        let (mut editor, _) = start_editor(editor, keymap, Theme::default(), None, Some(workspace));
        assert!(editor.dashboard().is_none());
        editor.take_requests();
        editor.restore_failed(std::path::Path::new("/p/a.txt"));
        assert!(editor.dashboard().is_some());
        assert_eq!(editor.focused_document().text().len_chars(), 0);
    }

    #[test]
    fn present_mode_names() {
        for (text, mode) in [
            ("mailbox", PresentMode::Mailbox),
            ("fifo", PresentMode::Fifo),
            ("FIFO", PresentMode::Fifo),
            ("Mailbox", PresentMode::Mailbox),
        ] {
            assert_eq!(
                parse_present_mode(Some(OsStr::new(text))),
                Ok(Some(mode)),
                "{text}"
            );
        }
    }

    #[test]
    fn present_mode_unset_or_empty_is_none() {
        assert_eq!(parse_present_mode(None), Ok(None));
        assert_eq!(parse_present_mode(Some(OsStr::new(""))), Ok(None));
    }

    #[test]
    fn present_mode_garbage_returns_the_value() {
        assert_eq!(
            parse_present_mode(Some(OsStr::new("immediate"))),
            Err("immediate".to_owned())
        );
    }
}

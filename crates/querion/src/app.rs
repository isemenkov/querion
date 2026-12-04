use std::collections::BTreeMap;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use log::{LevelFilter, debug, info, warn};
use querion_config::{
    Breadcrumbs, Color, Colors, Config, Databases, Languages, LineNumbers, PanelDock, TabBar,
    Threshold,
};
use querion_editor::{
    ChangesBase, CompletionSettings, DockSide, DocumentId, Editor, EditorError, ExplorerMode,
    Focus, InlineDiagnostics, Keymap, Measure, Mode, OperationOutcome, PanelSettings, PasteError,
    PickerId, Place, PreviewFile, ProjectAt, ProjectOpen, PromptKind, Request, SelectionTarget,
    Severity, Unit, Workspace, grapheme_column, hex,
};
use querion_render::{
    Drawn, Gpu, Image, Rect, Renderer, Rgba, TextSettings, TextSystem, Viewport, WindowSurface,
};
use querion_ui::{
    Bar, BreadcrumbsMode, Compositor, DashboardBox, DockPane, FrameInput, HBar, Hit,
    LineNumbers as UiLineNumbers, Minibuffer, Options, Panes, Picker as PickerBox, Popup,
    TabBar as TabBarBox, TabBarMode, Theme, Viewport as PaneViewport,
};
use wayland_client::Connection;
use wgpu::PresentMode;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, AsyncRequestSerial, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
use winit::platform::startup_notify::{WindowAttributesExtStartupNotify, WindowExtStartupNotify};
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::window::{ActivationToken, CursorIcon, Window, WindowId};

use crate::activity::{self, ActivityEvent, Group, Guard, Handle, Loader};
use crate::blink::Blink;
use crate::clipboard::{Clipboard, ClipboardEvent, PASTE_TIMEOUT};
use crate::config_files::{self, Changes, Loaded as ConfigLoaded, Read, Settings};
use crate::config_watch::{self, ConfigKey, Reloads};
use crate::database::{Database, DatabaseDone};
use crate::disk::{self, Checked, Disk, QuitStep, SaveDone, SaveJob};
use crate::file::{self as file_io, Loaded, ReadAs, SaveError};
use crate::file_op::{self, FileOpDone, FileOpJob};
use crate::find::{FindDone, FindJob, Latest};
use crate::git::{Git, GitDone, Runner};
use crate::git_branch::{BranchDone, BranchJobs};
use crate::git_commit::{CommitDone, CommitJobs};
use crate::git_conflict::OperationJobs;
use crate::git_log::{GitLogJobs, LogDone};
use crate::git_reword::{RewordDone, RewordJobs};
use crate::git_status::{StatusDone, StatusJobs};
use crate::git_sync::{SyncDone, SyncJobs};
use crate::grep::{GrepJob, Grepped};
use crate::laravel::{self, Laravel};
use crate::link;
use crate::list_dir::{self, DirListed, ListDir};
use crate::logo::{self, Logo};
use crate::lsp::{Groups, Lsp, LspDone};
use crate::mouse::{self, Held, Pointer, Shape};
use crate::parse::{ParseDone, ParseJob, Parses};
use crate::preview::{PreviewAnswer, PreviewDone, PreviewJob, PreviewWork};
use crate::profile::{FrameSample, JobKind, Profile};
use crate::recovery::{self, OpenDoc, Recovered, Recovery, Restored, Shared, WriteDone};
use crate::remote::{Backend, Remote};
use crate::session::{self, Saver, SessionWrite};
use crate::switch::{Claimed, Next, Switch};
use crate::walk::{FILE_CAP, Listed, RankDone, RankJob, Walk};
use crate::watch::{self, Changed, Watcher};
use crate::words::{Indexes, WordsDone, WordsJob};
use crate::workers::{self, WakeFn, Workers};
use crate::{instance, keys, log_file, paths, project, walk};

mod ssh;

use self::ssh::{RemoteApp, RemoteEvent};

const TAB_WIDTH: u16 = 4;
const WORKER_THREADS: usize = 2;
/// How long one step of a spinner shows.
const SPIN_STEP: Duration = Duration::from_millis(100);
/// How long quitting waits for the language servers to exit before
/// their process groups are killed.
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
        remote,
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
    editor.set_remote(remote.as_ref());
    load_fonts(&workers, config)?;
    let opening = file.is_some();
    let theme = theme(&config.colors, &settings.syntax);
    let (editor, mut compositor) = start_editor(editor, keymap, theme, file, workspace);
    let ui_options = options(config);
    compositor.set_options(ui_options);
    let first = editor.active_window();
    let (git_sync, git_branch, git_conflict, git_reword) = sync_jobs(&groups);
    let loader = {
        let spawner = workers.spawner();
        Loader::new(Arc::new(move |event| {
            spawner.deliver(Outcome::Activity(event));
        }))
    };
    let backend = match remote {
        Some(target) => Backend::Remote(Remote {
            client: ssh::client(&target, groups.clone(), &workers.spawner(), loader.clone()),
            target,
        }),
        None => Backend::Local,
    };
    let host = backend.remote().map(|remote| remote.host().to_owned());
    let laravel = Laravel::new(groups.clone());
    let mut lsp = Lsp::new(groups.clone());
    laravel.configure(&mut lsp, &config.experimental);
    let mut app = App {
        started,
        forced,
        workers,
        text: None,
        gpu: None,
        running: None,
        shown: first,
        parked: BTreeMap::new(),
        focused: first,
        unopened: Vec::new(),
        window_tokens: Vec::new(),
        ui_options,
        blink: Blink::new(Instant::now()),
        editor,
        compositor,
        modifiers: ModifiersState::empty(),
        pointer: Pointer::default(),
        pointer_on: config.mouse,
        scroll_lines: config.scroll_lines,
        ime: ImeState::default(),
        key_at: None,
        profile: Profile::new(),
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
        indexes: Indexes::default(),
        ranker: Latest::default(),
        previewer: Latest::default(),
        preview_stop: (None, Arc::new(AtomicU64::new(0))),
        listings: Listings::default(),
        parses: Parses::default(),
        git: Git::new(groups.clone()),
        git_log: GitLogJobs::new(Runner::new(groups.clone())),
        git_status: StatusJobs::new(Runner::new(groups.clone())),
        git_commit: CommitJobs::new(Runner::new(groups.clone())),
        git_branch,
        git_conflict,
        git_reword,
        git_sync,
        database: Database::new(groups.clone()),
        lsp,
        laravel,
        saver: Saver::new(session),
        quit_write: None,
        activation,
        instance,
        joined_tokens: BTreeMap::new(),
        launch: None,
        switch: Switch::default(),
        logo: Logo::default(),
        config: config_state,
        backend,
        remote: RemoteApp::default(),
        restoring: loader.group(activity::restored(host)),
        loader,
        followed: Followed::default(),
        saves: Saves::default(),
        spin: None,
    };
    app.share_loader();
    app.start_remote();
    app.lsp
        .set_snippets(app.editor.experiment(querion_editor::snippet::EXPERIMENT));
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
/// in the state dir, the workspace read to restore, the language
/// servers' process groups the panic hook kills, and the activation
/// token the window takes the focus with.
#[derive(Debug)]
pub(crate) struct StateFiles {
    pub(crate) log: Option<PathBuf>,
    pub(crate) recovery: Option<Arc<Shared>>,
    pub(crate) groups: Groups,
    pub(crate) session: Option<session::Files>,
    pub(crate) workspace: Option<Workspace>,
    pub(crate) activation: Option<ActivationToken>,
    /// The socket other starts in the project hand their files to.
    pub(crate) instance: Option<crate::instance::Listening>,
    /// The `ssh://` target of a remote Querion.
    pub(crate) remote: Option<querion_remote::Target>,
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
/// The push, pull and fetch jobs, with this program as their askpass
/// and its sockets in the runtime dir; when that cannot be made, nothing
/// can be asked. Then the branch jobs and the continue and abort jobs,
/// refused while a sync runs.
fn sync_jobs(groups: &Groups) -> (SyncJobs, BranchJobs, OperationJobs, RewordJobs) {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    let sockets = match crate::askpass::socket_dir(runtime.as_deref(), rustix::process::getuid()) {
        Ok(dir) => Some(dir),
        Err(err) => {
            warn!("no directory for askpass sockets: {err}");
            None
        }
    };
    let sync = SyncJobs::new(
        Runner::new(groups.clone()).untimed(),
        std::env::current_exe().ok(),
        sockets,
    );
    let branch = BranchJobs::new(Runner::new(groups.clone()).untimed(), sync.busy());
    let operation = OperationJobs::new(Runner::new(groups.clone()).untimed(), sync.busy());
    let reword = RewordJobs::new(Runner::new(groups.clone()).untimed(), sync.busy());
    (sync, branch, operation, reword)
}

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
        words: config.word_completion,
        paths: config.path_completion,
        syntax: config.syntax_completion,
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
        picker_group: rgba(colors.picker_group),
        picker_match: rgba(colors.picker_match),
        tree_guide: rgba(colors.tree_guide),
        gutter_background: rgba(colors.gutter_background),
        line_number: rgba(colors.line_number),
        line_number_current: rgba(colors.line_number_current),
        mark: rgba(colors.mark),
        scrollbar: rgba(colors.scrollbar),
        scrollbar_focused: rgba(colors.scrollbar_focused),
        scrollbar_hit: rgba(colors.scrollbar_hit),
        popup_background: rgba(colors.popup_background),
        markup_heading: rgba(colors.markup_heading),
        markup_code: rgba(colors.markup_code),
        markup_link: rgba(colors.markup_link),
        signature_active: rgba(colors.signature_active),
        explorer_dir: rgba(colors.explorer_dir),
        explorer_error: rgba(colors.explorer_error),
        panel_background: rgba(colors.panel_background),
        git_lanes: [
            rgba(colors.git_lane_1),
            rgba(colors.git_lane_2),
            rgba(colors.git_lane_3),
            rgba(colors.git_lane_4),
            rgba(colors.git_lane_5),
            rgba(colors.git_lane_6),
            rgba(colors.git_lane_7),
            rgba(colors.git_lane_8),
        ],
        git_head: rgba(colors.git_head),
        git_branch: rgba(colors.git_branch),
        git_remote: rgba(colors.git_remote),
        git_tag: rgba(colors.git_tag),
        diff_added: rgba(colors.diff_added),
        diff_changed: rgba(colors.diff_changed),
        diff_deleted: rgba(colors.diff_deleted),
        diff_added_background: rgba(colors.diff_added_background),
        diff_added_word: rgba(colors.diff_added_word),
        diff_deleted_background: rgba(colors.diff_deleted_background),
        diff_deleted_word: rgba(colors.diff_deleted_word),
        conflict: rgba(colors.conflict),
        conflict_ours_background: rgba(colors.conflict_ours_background),
        conflict_theirs_background: rgba(colors.conflict_theirs_background),
        conflict_base_background: rgba(colors.conflict_base_background),
        code_blocks: [
            rgba(colors.code_block_1),
            rgba(colors.code_block_2),
            rgba(colors.code_block_3),
            rgba(colors.code_block_4),
        ],
        code_block_scope: rgba(colors.code_block_scope),
        jump_label: rgba(colors.jump_label),
        jump_label_background: rgba(colors.jump_label_background),
        jump_label_preview: rgba(colors.jump_label_preview),
        jump_target: rgba(colors.jump_target),
        snippet_tabstop: rgba(colors.snippet_tabstop),
        inlay_foreground: rgba(colors.inlay_foreground),
        inlay_background: rgba(colors.inlay_background),
        file_icons: [
            rgba(colors.file_icon),
            rgba(colors.file_icon_rust),
            rgba(colors.file_icon_config),
            rgba(colors.file_icon_json),
            rgba(colors.file_icon_markdown),
            rgba(colors.file_icon_shell),
            rgba(colors.file_icon_python),
            rgba(colors.file_icon_javascript),
            rgba(colors.file_icon_typescript),
            rgba(colors.file_icon_vue),
            rgba(colors.file_icon_html),
            rgba(colors.file_icon_css),
            rgba(colors.file_icon_c),
            rgba(colors.file_icon_go),
            rgba(colors.file_icon_lua),
            rgba(colors.file_icon_php),
            rgba(colors.file_icon_git),
            rgba(colors.file_icon_docker),
            rgba(colors.file_icon_make),
            rgba(colors.file_icon_image),
            rgba(colors.file_icon_archive),
            rgba(colors.file_icon_lock),
            rgba(colors.file_icon_license),
        ],
    }
}

/// The `[panels]` settings of `config.toml`.
/// Hands `editor` the settings of `config` it reads.
fn apply_settings(editor: &mut Editor, config: &Config) {
    editor.set_primary_selection(config.primary_selection);
    editor.set_auto_pairs(config.auto_pairs);
    editor.set_soft_wrap(config.soft_wrap);
    editor.set_code_blocks(config.code_blocks);
    editor.set_color_preview(config.color_preview);
    editor.set_breadcrumbs(config.breadcrumbs != Breadcrumbs::Off);
    editor.set_jump_labels(config.jump_labels.clone());
    editor.set_search_labels(config.search_labels);
    editor.set_dashboard_on_last_close(config.dashboard_on_last_close);
    editor.set_auto_format(config.auto_format);
    editor.set_picker_preview(config.picker_preview);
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
        problems: side(panels.problems),
        locations: side(panels.locations),
        database: side(panels.database),
        preview: panels.preview_panel_selection,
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
        breadcrumbs: match config.breadcrumbs {
            Breadcrumbs::Full => BreadcrumbsMode::Full,
            Breadcrumbs::File => BreadcrumbsMode::File,
            Breadcrumbs::Symbols => BreadcrumbsMode::Symbols,
            Breadcrumbs::Off => BreadcrumbsMode::Off,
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
    editor.set_tab_width(TAB_WIDTH);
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
        | PromptKind::SurroundTag(_)
        | PromptKind::Rename
        | PromptKind::Branch
        | PromptKind::SshTarget
        | PromptKind::DatabaseFile
        | PromptKind::Statement(_)
        | PromptKind::Answer
        | PromptKind::ContainerUser
        | PromptKind::ExportPath
        | PromptKind::FormField(_) => true,
        PromptKind::Quit { .. }
        | PromptKind::Recover
        | PromptKind::FileQuestion
        | PromptKind::GitAbort
        | PromptKind::GitDetach { .. }
        | PromptKind::GitReword { .. }
        | PromptKind::Secret
        | PromptKind::FormSecret(_)
        | PromptKind::KeepPassword
        | PromptKind::KeepFormPassword
        | PromptKind::ForgetPassword(_)
        | PromptKind::BindOnly(_)
        | PromptKind::DiscardForm
        | PromptKind::RemoveConnection { .. }
        | PromptKind::DatabaseQuestion
        | PromptKind::DatabaseRollback(_)
        | PromptKind::ExportReplace => false,
    }
}

/// Wakes the event loop to take worker results.
#[derive(Debug, Clone, Copy)]
struct Wake;

/// A document's file read again by `hex_toggle`.
#[derive(Debug)]
struct RereadDone {
    window: querion_editor::WindowId,
    document: DocumentId,
    version: u64,
    path: PathBuf,
    /// `None` for a file over the dump's limit.
    result: io::Result<Option<Loaded>>,
}

/// A finished worker job.
#[derive(Debug)]
enum Outcome {
    Fonts(Result<Box<TextSystem>, String>),
    /// `project` is the root the document records once it opens.
    Opened {
        /// The window the open was asked in.
        window: querion_editor::WindowId,
        /// The switch count when it was asked; an open asked in a project
        /// left since is dropped.
        epoch: u64,
        path: PathBuf,
        place: Place,
        result: io::Result<Loaded>,
        project: Option<PathBuf>,
    },
    Reread(RereadDone),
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
    Words(WordsDone),
    /// A directory's entries for path completion, for `seq`.
    PathListed {
        seq: u64,
        entries: Vec<querion_editor::DirEntry>,
    },
    Listed(Listed),
    Grepped(Grepped),
    DirListed(DirListed),
    Ranked(RankDone),
    Previewed(PreviewDone),
    Parsed(ParseDone),
    /// The outline of a document's tree, for `Request::SyntaxSymbols`.
    Symbols {
        seq: u64,
        symbols: Vec<querion_syntax::SyntaxSymbol>,
    },
    Lsp(LspDone),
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
    /// A project's `.env` read for the connection form `id`, or why not.
    EnvRead {
        id: u64,
        read: Result<querion_editor::Answer, String>,
    },
    SessionWritten(Result<(), String>),
    Logo(querion_editor::WindowId, Result<Image, String>),
    /// The logo resized to a width and height in physical pixels.
    LogoResized(querion_editor::WindowId, (u32, u32), Result<Image, String>),
    /// Another start in the project handed over its files.
    Joined(crate::instance::Joined),
    /// The socket of the project at `root` claimed for a switch; `None`
    /// when the claim failed.
    Claimed {
        root: PathBuf,
        claim: Option<instance::Claim>,
    },
    /// A batch's operations with directory targets resolved.
    FileOpsResolved {
        op: u64,
        ops: Vec<querion_editor::FileOp>,
    },
    FileOps(FileOpDone),
    Git(GitDone),
    GitLog(LogDone),
    GitStatus(StatusDone),
    GitCommit(CommitDone),
    GitReword(RewordDone),
    GitSync(SyncDone),
    GitBranch(BranchDone),
    GitOperation(OperationOutcome),
    Watched(Changed<PathBuf>),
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
    /// The path a location reference shows, for `lines`.
    Located {
        path: Result<String, String>,
        lines: Vec<RangeInclusive<usize>>,
    },
    /// Work that shows started, went on or ended.
    Activity(ActivityEvent),
    /// Whether the browser opener started; `Err` is the message to show.
    LinkOpened(Result<(), String>),
    Remote(RemoteEvent),
    /// The ssh config's hosts, read for the prompt of read `seq`.
    SshHosts {
        seq: u64,
        hosts: Vec<String>,
    },
}

impl From<LogDone> for Outcome {
    fn from(done: LogDone) -> Self {
        Self::GitLog(done)
    }
}

impl From<SyncDone> for Outcome {
    fn from(done: SyncDone) -> Self {
        Self::GitSync(done)
    }
}

impl From<OperationOutcome> for Outcome {
    fn from(outcome: OperationOutcome) -> Self {
        Self::GitOperation(outcome)
    }
}

impl From<BranchDone> for Outcome {
    fn from(done: BranchDone) -> Self {
        Self::GitBranch(done)
    }
}

impl From<RewordDone> for Outcome {
    fn from(done: RewordDone) -> Self {
        Self::GitReword(done)
    }
}

impl From<CommitDone> for Outcome {
    fn from(done: CommitDone) -> Self {
        Self::GitCommit(done)
    }
}

impl From<StatusDone> for Outcome {
    fn from(done: StatusDone) -> Self {
        Self::GitStatus(done)
    }
}

impl From<GitDone> for Outcome {
    fn from(done: GitDone) -> Self {
        Self::Git(done)
    }
}

impl From<Changed<PathBuf>> for Outcome {
    fn from(changed: Changed<PathBuf>) -> Self {
        Self::Watched(changed)
    }
}

impl From<DatabaseDone> for Outcome {
    fn from(done: DatabaseDone) -> Self {
        Self::Database(done)
    }
}

impl From<LspDone> for Outcome {
    fn from(done: LspDone) -> Self {
        Self::Lsp(done)
    }
}

impl From<ClipboardEvent> for Outcome {
    fn from(event: ClipboardEvent) -> Self {
        Self::Clipboard(event)
    }
}

/// The profile row a job's outcome is timed under; `None` for results
/// that are not one job's answer (language servers, file watches, the
/// clipboard's own events).
fn job_kind(outcome: &Outcome) -> Option<JobKind> {
    Some(match outcome {
        Outcome::Fonts(_) => JobKind::Fonts,
        Outcome::Opened { .. } | Outcome::Reread(_) => JobKind::Open,
        Outcome::Saved(_) => JobKind::Save,
        Outcome::Checked(_) => JobKind::Check,
        Outcome::RecoveryWritten(_) => JobKind::RecoveryWrite,
        Outcome::Scanned { .. } => JobKind::RecoveryScan,
        Outcome::Restored(_) => JobKind::RecoveryRestore,
        Outcome::SessionWritten(_) => JobKind::SessionWrite,
        Outcome::Found(_) => JobKind::Find,
        Outcome::Words(_) => JobKind::Words,
        Outcome::Listed(_) => JobKind::ListFiles,
        Outcome::Grepped(_) => JobKind::Grep,
        Outcome::DirListed(_) | Outcome::PathListed { .. } => JobKind::ListDir,
        Outcome::Ranked(_) => JobKind::Rank,
        Outcome::Previewed(_) => JobKind::Preview,
        Outcome::Parsed(_) => JobKind::Parse,
        Outcome::Symbols { .. } => JobKind::Symbols,
        Outcome::FileOpsResolved { .. } | Outcome::FileOps(_) => JobKind::FileOps,
        Outcome::Git(_) => JobKind::Git,
        Outcome::GitStatus(_) => JobKind::GitStatus,
        Outcome::GitLog(_) => JobKind::GitLog,
        Outcome::GitCommit(_) => JobKind::GitCommit,
        Outcome::GitReword(_) => JobKind::GitReword,
        Outcome::GitBranch(_) => JobKind::GitBranch,
        Outcome::GitSync(_) => JobKind::GitSync,
        Outcome::GitOperation(_) => JobKind::GitOperation,
        Outcome::Logo(..) | Outcome::LogoResized(..) => JobKind::Logo,
        Outcome::ConfigRead { .. } | Outcome::ThemeRead { .. } => JobKind::Config,
        Outcome::Clipboard(_)
        | Outcome::Lsp(_)
        | Outcome::Database(_)
        | Outcome::DatabasesMade(_)
        | Outcome::DatabasesEdited { .. }
        | Outcome::ConsoleMade(_)
        | Outcome::ExportPath { .. }
        | Outcome::EnvRead { .. }
        | Outcome::Watched(_)
        | Outcome::ConfigWatched(_)
        | Outcome::Located { .. }
        | Outcome::LinkOpened(_)
        | Outcome::Joined(_)
        | Outcome::Remote(_)
        | Outcome::Activity(_)
        | Outcome::SshHosts { .. }
        | Outcome::Claimed { .. } => {
            return None;
        }
    })
}

#[derive(Debug)]
struct App {
    started: Instant,
    forced: Option<PresentMode>,
    workers: Workers<Outcome>,
    text: Option<TextSystem>,
    /// The device every window draws with, from the first window opened.
    gpu: Option<Gpu>,
    /// The OS window of the editor window `shown`, once open.
    running: Option<Running>,
    /// The editor window whose parts `running`, `compositor`, `pointer`,
    /// `modifiers`, `ime` and `logo` are.
    shown: querion_editor::WindowId,
    /// The parts of the other windows.
    parked: BTreeMap<querion_editor::WindowId, Parts>,
    /// The window with the keyboard focus, or that had it last.
    focused: querion_editor::WindowId,
    /// Editor windows waiting for their OS window, each with the token
    /// it takes the focus with.
    unopened: Vec<(querion_editor::WindowId, Option<ActivationToken>)>,
    /// Activation tokens asked for new windows, until their deadline.
    window_tokens: Vec<(AsyncRequestSerial, querion_editor::WindowId, Instant)>,
    /// How windows are drawn, for the compositor of a new one.
    ui_options: Options,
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
    profile: Profile,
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
    indexes: Indexes,
    ranker: Latest<RankJob>,
    previewer: Latest<PreviewJob>,
    /// The picker of the newest preview asked for, and its generation,
    /// 0 once that picker is gone; a running parse for another one stops.
    preview_stop: (Option<PickerId>, Arc<AtomicU64>),
    /// The running file listing's picker and its stop flag.
    listings: Listings,
    parses: Parses,
    lsp: Lsp,
    laravel: Laravel,
    database: Database,
    git: Git,
    git_log: GitLogJobs,
    git_status: StatusJobs,
    git_commit: CommitJobs,
    git_reword: RewordJobs,
    git_sync: SyncJobs,
    git_branch: BranchJobs,
    git_conflict: OperationJobs,
    saver: Saver,
    /// The session write taken at quit, run once the event loop is gone.
    quit_write: Option<SessionWrite>,
    /// Given to the window when it opens.
    activation: Option<ActivationToken>,
    /// Answers the starts that join this Querion; dropped, its socket goes.
    #[allow(dead_code)]
    instance: Option<crate::instance::Listening>,
    /// The token of each window a joining start asked for.
    joined_tokens: BTreeMap<querion_editor::WindowId, String>,
    /// A Querion to start, or a switch to claim, once the compositor's
    /// token arrives.
    launch: Option<Launch>,
    /// A switch to another project waiting to happen.
    switch: Switch,
    logo: Logo,
    config: ConfigState,
    /// Where the files are: local, or the host of a remote Querion.
    backend: Backend,
    remote: RemoteApp,
    loader: Loader,
    /// The files of a restored session, shown as one activity.
    restoring: Group,
    followed: Followed,
    saves: Saves,
    /// When the shown spinners move on.
    spin: Option<Instant>,
}

/// What shows while the editor waits for it, whatever jobs it takes: a
/// paste, a batch of file operations and a jump in the git log.
#[derive(Debug, Default)]
struct Followed {
    paste: Option<Guard>,
    file_ops: Option<(u64, Guard)>,
    log_jump: Option<Guard>,
}

impl Followed {
    fn follow(slot: &mut Option<Guard>, on: bool, loader: &Loader, label: &str) {
        if !on {
            *slot = None;
        } else if slot.is_none() {
            *slot = Some(loader.start(label));
        }
    }
}

/// What waits for the saves running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SaveWait {
    #[default]
    Nothing,
    Quit,
    Switch,
}

impl SaveWait {
    fn label(self, name: &str) -> String {
        match self {
            Self::Nothing => format!("saving {name}"),
            Self::Quit => format!("quitting once {name} is saved"),
            Self::Switch => format!("switching once {name} is saved"),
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

/// The file listings and the grep searches running, by picker, with
/// what stops each.
#[derive(Debug, Default)]
struct Listings {
    walk: BTreeMap<PickerId, Arc<AtomicBool>>,
    grep: BTreeMap<PickerId, (u64, Arc<AtomicBool>)>,
}

/// A project waiting for the activation token asked for it, until
/// `deadline`, to open `how` it was picked.
#[derive(Debug)]
struct Launch {
    root: PathBuf,
    how: ProjectOpen,
    serial: AsyncRequestSerial,
    deadline: Instant,
    shown: Guard,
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

/// What a window that is not the shown one keeps.
#[derive(Debug)]
struct Parts {
    running: Option<Running>,
    compositor: Compositor,
    pointer: Pointer,
    modifiers: ModifiersState,
    ime: ImeState,
    logo: Logo,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, message: String) {
        self.fatal.get_or_insert(message);
        self.running = None;
        self.parked.clear();
        event_loop.exit();
    }

    fn open(
        &mut self,
        event_loop: &ActiveEventLoop,
        token: Option<ActivationToken>,
    ) -> Result<Running, String> {
        let mut attributes = Window::default_attributes()
            .with_title(self.title())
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

    /// Opens the OS windows of the editor windows waiting for one; one
    /// that cannot open closes its editor window, or fails the start when
    /// it is the only one.
    fn open_windows(&mut self, event_loop: &ActiveEventLoop) {
        for (id, token) in std::mem::take(&mut self.unopened) {
            if self.editor.window_number(id).is_none() {
                continue;
            }
            let opened = self.open(event_loop, token);
            match opened {
                Ok(running) => {
                    running.window.request_redraw();
                    if id == self.shown {
                        self.running = Some(running);
                    } else {
                        let mut compositor = new_compositor(self.compositor.theme().clone());
                        compositor.set_options(self.ui_options);
                        self.parked.insert(
                            id,
                            Parts {
                                running: Some(running),
                                compositor,
                                pointer: Pointer::default(),
                                modifiers: ModifiersState::empty(),
                                ime: ImeState::default(),
                                logo: Logo::default(),
                            },
                        );
                    }
                }
                Err(message) if self.editor.windows().len() == 1 => {
                    self.fail(event_loop, message);
                    return;
                }
                Err(message) => {
                    warn!("{message}");
                    self.editor.close_window(id).ok();
                    self.editor.set_message(message);
                    self.requests();
                }
            }
        }
    }

    /// Opens a window for a start that joined, showing its first file
    /// and the others as tabs.
    fn joined(&mut self, joined: crate::instance::Joined) {
        info!("another start joined with {} files", joined.files.len());
        let window = self.editor.new_window();
        if let Some(token) = joined.token {
            self.joined_tokens.insert(window, token);
        }
        self.in_window(window, false, |app| {
            for (n, file) in joined.files.iter().enumerate() {
                let place = if n == 0 { Place::Focused } else { Place::Tab };
                app.editor.request(Request::Open {
                    path: file.clone(),
                    place,
                });
            }
            app.requests();
        });
        self.requests();
    }

    /// Asks the shown window for a token the new window takes the focus
    /// with; without one it opens at once. A joining start's window takes
    /// the token it gave.
    fn ask_window_token(&mut self, window: querion_editor::WindowId) {
        if let Some(token) = self.joined_tokens.remove(&window) {
            self.unopened
                .push((window, Some(ActivationToken::from_raw(token))));
            return;
        }
        let asked = self.running.as_ref().map(|running| {
            running
                .window
                .request_activation_token()
                .inspect_err(|err| debug!("no activation token: {err}"))
        });
        match asked {
            Some(Ok(serial)) => {
                let deadline = Instant::now() + project::TOKEN_WAIT;
                self.window_tokens.push((serial, window, deadline));
            }
            Some(Err(_)) | None => self.unopened.push((window, None)),
        }
    }

    /// Drops the OS window of an editor window that closed.
    fn close_window(&mut self, window: querion_editor::WindowId) {
        self.unopened.retain(|(id, _)| *id != window);
        self.parked.remove(&window);
        self.sync_window();
        self.redraw_soon();
    }

    /// Makes the inline parts those of the editor's active window.
    fn sync_window(&mut self) {
        let active = self.editor.active_window();
        if active == self.shown {
            return;
        }
        let parts = self.parked.remove(&active).unwrap_or_else(|| {
            let mut compositor = new_compositor(self.compositor.theme().clone());
            compositor.set_options(self.ui_options);
            Parts {
                running: None,
                compositor,
                pointer: Pointer::default(),
                modifiers: ModifiersState::empty(),
                ime: ImeState::default(),
                logo: Logo::default(),
            }
        });
        let left = Parts {
            running: std::mem::replace(&mut self.running, parts.running),
            compositor: std::mem::replace(&mut self.compositor, parts.compositor),
            pointer: std::mem::replace(&mut self.pointer, parts.pointer),
            modifiers: std::mem::replace(&mut self.modifiers, parts.modifiers),
            ime: std::mem::replace(&mut self.ime, parts.ime),
            logo: std::mem::replace(&mut self.logo, parts.logo),
        };
        if self.editor.window_number(self.shown).is_some() {
            self.parked.insert(self.shown, left);
        }
        self.shown = active;
    }

    /// The editor window whose OS window has the id.
    fn window_of(&self, id: WindowId) -> Option<querion_editor::WindowId> {
        let is = |running: &Option<Running>| {
            running
                .as_ref()
                .is_some_and(|running| running.window.id() == id)
        };
        if is(&self.running) {
            return Some(self.shown);
        }
        self.parked
            .iter()
            .find(|(_, parts)| is(&parts.running))
            .map(|(&window, _)| window)
    }

    /// Runs `f` in the window, `input` counting it as the one typed in,
    /// then shows the focused window again.
    fn in_window(&mut self, id: querion_editor::WindowId, input: bool, f: impl FnOnce(&mut Self)) {
        let switched = if input {
            self.editor.activate(id)
        } else {
            self.editor.show_window(id)
        };
        if switched.is_err() {
            return;
        }
        self.sync_window();
        f(self);
        if self.editor.window_number(self.focused).is_none() {
            self.focused = self.editor.active_window();
        }
        self.editor.show_window(self.focused).ok();
        self.sync_window();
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
                window,
                epoch,
                path,
                place,
                result,
                project,
            } => {
                if epoch == self.switch.epoch() {
                    self.opened(window, path, place, result, project);
                } else {
                    debug!("dropped {}, opened for a project left", path.display());
                }
            }
            Outcome::Reread(done) => self.reread_done(done),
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
            Outcome::Words(done) => self.words_indexed(done),
            Outcome::Listed(listed) => self.listed(listed),
            Outcome::Grepped(done) => self.grepped(done),
            Outcome::DirListed(listed) => self.dir_listed(listed),
            Outcome::PathListed { seq, entries } => self.path_listed(seq, entries),
            Outcome::Ranked(done) => self.ranked(done),
            Outcome::Previewed(done) => self.previewed(done),
            Outcome::Parsed(done) => self.parsed(done),
            Outcome::Symbols { seq, symbols } => {
                if self.editor.syntax_symbols_result(seq, symbols) {
                    self.redraw_soon();
                }
            }
            Outcome::Lsp(done) => {
                self.lsp.finished(&mut self.editor, &self.workers, done);
                self.redraw_soon();
            }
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
            Outcome::Logo(window, result) => self.logo_decoded(window, result),
            Outcome::LogoResized(window, size, result) => self.logo_resized(window, size, result),
            Outcome::FileOpsResolved { op, ops } => {
                self.editor.file_ops_resolved(op, ops);
                self.requests();
                self.redraw_soon();
            }
            Outcome::FileOps(done) => self.file_ops_done(done),
            Outcome::Git(done) => self.git_done(done),
            Outcome::GitLog(done) => self.git_log_done(done),
            Outcome::GitStatus(done) => self.git_status_done(done),
            Outcome::GitCommit(done) => self.git_commit_done(done),
            Outcome::GitReword(done) => self.git_reword_done(done),
            Outcome::GitSync(done) => self.git_sync_done(done),
            Outcome::GitBranch(done) => self.git_branch_done(done),
            Outcome::GitOperation(outcome) => self.git_operation_done(outcome),
            Outcome::Watched(changed) => self.watched(changed),
            Outcome::ConfigRead { asked, read } => self.config_read(asked, read),
            Outcome::ThemeRead { seq, name, result } => self.theme_read(seq, &name, result),
            Outcome::ConfigWatched(changed) => self.config_watched(changed),
            Outcome::Located { path, lines } => self.located(path, &lines),
            Outcome::LinkOpened(result) => self.link_opened(result),
            Outcome::Joined(joined) => self.joined(joined),
            Outcome::Claimed { root, claim } => self.claimed(&root, claim),
            Outcome::Remote(event) => self.remote_event(event),
            Outcome::Activity(event) => event.apply(&mut self.editor),
            Outcome::SshHosts { seq, hosts } => self.editor.set_ssh_hosts(seq, hosts),
        }
    }

    fn opened(
        &mut self,
        window: querion_editor::WindowId,
        path: PathBuf,
        place: Place,
        result: io::Result<Loaded>,
        project: Option<PathBuf>,
    ) {
        let window = Some(window)
            .filter(|&id| self.editor.window_number(id).is_some())
            .unwrap_or(self.focused);
        self.in_window(window, false, |app| {
            if app.disk.opened(&mut app.editor, path, place, result)
                && let Some(root) = project
            {
                let at = ProjectAt {
                    target: app.editor.current_project_at().target,
                    root,
                };
                app.editor.touch_project(at, project::now());
            }
            app.requests();
        });
        self.opening = false;
        self.release_offer();
        self.redraw_soon();
    }

    fn reread_done(&mut self, done: RereadDone) {
        let RereadDone {
            window,
            document,
            version,
            path,
            result,
        } = done;
        let window = Some(window)
            .filter(|&id| self.editor.window_number(id).is_some())
            .unwrap_or(self.focused);
        self.in_window(window, false, |app| {
            app.disk
                .reread(&mut app.editor, document, version, &path, result);
            app.requests();
        });
        self.redraw_soon();
    }

    /// Reads a document's file again on a worker, as its hex dump with
    /// `hex`; a file over the dump's limit is not read.
    fn reread(&mut self, document: DocumentId, version: u64, path: PathBuf, hex: bool) {
        let window = self.editor.active_window();
        let failed = path.clone();
        let backend = self.backend.clone();
        let shown = self.loader.start(activity::opening(&path, self.host()));
        let started = self.workers.blocking_held(
            shown,
            move || {
                let over = hex
                    && !backend.is_remote()
                    && fs::metadata(&path).is_ok_and(|meta| meta.len() > hex::HEX_LIMIT);
                let read_as = if hex { ReadAs::Hex } else { ReadAs::Text };
                let result = if over {
                    Ok(None)
                } else {
                    backend.read(&path, read_as).map(Some)
                };
                Outcome::Reread(RereadDone {
                    window,
                    document,
                    version,
                    path,
                    result,
                })
            },
            move |message| {
                Outcome::Reread(RereadDone {
                    window,
                    document,
                    version,
                    path: failed,
                    result: Err(io::Error::other(message)),
                })
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.editor.set_message(message);
        }
    }

    fn logo_decoded(&mut self, window: querion_editor::WindowId, result: Result<Image, String>) {
        if window == self.shown {
            self.logo.decoded(result);
        } else if let Some(parts) = self.parked.get_mut(&window) {
            parts.logo.decoded(result);
        }
        self.redraw_soon();
    }

    fn logo_resized(
        &mut self,
        window: querion_editor::WindowId,
        size: (u32, u32),
        result: Result<Image, String>,
    ) {
        if window == self.shown {
            self.logo.resized(size, result);
        } else if let Some(parts) = self.parked.get_mut(&window) {
            parts.logo.resized(size, result);
        }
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

    /// Outlines a document's tree on a worker.
    fn start_outline(
        &self,
        seq: u64,
        grammar: querion_syntax::Grammar,
        tree: querion_syntax::Tree,
        text: querion_core::Rope,
    ) {
        let started = self.workers.blocking(
            move || Outcome::Symbols {
                seq,
                symbols: querion_syntax::symbols(grammar, &tree, &text),
            },
            move |message| {
                warn!("cannot outline the document: {message}");
                Outcome::Symbols {
                    seq,
                    symbols: Vec::new(),
                }
            },
        );
        if let Err(message) = started {
            warn!("{message}");
        }
    }

    /// A status read or a write finished; a write moved the index the
    /// open documents' bases are read from.
    fn git_status_done(&mut self, done: StatusDone) {
        if self
            .git_status
            .finished(&mut self.editor, &self.workers, done)
        {
            self.git.refresh_all(&mut self.editor, &self.workers);
        }
        self.requests();
        self.redraw_soon();
    }

    /// A commit message was written or a commit ran; a commit moves
    /// `HEAD` and the index, and git rewrites the message file. A commit
    /// that failed cancels a pending quit, so its message is seen.
    fn git_commit_done(&mut self, done: CommitDone) {
        if let Some(committed) = self
            .git_commit
            .finished(&mut self.editor, &self.workers, done)
        {
            if !committed && self.quitting.take().is_some() {
                info!("quit cancelled: the commit failed");
            }
            self.git.refresh_all(&mut self.editor, &self.workers);
            self.editor.refresh_git_log();
            self.check_files();
        }
        self.requests();
        self.redraw_soon();
    }

    /// A reword's message was written or a reword ran; it moves `HEAD`,
    /// and hooks may change files. One that failed cancels a pending
    /// quit, so its message is seen.
    fn git_reword_done(&mut self, done: RewordDone) {
        if let Some(reworded) = self
            .git_reword
            .finished(&mut self.editor, &self.workers, done)
        {
            if !reworded && self.quitting.take().is_some() {
                info!("quit cancelled: the reword failed");
            }
            self.git.refresh_all(&mut self.editor, &self.workers);
            self.editor.refresh_git_log();
            self.check_files();
        }
        self.requests();
        self.redraw_soon();
    }

    /// Whether a commit or a reword runs.
    const fn committing(&self) -> bool {
        self.git_commit.busy() || self.git_reword.busy()
    }

    fn git_done(&mut self, done: GitDone) {
        self.git.finished(&mut self.editor, &self.workers, done);
        self.redraw_soon();
    }

    /// A sync told its progress, asked or ended; a push, pull or fetch
    /// that ended may have moved refs, `HEAD` and the files.
    fn git_sync_done(&mut self, done: SyncDone) {
        if self.git_sync.finished(&mut self.editor, done) {
            self.git.refresh_all(&mut self.editor, &self.workers);
            self.editor.refresh_git_log();
            self.check_files();
        }
        self.requests();
        self.redraw_soon();
    }

    /// A branch job answered; a switch or create moved `HEAD` and may
    /// have changed the files.
    fn git_branch_done(&mut self, done: BranchDone) {
        if BranchJobs::finished(&mut self.editor, done) {
            self.git.refresh_all(&mut self.editor, &self.workers);
            self.editor.refresh_git_log();
            self.check_files();
        }
        self.requests();
        self.redraw_soon();
    }

    /// A continue or abort finished; git may have moved `HEAD`, the
    /// index and files.
    fn git_operation_done(&mut self, outcome: OperationOutcome) {
        if OperationJobs::finished(&mut self.editor, outcome) {
            self.git.refresh_all(&mut self.editor, &self.workers);
            self.editor.refresh_git_log();
            self.check_files();
        }
        self.requests();
        self.redraw_soon();
    }

    fn git_log_done(&mut self, done: LogDone) {
        self.git_log.finished(&mut self.editor, done);
        self.git
            .watch_log(&self.workers, self.editor.git_log_repo());
        self.requests();
        self.redraw_soon();
    }

    /// A git dir changed; the git log reads its refs again when it is its
    /// repository's, the explorer its marks and the dashboard the branch.
    fn watched(&mut self, changed: Changed<PathBuf>) {
        let touched = self.git.watched(&mut self.editor, &self.workers, changed);
        if touched.log {
            self.editor.refresh_git_log();
        }
        if touched.explorer {
            self.editor.refresh_explorer_git();
        }
        if touched.project {
            self.editor.refresh_project_head();
        }
        if touched.log || touched.explorer || touched.project || touched.commit {
            self.requests();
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

    /// Reads the project's `.env` at `path` on a worker, through the
    /// project's backend, for the connection form.
    fn read_env(&mut self, id: u64, path: PathBuf) {
        let backend = self.backend.clone();
        let started = self.workers.blocking(
            move || Outcome::EnvRead {
                id,
                read: crate::database::env::read(&backend, &path),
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

    /// Writes `edit` into `databases.toml` on a worker, then reads the file
    /// as a reload does. Refused while this Querion has unsaved changes to it.
    fn edit_databases(&mut self, id: u64, edit: querion_config::DatabaseEdit, done: String) {
        let Some(dir) = self.config.dir.clone() else {
            self.editor
                .database_edited(id, None, "no config dir".to_owned());
            return;
        };
        let path = dir.join(config_files::DATABASES_FILE);
        if !self.backend.is_remote() && crate::database::edit::unsaved(&self.editor, &path) {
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
        let experiments = settings.config.experimental.clone();
        self.apply_config(settings);
        if changes.keymap {
            self.editor.set_keymap(keymap);
        }
        let effective = laravel::languages(&languages, &experiments);
        self.config.languages = languages;
        self.laravel.configure(&mut self.lsp, &experiments);
        let mut restarted = Vec::new();
        let snippets = self.editor.experiment(querion_editor::snippet::EXPERIMENT);
        let languages_changed = effective != *self.editor.languages();
        if languages_changed || snippets != self.lsp.snippets() {
            self.lsp.set_snippets(snippets);
            restarted = self
                .lsp
                .reconfigure(&mut self.editor, &self.workers, &effective);
        }
        if languages_changed {
            self.editor.set_languages(effective);
        }
        self.editor.set_databases(databases);
        self.editor.set_theme_names(theme_names);
        let mut message = config_files::reload_message(&problems, changes, &theme, asked);
        if changes != Changes::default()
            && let Some(message) = &message
        {
            info!("{message}");
        }
        if !restarted.is_empty() {
            let restarting = format!("restarting {}", restarted.join(", "));
            message = Some(match message {
                Some(message) => format!("{message}; {restarting}"),
                None => restarting,
            });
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
            if ui_options != self.ui_options {
                self.ui_options = ui_options;
                for compositor in self.compositors_mut() {
                    compositor.set_options(ui_options);
                }
            }
        }
        if old.config.colors != config.colors || old.syntax != self.config.settings.syntax {
            let theme = theme(&config.colors, &self.config.settings.syntax);
            for compositor in self.compositors_mut() {
                compositor.set_theme(theme.clone());
            }
        }
        self.editor.set_theme_name(config.theme);
    }

    /// The compositor of every window, shown or not.
    fn compositors_mut(&mut self) -> impl Iterator<Item = &mut Compositor> {
        std::iter::once(&mut self.compositor)
            .chain(self.parked.values_mut().map(|parts| &mut parts.compositor))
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

    /// A save finished; git hooks may have moved the index or `HEAD`.
    fn saved(&mut self, done: SaveDone) {
        self.saves.running.remove(&done.document);
        let committed = done.result.is_ok().then_some(done.document);
        if committed.is_some() {
            self.git
                .saved(&mut self.editor, &self.workers, done.document);
        }
        if let Some(next) = self.disk.saved(&mut self.editor, done) {
            self.start_save(next);
        }
        if let Some(document) = committed {
            self.editor.commit_saved(document);
            self.editor.conflict_saved(document);
            self.requests();
        }
        self.redraw_soon();
    }

    /// Looks up the directory targets of a batch on a worker.
    fn located(&mut self, path: Result<String, String>, lines: &[RangeInclusive<usize>]) {
        match path {
            Ok(path) => self.editor.location_result(&path, lines),
            Err(message) => self
                .editor
                .set_message(format!("cannot copy the location: {message}")),
        }
        self.requests();
        self.redraw_soon();
    }

    /// Resolves the path a location reference shows on a worker, since it
    /// looks for the repository on disk.
    fn copy_location(&mut self, path: PathBuf, lines: Vec<RangeInclusive<usize>>) {
        let working = self.editor.working_dir().to_path_buf();
        let failed = lines.clone();
        let started = self.workers.blocking(
            move || Outcome::Located {
                path: Ok(project::location_path(&path, &working)),
                lines,
            },
            move |message| Outcome::Located {
                path: Err(message),
                lines: failed,
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.editor
                .set_message(format!("cannot copy the location: {message}"));
        }
    }

    /// Starts the browser opener on a worker, since a spawn can block.
    fn open_link(&mut self, url: String) {
        let started = self.workers.blocking(
            move || Outcome::LinkOpened(link::open(Path::new(link::OPENER), &url)),
            |message| Outcome::LinkOpened(Err(format!("{} failed: {message}", link::OPENER))),
        );
        if let Err(message) = started {
            self.link_opened(Err(format!("{} failed: {message}", link::OPENER)));
        }
    }

    fn link_opened(&mut self, result: Result<(), String>) {
        if let Err(message) = result {
            warn!("{message}");
            self.editor.set_message(message);
            self.redraw_soon();
        }
    }

    fn resolve_file_ops(&mut self, op: u64, ops: Vec<querion_editor::FileOp>) {
        let unresolved = ops.clone();
        let started = self.workers.blocking(
            move || Outcome::FileOpsResolved {
                op,
                ops: file_op::resolve(ops),
            },
            move |_| Outcome::FileOpsResolved {
                op,
                ops: unresolved,
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            let failed = querion_editor::FileOpsOutcome {
                failed: Some(querion_editor::FileOpFailure::new(message)),
                ..querion_editor::FileOpsOutcome::default()
            };
            self.editor.file_ops_done(op, failed);
        }
    }

    /// Carries out a batch on a worker, unless a save of a document under
    /// one of its sources runs.
    fn start_file_ops(&mut self, op: u64, ops: Vec<querion_editor::FileOp>) {
        let docs: Vec<(querion_editor::DocumentId, PathBuf)> = self
            .editor
            .documents()
            .filter_map(|(id, doc)| Some((id, doc.path()?.to_path_buf())))
            .collect();
        let saving = docs
            .iter()
            .find(|(id, path)| {
                self.disk.saving(*id)
                    && ops
                        .iter()
                        .filter_map(querion_editor::FileOp::source)
                        .any(|source| path.starts_with(source))
            })
            .map(|(_, path)| path.clone());
        let job = FileOpJob { op, ops, docs };
        if let Some(path) = saving {
            let name = path
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            self.file_ops_done(job.failed(format!("{name} is being saved")));
            return;
        }
        info!("file operations: {:?}", job.ops);
        let failed = job.clone();
        let refused = job.clone();
        self.follow();
        let says = self
            .followed
            .file_ops
            .as_ref()
            .map(|(_, shown)| shown.handle());
        let started = self.workers.blocking(
            move || {
                Outcome::FileOps(job.run(|ops, done| {
                    if let Some(says) = &says {
                        says.progress(querion_editor::file_ops::progress(ops, done));
                    }
                }))
            },
            move |message| Outcome::FileOps(failed.failed(message)),
        );
        if let Err(message) = started {
            warn!("{message}");
            self.file_ops_done(refused.failed(message));
        }
    }

    /// The documents follow a finished batch, with their stamps and
    /// recovery files, and the language servers hear of it.
    fn file_ops_done(&mut self, done: FileOpDone) {
        if let Some(failure) = &done.outcome.failed {
            warn!("file operation failed: {}", failure.message);
        }
        let followed = self.editor.file_ops_done(done.op, done.outcome.clone());
        for (id, path, stamp) in done.stamps {
            let there = self
                .editor
                .document(id)
                .is_ok_and(|doc| doc.path() == Some(path.as_path()));
            if there {
                self.disk.set_stamp(id, Some(stamp));
            }
        }
        for &id in &followed.removed {
            self.disk.set_stamp(id, None);
        }
        self.recovery
            .moved(followed.moved.iter().map(|(id, _)| *id));
        self.recovery.sync(&self.editor, Instant::now(), false);
        self.lsp.did_file_ops(&done.outcome.done);
        self.requests();
        self.redraw_soon();
    }

    /// Hands a tree to the editor and starts the waiting parse of the
    /// same document text.
    fn parsed(&mut self, done: ParseDone) {
        let (document, version, changed) = (done.document, done.version, done.changed);
        match (done.tree, done.side) {
            (Ok(tree), Some(side)) => {
                if self
                    .editor
                    .base_parse_result(document, side, version, done.grammar, tree)
                {
                    self.requests();
                    self.redraw_soon();
                }
            }
            (Ok(tree), None) => match self.editor.parse_result(document, version, tree, changed) {
                Ok(replaced) => {
                    self.parses.free(replaced);
                    self.redraw_soon();
                }
                Err(tree) => self.parses.free(tree),
            },
            (Err(message), Some(side)) => {
                let text = match side {
                    ChangesBase::Head => "HEAD",
                    ChangesBase::Index => "staged",
                };
                warn!("cannot parse the {text} text of document {document}: {message}");
            }
            (Err(message), None) => warn!("cannot parse document {document}: {message}"),
        }
        if let Some(next) = self.parses.finished(document, done.side) {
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
                let window = self.shown;
                let started = self.workers.blocking(
                    move || Outcome::Logo(window, logo::builtin()),
                    move |message| Outcome::Logo(window, Err(message)),
                );
                if let Err(message) = started {
                    self.logo.decoded(Err(message));
                }
            }
            logo::Step::Resize(source, size) => {
                let window = self.shown;
                let started = self.workers.blocking(
                    move || {
                        let image = querion_render::resize(&source, size.0, size.1);
                        Outcome::LogoResized(window, size, Ok(image))
                    },
                    move |message| Outcome::LogoResized(window, size, Err(message)),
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

    /// Hands a directory's entries to the explorer.
    fn dir_listed(&mut self, listed: DirListed) {
        let taken = match listed {
            DirListed::Chunk {
                explorer,
                generation,
                entries,
                done,
            } => self
                .editor
                .explorer_listed(explorer, generation, entries, done),
            DirListed::Failed {
                explorer,
                generation,
                message,
            } => self
                .editor
                .explorer_list_failed(explorer, generation, &message),
        };
        if taken {
            self.requests();
            self.redraw_soon();
        }
    }

    /// Lists a directory for the explorer on a worker.
    fn start_list_dir(&mut self, job: ListDir) {
        let failed = job.clone();
        let refused = job.clone();
        let spawner = self.workers.spawner();
        let started = self.workers.blocking(
            move || {
                let last = job.run(|chunk| spawner.deliver(Outcome::DirListed(chunk)));
                Outcome::DirListed(last)
            },
            move |message| Outcome::DirListed(failed.failed(message)),
        );
        if let Err(message) = started {
            warn!("{message}");
            self.dir_listed(refused.failed(message));
        }
    }

    /// Reads a directory path completion lists on a worker; one that
    /// cannot start or fails answers with no entries.
    fn start_path_dir(&mut self, seq: u64, dir: PathBuf) {
        let backend = self.backend.clone();
        let started = self.workers.blocking(
            move || Outcome::PathListed {
                seq,
                entries: list_dir::path_entries(&backend, &dir),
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
            self.path_listed(seq, Vec::new());
        }
    }

    fn path_listed(&mut self, seq: u64, entries: Vec<querion_editor::DirEntry>) {
        if self.editor.path_dir_result(seq, entries, Instant::now()) {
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

    /// Hands a closed file's preview to the picker and, after the job's
    /// last answer, starts the waiting one.
    fn previewed(&mut self, done: PreviewDone) {
        let taken = match done.answer {
            PreviewAnswer::File(file) => {
                self.editor
                    .preview_result(done.picker, done.generation, done.path, file)
            }
            PreviewAnswer::Colors(syntax) => {
                self.editor
                    .preview_colors(done.picker, done.generation, &done.path, syntax)
            }
        };
        if taken {
            self.redraw_soon();
        }
        if done.last
            && let Some(next) = self.previewer.finished()
        {
            self.start_preview(next);
        }
    }

    /// Asks for a preview, stopping the parse of an older one.
    /// The preview job a `Request::PreviewDiff` asks for.
    fn diff_preview(&self, request: Request) -> Option<PreviewJob> {
        let Request::PreviewDiff {
            picker,
            generation,
            root,
            path,
            old,
            staged,
        } = request
        else {
            return None;
        };
        let runner = self.git_status.runner().clone();
        let work = PreviewWork::Diff {
            runner,
            root,
            old,
            staged,
        };
        Some(PreviewJob::new(picker, generation, path, work))
    }

    fn request_preview(&mut self, mut job: PreviewJob) {
        job.names = self.editor.language_names().clone();
        self.preview_stop.0 = Some(job.picker);
        self.preview_stop.1.store(job.generation, Ordering::Relaxed);
        if let Some(job) = self.previewer.request(job) {
            self.start_preview(job);
        }
    }

    /// Reads and parses a preview on a worker; one that cannot start lets
    /// the waiting one try. A panic after the text was sent leaves it
    /// plain.
    fn start_preview(&mut self, job: PreviewJob) {
        let mut next = Some(job);
        while let Some(job) = next.take() {
            let failed = job.clone();
            let sent = Arc::new(AtomicBool::new(!job.reads()));
            let was_sent = Arc::clone(&sent);
            let stop = Arc::clone(&self.preview_stop.1);
            let spawner = self.workers.spawner();
            let started = self.workers.blocking(
                move || {
                    let generation = job.generation;
                    let done = job.run(
                        |text| {
                            sent.store(true, Ordering::Relaxed);
                            spawner.deliver(Outcome::Previewed(text));
                        },
                        || stop.load(Ordering::Relaxed) != generation,
                    );
                    Outcome::Previewed(done)
                },
                move |message| {
                    let answer = if was_sent.load(Ordering::Relaxed) {
                        PreviewAnswer::Colors(None)
                    } else {
                        PreviewAnswer::File(PreviewFile::Message(format!(
                            "cannot read the file: {message}"
                        )))
                    };
                    Outcome::Previewed(failed.answer(answer, true))
                },
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.previewer.finished();
                }
            }
        }
    }

    /// Stops the file listing and the preview parse once the open picker
    /// is no longer their own.
    fn check_walk(&mut self) {
        let listing = self.editor.listing_ids();
        self.listings.walk.retain(|picker, stop| {
            let wanted = listing.contains(picker);
            if !wanted {
                stop.store(true, Ordering::Relaxed);
            }
            wanted
        });
        let open = self.editor.overlay_ids();
        self.listings.grep.retain(|picker, (_, stop)| {
            let wanted = open.contains(picker);
            if !wanted {
                stop.store(true, Ordering::Relaxed);
            }
            wanted
        });
        if self
            .preview_stop
            .0
            .is_some_and(|picker| !open.contains(&picker))
        {
            self.preview_stop.0 = None;
            self.preview_stop.1.store(0, Ordering::Relaxed);
        }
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
        let backend = self.backend.clone();
        let started = self.workers.blocking(
            move || {
                let last = backend.walk(&walk, &stop, |batch| {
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

    /// Starts or stops a grep search.
    fn grep(&mut self, request: Request) {
        match request {
            Request::Grep {
                picker,
                search,
                root,
                pattern,
                options,
                documents,
            } => self.start_grep(GrepJob::new(
                picker, search, root, pattern, options, documents,
            )),
            Request::CancelGrep { picker } => {
                if let Some((_, stop)) = self.listings.grep.remove(&picker) {
                    stop.store(true, Ordering::Relaxed);
                }
            }
            _ => {}
        }
    }

    /// Searches on a thread of its own, stopping the search that runs for
    /// the same picker.
    fn start_grep(&mut self, job: GrepJob) {
        let stop = Arc::new(AtomicBool::new(false));
        let running = (job.search, Arc::clone(&stop));
        if let Some((_, old)) = self.listings.grep.insert(job.picker, running) {
            old.store(true, Ordering::Relaxed);
        }
        let picker = job.picker;
        let failed = job.clone();
        let refused = job.clone();
        let spawner = self.workers.spawner();
        let started = self.workers.blocking(
            move || {
                let last = job.run(&stop, |batch| spawner.deliver(Outcome::Grepped(batch)));
                Outcome::Grepped(last)
            },
            move |message| Outcome::Grepped(failed.failed(message)),
        );
        if let Err(message) = started {
            warn!("{message}");
            self.listings.grep.remove(&picker);
            self.grepped(refused.failed(message));
        }
    }

    /// Hands grep matches to the picker.
    fn grepped(&mut self, done: Grepped) {
        if let querion_editor::GrepAnswer::Matches { done: true, .. }
        | querion_editor::GrepAnswer::Failed(_) = &done.answer
            && self
                .listings
                .grep
                .get(&done.picker)
                .is_some_and(|(search, _)| *search == done.search)
        {
            self.listings.grep.remove(&done.picker);
        }
        if self
            .editor
            .grep_result(done.picker, done.search, done.answer)
        {
            self.requests();
            self.redraw_soon();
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

    /// Asks every language server and the database helper to exit, waits
    /// for them at most `SERVER_EXIT_WAIT`, then kills their process
    /// groups.
    fn stop_servers(&mut self) {
        self.lsp.shutdown();
        self.database.shutdown();
        let deadline = Instant::now() + SERVER_EXIT_WAIT;
        while (self.lsp.running() || self.database.running()) && Instant::now() < deadline {
            for outcome in self.workers.take() {
                match outcome {
                    Outcome::Lsp(done) => {
                        self.lsp.finished(&mut self.editor, &self.workers, done);
                    }
                    Outcome::Database(done) => {
                        self.database
                            .finished(&mut self.editor, done, Instant::now());
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.lsp.kill_all();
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
        let target = shared.target().map(str::to_owned);
        let started = self.workers.blocking(
            move || Outcome::Scanned {
                manual,
                found: recovery::scan_on(&root, &own, target.as_deref()),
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
        let backend = self.backend.clone();
        let started = self.workers.blocking_held(
            self.loader.start("restoring documents"),
            move || Outcome::Restored(recovery::restore_in(&backend, found, &open)),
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
        if let Some((waited, deadline)) = self.paste_deadline
            && waited == seq
        {
            self.paste_deadline = None;
            if let Some(asked) = deadline.checked_sub(PASTE_TIMEOUT) {
                self.profile.job(JobKind::Paste, asked.elapsed());
            }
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

    /// Records a presented frame whose layout, `prepare` and draw started
    /// at `stamps`.
    fn presented(&mut self, [start, laid_out, prepared]: [Instant; 3]) {
        let now = Instant::now();
        let key_at = self.key_at.take();
        if let Some(key_at) = key_at {
            debug!(
                "key to present {} µs",
                now.duration_since(key_at).as_micros()
            );
        }
        self.profile.frame(FrameSample {
            key_wait: key_at.map(|at| start.saturating_duration_since(at)),
            layout: laid_out.duration_since(start),
            prepare: prepared.duration_since(laid_out),
            draw: now.duration_since(prepared),
            key_to_present: key_at.map(|at| now.duration_since(at)),
        });
        if !self.profile.first_frame_shown() {
            let took = now.duration_since(self.started);
            self.profile.first_frame(took);
            debug!("startup to first frame {} µs", took.as_micros());
        }
    }

    /// Shows the timings since the last report in the status bar and the
    /// whole table in the log, then starts over.
    fn profile_report(&mut self) {
        let build = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let report = self.profile.report(build);
        info!("{}", report.table);
        self.editor.set_message(report.status);
        self.redraw_soon();
    }

    /// Titles every OS window after the project, which they share.
    fn retitle(&self) {
        let title = self.title();
        let parked = self.parked.values().map(|parts| &parts.running);
        for running in std::iter::once(&self.running).chain(parked).flatten() {
            running.window.set_title(&title);
        }
    }

    /// Asks every window for a frame: they show the same documents.
    fn redraw_soon(&self) {
        let parked = self.parked.values().map(|parts| &parts.running);
        for running in std::iter::once(&self.running).chain(parked).flatten() {
            running.window.request_redraw();
        }
    }

    /// Carries out the requests the editor queued.
    #[allow(clippy::too_many_lines)]
    fn requests(&mut self) {
        self.sync_window();
        for request in self.editor.take_requests() {
            let Some(request) = self.route_remote(request) else {
                continue;
            };
            match request {
                Request::Open { path, place } => self.open_file(&path, place),
                Request::Reread {
                    document,
                    version,
                    path,
                    hex,
                } => self.reread(document, version, path, hex),
                request @ Request::Save { .. } => {
                    let home = env::var_os("HOME");
                    if let Some(job) = self.disk.save(&mut self.editor, request, home.as_deref()) {
                        self.start_save(job);
                    }
                }
                Request::Quit { force } => {
                    self.quitting = Some(force || self.quitting.unwrap_or(false));
                }
                Request::NewWindow { window } => self.ask_window_token(window),
                Request::CloseWindow { window } => self.close_window(window),
                Request::OpenProject { project, how } => {
                    let how = if self.backend.is_remote() && !project.is_remote() {
                        ProjectOpen::NewWindow
                    } else {
                        how
                    };
                    self.open_project(project, how);
                }
                Request::SshConnect { target } => self.ssh_connect(target),
                Request::SshHosts { seq } => self.read_ssh_hosts(seq),
                Request::SshReconnect => self.ssh_reconnect(),
                Request::RemoteAnswer { ask, answer } => self.remote_answer(ask, answer),
                Request::ProfileReport => self.profile_report(),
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
                Request::CopyLocation { path, lines } => self.copy_location(path, lines),
                Request::OpenUrl { url } => self.open_link(url),
                Request::ScanRecovery => self.scan_recovery(true),
                Request::ReloadConfig => self.reload_config(true),
                Request::Run { command, document } => {
                    self.laravel
                        .run(&mut self.lsp, &mut self.editor, command, document);
                }
                Request::SetTheme { name } => self.switch_theme(name),
                Request::Recover { restore } => self.recover(restore),
                Request::ResolveFileOps { op, ops } => self.resolve_file_ops(op, ops),
                Request::FileOp { op, ops } => self.start_file_ops(op, ops),
                request @ (Request::GitRepo { .. }
                | Request::GitForget { .. }
                | Request::GitDiff { .. }
                | Request::GitWriteIndex { .. }
                | Request::ProjectHead { .. }) => {
                    self.git.request(&self.workers, request);
                }
                request @ (Request::GitStatus { .. }
                | Request::ExplorerGitStatus { .. }
                | Request::GitStageFiles { .. }) => {
                    self.git_status.request(&self.workers, request);
                }
                request @ (Request::GitCommitMessage { .. }
                | Request::GitCommitComments { .. }
                | Request::GitCommit { .. }) => {
                    self.git_commit.request(&self.workers, request);
                }
                request @ (Request::GitRewordMessage { .. } | Request::GitReword(_)) => {
                    self.git_reword.request(&self.workers, request);
                }
                request @ (Request::GitSwitchRefs { .. }
                | Request::GitSwitch { .. }
                | Request::GitBranchCreate { .. }) => {
                    self.git_branch.request(&self.workers, request);
                }
                request @ Request::GitOperation { .. } => {
                    self.git_conflict.request(&self.workers, request);
                }
                request @ (Request::GitSync { .. }
                | Request::GitSyncAnswer { .. }
                | Request::GitSyncCancel { .. }) => {
                    self.git_sync.request(&self.workers, request);
                }
                request @ (Request::GitLogLoad { .. }
                | Request::GitLogMore { .. }
                | Request::GitLogStop { .. }
                | Request::GitLogRefs { .. }
                | Request::GitLogShow { .. }
                | Request::GitCommitFiles { .. }
                | Request::GitCommitFile { .. }) => {
                    if matches!(request, Request::GitLogStop { .. }) {
                        self.git.watch_log(&self.workers, None);
                    }
                    self.git_log.request(&self.workers, request);
                }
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
                Request::WillRenameFiles { op, files } => {
                    self.lsp
                        .will_rename(&mut self.editor, op, &files, Instant::now());
                }
                request @ (Request::FindAll { .. }
                | Request::IndexWords { .. }
                | Request::Parse { .. }
                | Request::ParseBase { .. }
                | Request::ListFiles { .. }
                | Request::Grep { .. }
                | Request::CancelGrep { .. }
                | Request::ListDir { .. }
                | Request::ListPathDir { .. }
                | Request::RankPicker { .. }
                | Request::Preview { .. }
                | Request::PreviewDir { .. }
                | Request::PreviewDiff { .. }
                | Request::PreviewCommit { .. }
                | Request::PreviewColors { .. }
                | Request::SyntaxSymbols { .. }) => self.job(request),
                request @ (Request::LanguageServer { .. }
                | Request::DidChange { .. }
                | Request::DidSave { .. }
                | Request::DidClose { .. }
                | Request::Hover { .. }
                | Request::Completion { .. }
                | Request::Resolve { .. }
                | Request::SignatureHelp { .. }
                | Request::RestartLanguageServer { .. }
                | Request::DocumentSymbols { .. }
                | Request::WorkspaceSymbols { .. }
                | Request::Goto { .. }
                | Request::PrepareRename { .. }
                | Request::Rename { .. }
                | Request::CodeActions { .. }
                | Request::ChooseAction { .. }
                | Request::Format { .. }
                | Request::EditDone { .. }
                | Request::DocumentColors { .. }) => {
                    self.lsp.request(&mut self.editor, &self.workers, request);
                }
            }
        }
        self.git
            .watch_explorer(&self.workers, self.editor.explorer_repo());
        self.git
            .watch_project(&self.workers, self.editor.project_repo());
        self.git
            .watch_commit(&self.workers, self.editor.commit_repo());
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
            Request::IndexWords {
                document,
                version,
                text,
            } => {
                let job = WordsJob {
                    document,
                    version,
                    text,
                };
                if let Some(job) = self.indexes.request(job) {
                    self.start_words(job);
                }
            }
            request @ (Request::Parse { .. } | Request::ParseBase { .. }) => {
                if let Some(job) = ParseJob::of(request).and_then(|job| self.parses.request(job)) {
                    self.start_parse(job);
                }
            }
            Request::ListFiles { picker, root } => self.start_walk(picker, root),
            request @ (Request::Grep { .. } | Request::CancelGrep { .. }) => self.grep(request),
            Request::SyntaxSymbols {
                seq,
                grammar,
                tree,
                text,
                ..
            } => self.start_outline(seq, grammar, tree, text),
            Request::ListDir {
                explorer,
                generation,
                dir,
                hidden,
            } => {
                let job = ListDir::new(explorer, generation, dir, hidden).within(
                    self.backend.clone(),
                    self.editor.project_root().to_path_buf(),
                );
                self.start_list_dir(job);
            }
            Request::ListPathDir { seq, dir } => self.start_path_dir(seq, dir),
            Request::PreviewDir {
                picker,
                generation,
                path,
                hidden,
            } => self.request_preview(
                PreviewJob::new(picker, generation, path, PreviewWork::List { hidden }).within(
                    self.backend.clone(),
                    self.editor.project_root().to_path_buf(),
                ),
            ),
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
            Request::Preview {
                picker,
                generation,
                path,
                grammar,
            } => self.request_preview(
                PreviewJob::new(picker, generation, path, PreviewWork::Read(grammar)).within(
                    self.backend.clone(),
                    self.editor.project_root().to_path_buf(),
                ),
            ),
            request @ Request::PreviewDiff { .. } => {
                if let Some(job) = self.diff_preview(request) {
                    self.request_preview(job);
                }
            }
            Request::PreviewCommit {
                picker,
                generation,
                root,
                path,
                blob,
                grammar,
            } => {
                let work = PreviewWork::Commit {
                    runner: self.git_status.runner().clone(),
                    root,
                    blob,
                    grammar,
                };
                self.request_preview(PreviewJob::new(picker, generation, path, work));
            }
            Request::PreviewColors {
                picker,
                generation,
                path,
                grammar,
                text,
            } => self.request_preview(PreviewJob::new(
                picker,
                generation,
                path,
                PreviewWork::Colors(grammar, text),
            )),
            _ => {}
        }
    }

    /// Shows the document open at the resolved path at `place`, or reads
    /// the file on a worker.
    fn open_file(&mut self, typed: &std::path::Path, place: Place) {
        let resolved = if self.backend.is_remote() {
            self.remote_typed(typed)
        } else {
            paths::typed(typed, env::var_os("HOME").as_deref())
        };
        let path = match resolved {
            Ok(path) => path,
            Err(err) => {
                warn!("cannot open {}: {err}", typed.display());
                if place == Place::Restored {
                    self.editor.restore_failed(typed);
                    self.release_offer();
                } else if place == Place::Hidden {
                    self.editor.hidden_open_failed(typed, &err.to_string());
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
        let session_root = self.editor.project_root().to_path_buf();
        let home = if self.backend.is_remote() {
            self.remote.home.clone()
        } else {
            env::var_os("HOME").map(PathBuf::from)
        };
        let window = self.editor.active_window();
        let epoch = self.switch.epoch();
        let backend = self.backend.clone();
        let label = activity::opening(&path, self.host());
        let shown = if place == Place::Restored {
            (None, Some(self.restoring.part(label)))
        } else {
            (Some(self.loader.start(label)), None)
        };
        let started = self.workers.blocking_held(
            shown,
            move || {
                let result = backend.read(&path, ReadAs::BinaryAsHex);
                let project = (place != Place::Hidden)
                    .then(|| {
                        if backend.is_remote() {
                            project::under_root(&path, &session_root, home.as_deref())
                        } else {
                            project::recorded_root(&path, &session_root, home.as_deref())
                        }
                    })
                    .flatten();
                Outcome::Opened {
                    window,
                    epoch,
                    path,
                    place,
                    result,
                    project,
                }
            },
            move |message| Outcome::Opened {
                window,
                epoch,
                path: failed,
                place,
                result: Err(io::Error::other(message)),
                project: None,
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            if place == Place::Restored {
                self.editor.restore_failed(&restored);
                self.release_offer();
            } else if place == Place::Hidden {
                self.editor.hidden_open_failed(&restored, &message);
            } else {
                self.editor.set_message(message);
            }
        }
    }

    /// Goes to the project `at`: this Querion switches to it, or it opens
    /// in a new window. Its own project only closes the dashboard on a
    /// switch, and opens a linked window otherwise. A project on another
    /// ssh target, or any in a remote Querion, starts a new Querion there.
    fn open_project(&mut self, at: ProjectAt, how: ProjectOpen) {
        if at.is_remote() {
            match project::remote_opening(&at, &self.editor.current_project_at()) {
                project::RemoteOpening::Own => self.stay_in_own_project(how),
                project::RemoteOpening::Launch(target) => self.ssh_connect(target),
                project::RemoteOpening::Bad(err) => {
                    let label = self.editor.project_label(&at);
                    self.editor.set_message(format!("{label}: {err}"));
                }
            }
            return;
        }
        let root = at.root;
        if !root.is_dir() {
            info!("{} no longer exists", root.display());
            self.editor.project_gone(&ProjectAt::local(root));
            return;
        }
        let own = !self.backend.is_remote() && project::is_own(&root, self.editor.project_root());
        match how {
            _ if own => self.stay_in_own_project(how),
            ProjectOpen::Switch => {
                info!("switching to {} once saves are done", root.display());
                self.switch.pick(root);
            }
            ProjectOpen::NewWindow => {
                if self.launch.is_none() {
                    let label = self.editor.root_label(&root);
                    let shown = self.loader.start(format!("starting Querion in {label}"));
                    self.ask_launch_token(root, how, shown);
                }
            }
        }
    }

    /// This Querion's own project picked: a switch only closes the
    /// dashboard, a new window is a linked one.
    fn stay_in_own_project(&mut self, how: ProjectOpen) {
        match how {
            ProjectOpen::Switch => {
                self.switch.stay();
                self.launch
                    .take_if(|launch| launch.how == ProjectOpen::Switch);
                self.editor.close_dashboard();
            }
            ProjectOpen::NewWindow => {
                self.editor.new_window();
                self.requests();
            }
        }
        self.redraw_soon();
    }

    /// Asks the shown window for a token the project's window takes the
    /// focus with, or goes on at once without a window or token support.
    fn ask_launch_token(&mut self, root: PathBuf, how: ProjectOpen, shown: Guard) {
        let asked = self.running.as_ref().map(|running| {
            running
                .window
                .request_activation_token()
                .inspect_err(|err| debug!("no activation token: {err}"))
        });
        match asked {
            Some(Ok(serial)) => {
                self.launch = Some(Launch {
                    root,
                    how,
                    serial,
                    deadline: Instant::now() + project::TOKEN_WAIT,
                    shown,
                });
            }
            Some(Err(_)) | None => self.launched(&root, how, None, shown),
        }
    }

    fn launched(
        &mut self,
        root: &std::path::Path,
        how: ProjectOpen,
        token: Option<String>,
        shown: Guard,
    ) {
        if let Some(target) = self.remote.launch.take() {
            self.launch_ssh(root, &target, token.as_deref());
            return;
        }
        match how {
            ProjectOpen::NewWindow => self.launch(root, token.as_deref()),
            ProjectOpen::Switch => self.claim(root.to_path_buf(), token, shown),
        }
    }

    fn token_done(&mut self, serial: AsyncRequestSerial, token: ActivationToken) {
        if let Some(at) = self
            .window_tokens
            .iter()
            .position(|(asked, ..)| *asked == serial)
        {
            let (_, window, _) = self.window_tokens.remove(at);
            self.unopened.push((window, Some(token)));
            return;
        }
        if let Some(launch) = self.launch.take_if(|launch| launch.serial == serial) {
            let token = Some(token.into_raw());
            self.launched(&launch.root, launch.how, token, launch.shown);
        }
    }

    fn token_timed_out(&mut self, now: Instant) {
        let (late, waiting) = std::mem::take(&mut self.window_tokens)
            .into_iter()
            .partition(|(.., deadline)| *deadline <= now);
        self.window_tokens = waiting;
        for (_, window, _) in late {
            debug!("no activation token in time for window {window}");
            self.unopened.push((window, None));
        }
        if let Some(launch) = self.launch.take_if(|launch| launch.deadline <= now) {
            debug!("no activation token in time");
            self.launched(&launch.root, launch.how, None, launch.shown);
        }
    }

    /// Starts a Querion in `root`, or hands a window to the one running
    /// there; this one stays.
    fn launch(&mut self, root: &std::path::Path, token: Option<&str>) {
        let started =
            env::current_exe().and_then(|exe| project::start(project::command(&exe, root, token)));
        let label = self.editor.root_label(root);
        match started {
            Ok(()) => {
                info!("started Querion in {}", root.display());
                self.editor
                    .set_message(format!("started Querion in {label}"));
            }
            Err(err) => {
                warn!("cannot start Querion in {}: {err}", root.display());
                self.editor
                    .set_message(format!("cannot start Querion in {label}: {err}"));
            }
        }
        self.redraw_soon();
    }

    /// Goes on with a waiting switch once no save, commit or other start
    /// runs: modified documents cancel it, else the token is asked for.
    /// A quit asked meanwhile drops it.
    fn settle_switch(&mut self) {
        if self.quitting.is_some() {
            self.switch.stay();
            return;
        }
        let busy = self.launch.is_some() || self.committing();
        match self
            .switch
            .settle(self.disk.quit_step(&self.editor, false), busy)
        {
            Next::Wait => {}
            Next::Claim(root) => {
                let label = self.editor.root_label(&root);
                let shown = self.loader.start(format!("switching to {label}"));
                self.ask_launch_token(root, ProjectOpen::Switch, shown);
            }
            Next::Cancel(message) => {
                info!("{message}");
                self.editor.set_message(message);
                self.redraw_soon();
            }
        }
    }

    /// Asks the socket of `root`'s project on a worker whether a Querion
    /// runs there, handing it `token` if so.
    fn claim(&mut self, root: PathBuf, token: Option<String>, shown: Guard) {
        let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let project = walk::project_root(&root);
        let wanted = root.clone();
        let failed = root.clone();
        self.switch.claiming(root.clone());
        let started = self.workers.blocking_held(
            shown,
            move || {
                let claim = instance::claim(runtime.as_deref(), &project, &[], token.as_deref());
                Outcome::Claimed {
                    root,
                    claim: Some(claim),
                }
            },
            move |message| {
                warn!("cannot claim {}: {message}", failed.display());
                Outcome::Claimed {
                    root: failed,
                    claim: None,
                }
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.switch.failed(&wanted);
            self.editor.set_message(message);
            self.redraw_soon();
        }
    }

    /// The claim for a switch answered: a Querion running there took the
    /// window, so this one quits; else this one switches, unless another
    /// project was picked meanwhile or documents were modified.
    fn claimed(&mut self, root: &std::path::Path, claim: Option<instance::Claim>) {
        let (joined, listening) = match claim {
            None => {
                if self.switch.failed(root) {
                    let label = self.editor.root_label(root);
                    self.editor.set_message(format!("cannot switch to {label}"));
                    self.redraw_soon();
                }
                return;
            }
            Some(instance::Claim::Joined) => (true, None),
            Some(instance::Claim::Own(listening)) => (false, Some(listening)),
            Some(instance::Claim::Alone) => (false, None),
        };
        let step = self.disk.quit_step(&self.editor, false);
        let busy = self.committing() || self.quitting.is_some();
        match self.switch.claimed(root, joined, step, busy) {
            Claimed::Drop => {}
            Claimed::Quit => {
                info!("{} runs in another Querion, quitting", root.display());
                self.quitting = Some(false);
            }
            Claimed::Switch => self.switch_to(root, listening),
            Claimed::Cancel(message) => {
                info!("{message}");
                self.editor.set_message(message);
                self.redraw_soon();
            }
        }
    }

    /// Makes this Querion the one of `root`, in the focused window: the
    /// session left is written, the language servers stop, everything of
    /// it closes, and the new project's session is restored, or the
    /// dashboard shown.
    fn switch_to(&mut self, root: &std::path::Path, listening: Option<instance::Listening>) {
        info!("switching to {}", root.display());
        self.editor.show_window(self.focused).ok();
        self.sync_window();
        let project = walk::project_root(root);
        let restore = self.config.settings.config.restore_session;
        let files = self.saver.files_for(&project, restore);
        if let Some(job) = self.saver.switch(&self.editor, files.clone())
            && let Err(err) = job.run()
        {
            warn!("cannot save the session: {err}");
        }
        self.editor.leave_project();
        self.switch.switched();
        self.opening = false;
        self.requests();
        self.lsp.stop_all(&mut self.editor);
        if let Some(listening) = &listening {
            let spawner = self.workers.spawner();
            listening.deliver(move |joined| spawner.deliver(Outcome::Joined(joined)));
        }
        self.instance = listening;
        if let Err(err) = env::set_current_dir(root) {
            warn!("cannot change to {}: {err}", root.display());
        }
        self.editor.set_directories(root.to_path_buf(), project);
        self.retitle();
        self.editor
            .touch_project(ProjectAt::local(root.to_path_buf()), project::now());
        let (workspace, problem) = match files.as_ref().map(session::load_workspace) {
            Some(Ok(workspace)) => (workspace, None),
            Some(Err(problem)) => (None, Some(problem)),
            None => (None, None),
        };
        let restoring = workspace.is_some_and(|workspace| {
            self.editor.restore_session(workspace.active_first());
            self.editor.is_restoring()
        });
        if !restoring {
            self.editor.show_dashboard();
        }
        let label = self.editor.root_label(root);
        let message = match problem {
            Some(problem) => format!("switched to {label}; {problem}"),
            None => format!("switched to {label}"),
        };
        self.editor.set_message(message);
        self.requests();
        self.check_walk();
        self.recovery.sync(&self.editor, Instant::now(), false);
        self.redraw_soon();
    }

    /// Goes on with a waiting switch, then a waiting quit.
    fn settle(&mut self, event_loop: &ActiveEventLoop) {
        self.settle_switch();
        self.settle_quit(event_loop);
        self.say_saves();
    }

    /// What waits for the saves running says so in their place.
    fn say_saves(&mut self) {
        let wait = if self.quitting.is_some() {
            SaveWait::Quit
        } else if self.switch.waits() {
            SaveWait::Switch
        } else {
            SaveWait::Nothing
        };
        if std::mem::replace(&mut self.saves.wait, wait) != wait {
            for (name, says) in self.saves.running.values() {
                says.progress(wait.label(name));
            }
        }
    }

    /// The host of a remote Querion.
    fn host(&self) -> Option<&str> {
        self.backend.remote().map(Remote::host)
    }

    /// Gives the job runners what shows their work.
    fn share_loader(&mut self) {
        let loader = &self.loader;
        self.lsp.set_loader(loader.clone());
        self.database.set_loader(loader.clone());
        self.git.set_loader(loader.clone());
        self.git_log.set_loader(loader.clone());
        self.git_status.set_loader(loader.clone());
        self.git_commit.set_loader(loader.clone());
        self.git_reword.set_loader(loader.clone());
        self.git_sync.set_loader(loader.clone());
        self.git_branch.set_loader(loader.clone());
        self.git_conflict.set_loader(loader.clone());
    }

    /// Starts and ends what shows while the editor waits for it.
    fn follow(&mut self) {
        let Followed {
            paste,
            file_ops,
            log_jump,
        } = &mut self.followed;
        Followed::follow(
            paste,
            self.paste_deadline.is_some(),
            &self.loader,
            "pasting",
        );
        Followed::follow(
            log_jump,
            self.editor.git_log_jumping(),
            &self.loader,
            "loading history",
        );
        let batch = self.editor.file_ops_label();
        file_ops.take_if(|(op, _)| batch.as_ref().is_none_or(|(now, _)| now != op));
        if file_ops.is_none() {
            *file_ops = batch.map(|(op, label)| (op, self.loader.start(label)));
        }
    }

    /// Brings the loader and what loads up to `now` and asks for a frame
    /// of the focused window every `SPIN_STEP` while a spinner shows;
    /// every window gets one when what is said changed.
    fn animate(&mut self, now: Instant) {
        let silent = self.backend.remote().and_then(|remote| {
            let since = remote.client.silent_since(now)?;
            Some((format!("{} is not answering", remote.host()), since))
        });
        self.editor.activities_mut().set_silent(silent);
        let changed = self.editor.tick_activities(now);
        if changed {
            self.redraw_soon();
        }
        if !self.editor.is_animated() {
            self.spin = None;
        } else if self.spin.is_none_or(|due| due <= now) {
            self.spin = Some(now + SPIN_STEP);
            let focused = if self.shown == self.focused {
                self.running.as_ref()
            } else {
                self.parked
                    .get(&self.focused)
                    .and_then(|parts| parts.running.as_ref())
            };
            if let Some(running) = focused {
                running.window.request_redraw();
            }
        }
    }

    /// The step of the spinners at `now`.
    fn spinner(&self, now: Instant) -> usize {
        let steps = now.saturating_duration_since(self.started).as_millis() / SPIN_STEP.as_millis();
        usize::try_from(steps % querion_ui::SPINNER_STEPS as u128).unwrap_or_default()
    }

    /// Exits for a pending quit once no save or commit runs, unless it is not forced
    /// and documents are still modified, which cancels it.
    fn settle_quit(&mut self, event_loop: &ActiveEventLoop) {
        let Some(force) = self.quitting else {
            return;
        };
        if self.committing() {
            return;
        }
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
        self.parked.clear();
        event_loop.exit();
    }

    /// Closing one of several windows closes it alone. Closing the last
    /// one asks as `:quit-all` does; closing it again while that question
    /// is open or a quit waits for saves exits at once.
    fn close_requested(&mut self, event_loop: &ActiveEventLoop, window: querion_editor::WindowId) {
        if self.editor.windows().len() > 1 {
            if let Err(error) = self.editor.close_window(window) {
                warn!("close window: {error}");
            }
            self.requests();
            return;
        }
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

    /// Indexes a document's words on a worker; one that cannot start
    /// lets the next waiting one try.
    fn start_words(&mut self, job: WordsJob) {
        let mut next = Some(job);
        while let Some(job) = next.take() {
            let panicked = job.clone();
            let started = self.workers.blocking(
                move || Outcome::Words(job.run()),
                move |message| Outcome::Words(panicked.done(Err(message))),
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.indexes.finished();
                }
            }
        }
    }

    /// Hands a document's words to the editor and starts the next index.
    fn words_indexed(&mut self, done: WordsDone) {
        match done.result {
            Ok(set) => {
                let freed = self.editor.words_result(done.document, done.version, set);
                self.parses.free(freed);
            }
            Err(message) => debug!("word index: {message}"),
        }
        if let Some(next) = self.indexes.finished() {
            self.start_words(next);
        }
    }

    /// Parses on a worker; one that cannot start lets the waiting one
    /// of the same document text try.
    fn start_parse(&mut self, job: ParseJob) {
        let mut next = Some(job);
        while let Some(mut job) = next.take() {
            job.names = self.editor.language_names().clone();
            let (document, side) = (job.document, job.side);
            let panicked = job.clone();
            let started = self.workers.blocking(
                move || Outcome::Parsed(job.run()),
                move |message| Outcome::Parsed(panicked.done(Err(message))),
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.parses.finished(document, side);
                }
            }
        }
    }

    fn start_save(&mut self, job: SaveJob) {
        let unstarted = job.clone();
        let panicked = job.clone();
        let backend = self.backend.clone();
        let name = activity::name(&job.path);
        let shown = self.loader.start(self.saves.wait.label(&name));
        self.saves
            .running
            .insert(job.document, (name, shown.handle()));
        let started = self.workers.blocking_held(
            shown,
            move || Outcome::Saved(job.run_in(&backend)),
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
        let backend = self.backend.clone();
        let started = self.workers.blocking_held(
            self.loader.start("checking open files"),
            move || Outcome::Checked(disk::check_in(&backend, checks)),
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
            let mut changed = self.compositor.hover(hit);
            if let Hit::Dashboard { row: Some(row) } = hit {
                changed |= self.editor.hover_dashboard(row);
            }
            if changed {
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
                Hit::Picker { row: None } | Hit::PickerPreview => Ok(false),
                _ => {
                    self.editor.close_picker();
                    Ok(true)
                }
            };
            return self.report(result);
        }
        if self.editor.explorer().is_some() {
            let result = match hit {
                Hit::Explorer { row: Some(row) } => self.editor.click_explorer(row, count),
                Hit::Explorer { row: None } | Hit::PickerPreview => Ok(false),
                _ => {
                    self.editor.close_explorer();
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
            Hit::Breadcrumb { view, part } => (self.editor.click_breadcrumb(view, part, now), None),
            Hit::Tab { document } | Hit::TabEdge { document, .. } => {
                (self.editor.click_tab(document), None)
            }
            Hit::Dashboard { row: Some(row) } => {
                let how = if self.modifiers.control_key() {
                    ProjectOpen::NewWindow
                } else {
                    ProjectOpen::Switch
                };
                (self.editor.click_dashboard(row, how, now), None)
            }
            Hit::Panel { side, row } => (self.editor.click_panel(side, row, count), None),
            Hit::PanelTab { panel, .. } => (Ok(self.editor.click_panel_tab(panel)), None),
            Hit::DockEdge { side } => (Ok(false), Some(Held::Edge { side })),
            Hit::Minibuffer
            | Hit::Picker { .. }
            | Hit::Explorer { .. }
            | Hit::PickerPreview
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
            hit @ (Hit::Picker { .. } | Hit::Explorer { .. } | Hit::PickerPreview) => {
                self.picker_wheel(delta, hit == Hit::PickerPreview, now);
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
        | Hit::Status { view }
        | Hit::Breadcrumb { view, .. }) = self.hit()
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

    /// The wheel over the picker scrolls its list, or over the preview
    /// the preview, in steps of the focused view's wheel count.
    fn picker_wheel(&mut self, delta: MouseScrollDelta, preview: bool, now: Instant) {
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
        let scrolled = lines != 0
            && if preview {
                self.editor.scroll_picker_preview(lines)
            } else {
                self.editor.scroll_picker(lines)
            };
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
        let filtering = self
            .editor
            .explorer()
            .is_some_and(|explorer| explorer.mode() == ExplorerMode::Filter);
        let panel_filtering = match self.editor.focused_on() {
            Focus::Panel(id) => self
                .editor
                .panel(id)
                .is_some_and(|panel| panel.list().is_filtering()),
            Focus::View(_) => false,
        };
        let allowed = self.editor.mode() == Mode::Insert
            || prompting
            || filtering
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
        let cursor_visible = self.shown != self.focused || self.blink.visible();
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
        let mut asked = false;
        if let Some((rows, preview)) = self.compositor.picker_rows(&self.editor, text, input) {
            asked = self.editor.set_picker_room(rows, preview);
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
        let laid_out = Instant::now();
        let prepared = running
            .renderer
            .prepare(gpu, text, &scene, Viewport { size, scale });
        let prepared_at = Instant::now();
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
            Ok(Drawn::Presented) => self.presented([start, laid_out, prepared_at]),
            Ok(Drawn::Skipped) => {}
            Ok(Drawn::Retry) => window.request_redraw(),
            Err(error) => self.fail(event_loop, error.to_string()),
        }
        if asked {
            self.requests();
        }
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() || self.fatal.is_some() {
            return;
        }
        self.sync_window();
        let token = self.activation.take();
        self.unopened.insert(0, (self.shown, token));
        let others = self
            .editor
            .windows()
            .into_iter()
            .filter(|&id| id != self.shown);
        self.unopened.extend(others.map(|id| (id, None)));
        self.open_windows(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, Wake: Wake) {
        for (outcome, took) in self.workers.take_timed() {
            if let (Some(kind), Some(took)) = (job_kind(&outcome), took) {
                self.profile.job(kind, took);
            }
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
        let Some(window) = self.window_of(window_id) else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => {
                info!("window close requested");
                self.close_requested(event_loop, window);
            }
            WindowEvent::RedrawRequested => {
                self.in_window(window, false, |app| app.redraw(event_loop));
            }
            WindowEvent::Resized(size) => self.in_window(window, false, |app| {
                if let (Some(running), Some(gpu)) = (&mut app.running, &app.gpu) {
                    running.surface.resize(gpu, (size.width, size.height));
                    running.window.request_redraw();
                }
            }),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                debug!("scale factor {scale_factor}");
                self.in_window(window, false, |app| {
                    if let (Some(running), Some(gpu)) = (&mut app.running, &app.gpu) {
                        #[allow(clippy::cast_possible_truncation)]
                        let scale = scale_factor as f32;
                        running.scale = scale;
                        let size = running.window.inner_size();
                        running.surface.resize(gpu, (size.width, size.height));
                        running.window.request_redraw();
                    }
                });
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.in_window(window, false, |app| app.modifiers = modifiers.state());
            }
            WindowEvent::CursorMoved { position, .. } => self.in_window(window, false, |app| {
                if let Some(running) = &app.running {
                    let at = mouse::logical(position, running.scale);
                    app.pointer_moved(at, Instant::now());
                }
            }),
            WindowEvent::CursorLeft { .. } => self.in_window(window, false, |app| {
                if app.pointer.held.is_none() {
                    app.pointer.at = None;
                }
                if app.compositor.hover(Hit::None) {
                    app.redraw_soon();
                }
            }),
            WindowEvent::MouseInput { state, button, .. } => {
                let input = state == ElementState::Pressed;
                self.in_window(window, input, |app| {
                    app.pointer_button(button, state, Instant::now());
                });
            }
            WindowEvent::MouseWheel { delta, .. } => self.in_window(window, false, |app| {
                app.pointer_wheel(delta, Instant::now());
            }),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.in_window(window, true, |app| {
                    let now = Instant::now();
                    app.key(&event, now);
                    app.after_input(now);
                });
            }
            WindowEvent::Ime(Ime::Commit(text)) => self.in_window(window, true, |app| {
                let now = Instant::now();
                if let Err(error) = app.editor.insert_text(&text, now) {
                    warn!("input method: {error}");
                    app.editor.set_message(error.to_string());
                }
                app.after_input(now);
            }),
            WindowEvent::ActivationTokenDone { serial, token } => self.token_done(serial, token),
            WindowEvent::Occluded(occluded) => debug!("window {window} occluded {occluded}"),
            WindowEvent::Focused(focused) => {
                debug!("window {window} focused {focused}");
                if focused {
                    self.focused = window;
                    self.in_window(window, true, |app| {
                        app.check_files();
                        app.git.refresh_all(&mut app.editor, &app.workers);
                        app.editor.refresh_git_log();
                        app.editor.refresh_explorer();
                        app.editor.refresh_explorer_git();
                        app.requests();
                        app.redraw_soon();
                    });
                }
            }
            _ => {}
        }
        self.settle(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        self.token_timed_out(now);
        if self.running.is_some() || !self.parked.is_empty() {
            self.open_windows(event_loop);
        }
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
        if self.lsp.tick(&mut self.editor, &self.workers, now) {
            self.requests();
            self.redraw_soon();
        }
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
            self.lsp.deadline(),
            self.editor.deadline(),
            self.spin,
            self.editor.activity_deadline(now),
            self.pointer.autoscroll,
            self.launch.as_ref().map(|launch| launch.deadline),
            self.window_tokens
                .iter()
                .map(|(.., deadline)| *deadline)
                .min(),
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
        use querion_editor::{SearchKind, TagAction};

        for kind in [
            PromptKind::Command,
            PromptKind::Search(SearchKind::Forward),
            PromptKind::SurroundTag(TagAction::Add),
            PromptKind::Rename,
            PromptKind::Branch,
            PromptKind::Answer,
        ] {
            assert!(ime_prompt(&kind), "{kind:?}");
        }
        for kind in [
            PromptKind::Quit { save: true },
            PromptKind::Recover,
            PromptKind::FileQuestion,
            PromptKind::GitAbort,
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
    fn jump_labels_follow_the_config_on_start_and_reload() {
        let mut editor = Editor::with_builtin_commands();
        let mut config = Config::defaults();
        apply_settings(&mut editor, &config);
        assert_eq!(editor.jump_labels(), config.jump_labels.as_slice());
        config.jump_labels = vec!['a', 'o', 'e'];
        apply_settings(&mut editor, &config);
        assert_eq!(editor.jump_labels(), ['a', 'o', 'e']);
    }

    #[test]
    fn search_labels_follow_the_config_on_start_and_reload() {
        let mut editor = Editor::with_builtin_commands();
        let mut config = Config::defaults();
        apply_settings(&mut editor, &config);
        assert!(!editor.search_labels());
        config.search_labels = true;
        apply_settings(&mut editor, &config);
        assert!(editor.search_labels());
    }

    #[test]
    fn code_blocks_follow_the_config_on_start_and_reload() {
        let mut editor = Editor::with_builtin_commands();
        let mut config = Config::defaults();
        apply_settings(&mut editor, &config);
        assert!(editor.code_blocks_on());
        config.code_blocks = false;
        apply_settings(&mut editor, &config);
        assert!(!editor.code_blocks_on());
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
    fn breadcrumb_symbols_are_kept_unless_breadcrumbs_are_off() {
        let mut editor = Editor::with_builtin_commands();
        let mut config = Config::defaults();
        assert!(!editor.breadcrumbs_on());
        apply_settings(&mut editor, &config);
        assert!(editor.breadcrumbs_on());
        config.breadcrumbs = Breadcrumbs::Symbols;
        apply_settings(&mut editor, &config);
        assert!(editor.breadcrumbs_on());
        config.breadcrumbs = Breadcrumbs::Off;
        apply_settings(&mut editor, &config);
        assert!(!editor.breadcrumbs_on());
    }

    #[test]
    fn color_preview_comes_from_the_config_and_reload_keeps_the_toggle() {
        let mut editor = Editor::with_builtin_commands();
        let mut config = Config::defaults();
        apply_settings(&mut editor, &config);
        assert!(editor.color_preview());
        config.color_preview = false;
        editor.set_color_preview_shown(false);
        apply_settings(&mut editor, &config);
        assert!(!editor.color_preview());
        assert!(!editor.color_preview_shown());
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
                problems: PanelDock::Left,
                locations: PanelDock::Right,
                database: PanelDock::Bottom,
                preview_panel_selection: false,
            },
            ..Config::defaults()
        };
        assert_eq!(
            panel_settings(&config),
            PanelSettings {
                left_size: 20,
                right_size: 50,
                bottom_size: 8,
                problems: DockSide::Left,
                locations: DockSide::Right,
                database: DockSide::Bottom,
                preview: false,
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
                breadcrumbs: BreadcrumbsMode::Full,
                picker_hints: true,
                icons: true,
            }
        );
        let config = Config {
            line_numbers: LineNumbers::Off,
            tab_bar: TabBar::Never,
            breadcrumbs: Breadcrumbs::Off,
            picker_hints: false,
            icons: false,
            ..Config::defaults()
        };
        assert_eq!(
            options(&config),
            Options {
                line_numbers: UiLineNumbers::Off,
                tab_bar: TabBarMode::Never,
                breadcrumbs: BreadcrumbsMode::Off,
                picker_hints: false,
                icons: false,
            }
        );
        for (mode, shown) in [
            (Breadcrumbs::File, BreadcrumbsMode::File),
            (Breadcrumbs::Symbols, BreadcrumbsMode::Symbols),
        ] {
            let config = Config {
                breadcrumbs: mode,
                ..Config::defaults()
            };
            assert_eq!(options(&config).breadcrumbs, shown);
        }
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
            picker_group: Color::rgba(93, 0, 0, 93),
            picker_match: Color::rgba(15, 0, 0, 15),
            tree_guide: Color::rgba(94, 0, 0, 94),
            gutter_background: Color::rgba(65, 0, 0, 65),
            line_number: Color::rgba(18, 0, 0, 18),
            line_number_current: Color::rgba(19, 0, 0, 19),
            mark: Color::rgba(20, 0, 0, 20),
            scrollbar: Color::rgba(21, 0, 0, 21),
            scrollbar_focused: Color::rgba(22, 0, 0, 22),
            scrollbar_hit: Color::rgba(23, 0, 0, 23),
            popup_background: Color::rgba(24, 0, 0, 24),
            markup_heading: Color::rgba(26, 0, 0, 26),
            markup_code: Color::rgba(27, 0, 0, 27),
            markup_link: Color::rgba(28, 0, 0, 28),
            signature_active: Color::rgba(29, 0, 0, 29),
            explorer_dir: Color::rgba(30, 0, 0, 30),
            explorer_error: Color::rgba(31, 0, 0, 31),
            panel_background: Color::rgba(32, 0, 0, 32),
            git_lane_1: Color::rgba(33, 0, 0, 33),
            git_lane_2: Color::rgba(34, 0, 0, 34),
            git_lane_3: Color::rgba(35, 0, 0, 35),
            git_lane_4: Color::rgba(36, 0, 0, 36),
            git_lane_5: Color::rgba(37, 0, 0, 37),
            git_lane_6: Color::rgba(38, 0, 0, 38),
            git_lane_7: Color::rgba(39, 0, 0, 39),
            git_lane_8: Color::rgba(40, 0, 0, 40),
            git_head: Color::rgba(41, 0, 0, 41),
            git_branch: Color::rgba(42, 0, 0, 42),
            git_remote: Color::rgba(43, 0, 0, 43),
            git_tag: Color::rgba(44, 0, 0, 44),
            diff_added: Color::rgba(45, 0, 0, 45),
            diff_changed: Color::rgba(46, 0, 0, 46),
            diff_deleted: Color::rgba(47, 0, 0, 47),
            diff_added_background: Color::rgba(48, 0, 0, 48),
            diff_added_word: Color::rgba(49, 0, 0, 49),
            diff_deleted_background: Color::rgba(50, 0, 0, 50),
            diff_deleted_word: Color::rgba(51, 0, 0, 51),
            conflict: Color::rgba(52, 0, 0, 52),
            conflict_ours_background: Color::rgba(53, 0, 0, 53),
            conflict_theirs_background: Color::rgba(54, 0, 0, 54),
            conflict_base_background: Color::rgba(55, 0, 0, 55),
            code_block_1: Color::rgba(56, 0, 0, 56),
            code_block_2: Color::rgba(57, 0, 0, 57),
            code_block_3: Color::rgba(58, 0, 0, 58),
            code_block_4: Color::rgba(59, 0, 0, 59),
            code_block_scope: Color::rgba(60, 0, 0, 60),
            jump_label: Color::rgba(61, 0, 0, 61),
            jump_label_background: Color::rgba(62, 0, 0, 62),
            jump_label_preview: Color::rgba(63, 0, 0, 63),
            jump_target: Color::rgba(64, 0, 0, 64),
            snippet_tabstop: Color::rgba(90, 0, 0, 90),
            inlay_foreground: Color::rgba(91, 0, 0, 91),
            inlay_background: Color::rgba(92, 0, 0, 92),
            file_icon: Color::rgba(67, 0, 0, 67),
            file_icon_rust: Color::rgba(68, 0, 0, 68),
            file_icon_config: Color::rgba(69, 0, 0, 69),
            file_icon_json: Color::rgba(70, 0, 0, 70),
            file_icon_markdown: Color::rgba(71, 0, 0, 71),
            file_icon_shell: Color::rgba(72, 0, 0, 72),
            file_icon_python: Color::rgba(73, 0, 0, 73),
            file_icon_javascript: Color::rgba(74, 0, 0, 74),
            file_icon_typescript: Color::rgba(75, 0, 0, 75),
            file_icon_vue: Color::rgba(76, 0, 0, 76),
            file_icon_html: Color::rgba(77, 0, 0, 77),
            file_icon_css: Color::rgba(78, 0, 0, 78),
            file_icon_c: Color::rgba(79, 0, 0, 79),
            file_icon_go: Color::rgba(80, 0, 0, 80),
            file_icon_lua: Color::rgba(81, 0, 0, 81),
            file_icon_php: Color::rgba(82, 0, 0, 82),
            file_icon_git: Color::rgba(83, 0, 0, 83),
            file_icon_docker: Color::rgba(84, 0, 0, 84),
            file_icon_make: Color::rgba(85, 0, 0, 85),
            file_icon_image: Color::rgba(86, 0, 0, 86),
            file_icon_archive: Color::rgba(87, 0, 0, 87),
            file_icon_lock: Color::rgba(88, 0, 0, 88),
            file_icon_license: Color::rgba(89, 0, 0, 89),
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
                picker_group: Rgba::new(93, 0, 0, 93),
                picker_match: Rgba::new(15, 0, 0, 15),
                tree_guide: Rgba::new(94, 0, 0, 94),
                gutter_background: Rgba::new(65, 0, 0, 65),
                line_number: Rgba::new(18, 0, 0, 18),
                line_number_current: Rgba::new(19, 0, 0, 19),
                mark: Rgba::new(20, 0, 0, 20),
                scrollbar: Rgba::new(21, 0, 0, 21),
                scrollbar_focused: Rgba::new(22, 0, 0, 22),
                scrollbar_hit: Rgba::new(23, 0, 0, 23),
                popup_background: Rgba::new(24, 0, 0, 24),
                markup_heading: Rgba::new(26, 0, 0, 26),
                markup_code: Rgba::new(27, 0, 0, 27),
                markup_link: Rgba::new(28, 0, 0, 28),
                signature_active: Rgba::new(29, 0, 0, 29),
                explorer_dir: Rgba::new(30, 0, 0, 30),
                explorer_error: Rgba::new(31, 0, 0, 31),
                panel_background: Rgba::new(32, 0, 0, 32),
                git_lanes: [33, 34, 35, 36, 37, 38, 39, 40].map(|n| Rgba::new(n, 0, 0, n)),
                git_head: Rgba::new(41, 0, 0, 41),
                git_branch: Rgba::new(42, 0, 0, 42),
                git_remote: Rgba::new(43, 0, 0, 43),
                git_tag: Rgba::new(44, 0, 0, 44),
                diff_added: Rgba::new(45, 0, 0, 45),
                diff_changed: Rgba::new(46, 0, 0, 46),
                diff_deleted: Rgba::new(47, 0, 0, 47),
                diff_added_background: Rgba::new(48, 0, 0, 48),
                diff_added_word: Rgba::new(49, 0, 0, 49),
                diff_deleted_background: Rgba::new(50, 0, 0, 50),
                diff_deleted_word: Rgba::new(51, 0, 0, 51),
                conflict: Rgba::new(52, 0, 0, 52),
                conflict_ours_background: Rgba::new(53, 0, 0, 53),
                conflict_theirs_background: Rgba::new(54, 0, 0, 54),
                conflict_base_background: Rgba::new(55, 0, 0, 55),
                code_blocks: [56, 57, 58, 59].map(|n| Rgba::new(n, 0, 0, n)),
                code_block_scope: Rgba::new(60, 0, 0, 60),
                jump_label: Rgba::new(61, 0, 0, 61),
                jump_label_background: Rgba::new(62, 0, 0, 62),
                jump_label_preview: Rgba::new(63, 0, 0, 63),
                jump_target: Rgba::new(64, 0, 0, 64),
                snippet_tabstop: Rgba::new(90, 0, 0, 90),
                inlay_foreground: Rgba::new(91, 0, 0, 91),
                inlay_background: Rgba::new(92, 0, 0, 92),
                file_icons: std::array::from_fn(|n| {
                    let n = u8::try_from(n).map_or(0, |n| n + 67);
                    Rgba::new(n, 0, 0, n)
                }),
                syntax: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn word_completion_follows_the_config() {
        let mut config = Config::defaults();
        assert!(completion_settings(&config).words);
        let mut editor = Editor::with_builtin_commands();
        config.word_completion = false;
        apply_settings(&mut editor, &config);
        assert!(!editor.popups().settings().words);
        config.word_completion = true;
        apply_settings(&mut editor, &config);
        assert!(editor.popups().settings().words);
    }

    #[test]
    fn syntax_completion_follows_the_config() {
        let mut config = Config::defaults();
        assert!(completion_settings(&config).syntax);
        let mut editor = Editor::with_builtin_commands();
        config.syntax_completion = false;
        apply_settings(&mut editor, &config);
        assert!(!editor.popups().settings().syntax);
        config.syntax_completion = true;
        apply_settings(&mut editor, &config);
        assert!(editor.popups().settings().syntax);
    }

    #[test]
    fn path_completion_follows_the_config() {
        let mut config = Config::defaults();
        assert!(completion_settings(&config).paths);
        let mut editor = Editor::with_builtin_commands();
        config.path_completion = false;
        apply_settings(&mut editor, &config);
        assert!(!editor.popups().settings().paths);
        config.path_completion = true;
        apply_settings(&mut editor, &config);
        assert!(editor.popups().settings().paths);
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
        saved.set_directories(PathBuf::from("/p"), PathBuf::from("/p"));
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

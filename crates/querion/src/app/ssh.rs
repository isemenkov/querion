//! A remote Querion's side of the event loop: the connection's states and
//! questions, the target placed once connected, and which requests go
//! over SFTP, stay in memory, or are refused.

use std::collections::BTreeMap;
use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Instant;

use log::{debug, info, warn};
use querion_editor::remote::RemoteStatus;
use querion_editor::{Answer, FileOpFailure, FileOpsOutcome, Place, ProjectOpen, Request};
use querion_remote::{Target, TargetPath};

use super::{App, Outcome};
use crate::activity::{Guard, Loader};
use crate::instance;
use crate::remote::{self, Asker, Backend, Client, Remote, Spawn, State, ssh_config};
use crate::workers::Spawner;

/// What a remote Querion's connection tells the event loop.
#[derive(Debug)]
pub(super) enum RemoteEvent {
    State(State),
    /// Ssh asks `prompt`; the answer goes to `reply`, `None` refusing.
    Ask {
        prompt: String,
        reply: mpsc::Sender<Option<Answer>>,
    },
    /// Where the target points, once connected, and what shows until the
    /// project is entered.
    Placed {
        result: io::Result<remote::Place>,
        shown: Option<Guard>,
    },
    /// The project's socket claimed for the place.
    Claimed {
        place: remote::Place,
        claim: instance::Claim,
        shown: Option<Guard>,
    },
}

/// A remote Querion's own state in the app.
#[derive(Debug, Default)]
pub(super) struct RemoteApp {
    asks: BTreeMap<u64, mpsc::Sender<Option<Answer>>>,
    next_ask: u64,
    /// The target's place once known: requests that need the working
    /// directory or the project root wait for it.
    place: Option<remote::Place>,
    /// Whether the place is being found or its socket claimed.
    placing: bool,
    pub(super) home: Option<PathBuf>,
    /// The `ssh://` target `ssh_connect` starts a Querion on once the
    /// activation token arrives.
    pub(super) launch: Option<String>,
    lsp_logged: bool,
}

/// What a remote Querion does with a request.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    /// Carried out as in a local Querion, through the backend.
    Here,
    /// Needs the place, or a message says it is not there yet.
    Placed,
    /// Refused with this message.
    Refused(&'static str),
    /// Dropped: what answers it would find nothing remotely.
    Idle,
}

/// The route of every request in a remote Querion. No wildcard: a new
/// request needs a decision here, so none reads a local file by a remote
/// path.
#[allow(clippy::match_same_arms)]
#[allow(clippy::too_many_lines)]
fn route(request: &Request) -> Route {
    match request {
        Request::Open { .. }
        | Request::Reread { .. }
        | Request::Save { .. }
        | Request::Recover { .. }
        | Request::ScanRecovery
        | Request::Preview { .. }
        | Request::SshReconnect
        | Request::SshConnect { .. }
        | Request::RemoteAnswer { .. } => Route::Here,
        Request::ListFiles { .. }
        | Request::ListDir { .. }
        | Request::PreviewDir { .. }
        | Request::ListPathDir { .. } => Route::Placed,
        Request::Quit { .. }
        | Request::NewWindow { .. }
        | Request::CloseWindow { .. }
        | Request::OpenProject { .. }
        | Request::SshHosts { .. }
        | Request::DatabaseConnect { .. }
        | Request::DatabaseRun { .. }
        | Request::DatabaseExport { .. }
        | Request::DatabaseExportPath { .. }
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
        | Request::DatabaseDockerAccount { .. }
        | Request::DatabaseEnv { .. }
        | Request::DatabaseEdit { .. }
        | Request::ProfileReport
        | Request::SetSelection { .. }
        | Request::Paste { .. }
        | Request::CopyLocation { .. }
        | Request::OpenUrl { .. }
        | Request::ReloadConfig
        | Request::SetTheme { .. }
        | Request::FindAll { .. }
        | Request::IndexWords { .. }
        | Request::Parse { .. }
        | Request::ParseBase { .. }
        | Request::RankPicker { .. }
        | Request::PreviewColors { .. }
        | Request::SyntaxSymbols { .. }
        | Request::CancelGrep { .. }
        | Request::DidChange { .. }
        | Request::DidSave { .. }
        | Request::DidClose { .. }
        | Request::RestartLanguageServer { .. }
        | Request::Run { .. }
        | Request::Hover { .. }
        | Request::Completion { .. }
        | Request::Resolve { .. }
        | Request::SignatureHelp { .. }
        | Request::DocumentSymbols { .. }
        | Request::DocumentColors { .. }
        | Request::WorkspaceSymbols { .. }
        | Request::Goto { .. }
        | Request::PrepareRename { .. }
        | Request::Rename { .. }
        | Request::CodeActions { .. }
        | Request::ChooseAction { .. }
        | Request::EditDone { .. }
        | Request::WillRenameFiles { .. } => Route::Here,
        Request::OpenLog => Route::Refused("log"),
        Request::Grep { .. } => Route::Refused("project search is not available over ssh"),
        Request::ResolveFileOps { .. } | Request::FileOp { .. } => {
            Route::Refused("file operations are not available over ssh")
        }
        Request::Format { .. } => Route::Refused("formatting is not available over ssh"),
        Request::DatabaseOpen { .. } => Route::Refused("sqlite files are not available over ssh"),
        Request::DatabaseConfig => {
            Route::Refused("databases.toml is not editable over ssh; edit it on this machine")
        }
        Request::DatabaseConsole { .. } => {
            Route::Refused("console files are not available over ssh")
        }
        Request::LanguageServer { .. }
        | Request::GitRepo { .. }
        | Request::GitForget { .. }
        | Request::GitDiff { .. }
        | Request::GitWriteIndex { .. }
        | Request::GitStatus { .. }
        | Request::ProjectHead { .. }
        | Request::ExplorerGitStatus { .. }
        | Request::GitStageFiles { .. }
        | Request::GitOperation { .. }
        | Request::GitCommitMessage { .. }
        | Request::GitCommitComments { .. }
        | Request::GitCommit { .. }
        | Request::GitRewordMessage { .. }
        | Request::GitReword(_)
        | Request::GitSwitchRefs { .. }
        | Request::GitSwitch { .. }
        | Request::GitBranchCreate { .. }
        | Request::GitSync { .. }
        | Request::GitSyncAnswer { .. }
        | Request::GitSyncCancel { .. }
        | Request::GitLogLoad { .. }
        | Request::GitLogMore { .. }
        | Request::GitLogStop { .. }
        | Request::GitLogRefs { .. }
        | Request::GitLogShow { .. }
        | Request::GitCommitFiles { .. }
        | Request::GitCommitFile { .. }
        | Request::PreviewDiff { .. }
        | Request::PreviewCommit { .. } => Route::Idle,
    }
}

/// The client of `target`: its states and questions delivered to the
/// event loop, its ssh asking through Querion's own binary.
pub(super) fn client(
    target: &Target,
    groups: crate::lsp::Groups,
    spawner: &Spawner<Outcome>,
    loader: Loader,
) -> Arc<Client> {
    let events = {
        let spawner = spawner.clone();
        Arc::new(move |state| spawner.deliver(Outcome::Remote(RemoteEvent::State(state))))
    };
    let runtime = env::var_os("XDG_RUNTIME_DIR");
    let uid = rustix::process::getuid();
    let asker = match (
        env::current_exe(),
        crate::askpass::socket_dir(runtime.as_deref(), uid),
    ) {
        (Ok(program), Ok(sockets)) => {
            let spawner = spawner.clone();
            Some(Asker {
                program,
                sockets,
                uid,
                ask: Arc::new(move |prompt| {
                    let (reply, answer) = mpsc::channel();
                    spawner.deliver(Outcome::Remote(RemoteEvent::Ask { prompt, reply }));
                    answer
                }),
            })
        }
        (Err(err), _) | (_, Err(err)) => {
            warn!("ssh cannot ask for passwords: {err}");
            None
        }
    };
    Client::new(
        target.host.clone(),
        Spawn::ssh(target),
        asker,
        groups,
        events,
        loader,
    )
}

/// The target's path as `opening <path> on <host>` says it.
fn shown_path(path: &TargetPath) -> String {
    match path {
        TargetPath::Absolute(path) => path.display().to_string(),
        TargetPath::Home(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        TargetPath::Home(rest) => format!("~/{}", rest.display()),
    }
}

impl App {
    /// The window title: the project's name, `Querion`, then the host in
    /// a remote Querion.
    pub(super) fn title(&self) -> String {
        title(
            self.editor.project_name().as_deref(),
            self.backend.remote().map(Remote::host),
        )
    }

    /// Starts connecting a remote Querion and finding where its target
    /// points.
    pub(super) fn start_remote(&mut self) {
        let Some(remote) = self.backend.remote().cloned() else {
            return;
        };
        info!("remote Querion on {}", remote.target);
        self.place_remote(remote);
    }

    fn place_remote(&mut self, remote: Remote) {
        self.remote.placing = true;
        let loader = self.loader.clone();
        let path = shown_path(&remote.target.path);
        let started = self.workers.blocking(
            move || {
                let connected = remote.client.session().is_ok();
                let shown =
                    connected.then(|| loader.start(format!("opening {path} on {}", remote.host())));
                let result = Backend::place(&remote);
                Outcome::Remote(RemoteEvent::Placed { result, shown })
            },
            |message| {
                Outcome::Remote(RemoteEvent::Placed {
                    result: Err(io::Error::other(message)),
                    shown: None,
                })
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.place_failed(message);
        }
    }

    /// The place will not be known: what waits for it ends, and the
    /// dashboard keeps the reason.
    fn place_failed(&mut self, message: String) {
        self.remote.placing = false;
        self.editor.remote_place_failed(&message);
        self.editor.set_remote_error(message.clone());
        self.editor.set_message(message);
    }

    pub(super) fn remote_event(&mut self, event: RemoteEvent) {
        match event {
            RemoteEvent::State(state) => self.remote_state(state),
            RemoteEvent::Ask { prompt, reply } => {
                self.remote.next_ask += 1;
                let ask = self.remote.next_ask;
                self.remote.asks.insert(ask, reply);
                self.editor.ssh_ask(ask, prompt);
            }
            RemoteEvent::Placed {
                result: Ok(place),
                shown,
            } => self.claim_remote(place, shown),
            RemoteEvent::Placed {
                result: Err(err), ..
            } => {
                let host = self
                    .backend
                    .remote()
                    .map_or_default(|r| r.host().to_owned());
                let message = match err.kind() {
                    io::ErrorKind::NotConnected | io::ErrorKind::ConnectionAborted => {
                        err.to_string()
                    }
                    _ => format!("cannot open {host}: {err}"),
                };
                warn!("{message}");
                self.place_failed(message);
            }
            RemoteEvent::Claimed {
                place,
                claim,
                shown,
            } => {
                self.enter_remote(place, claim);
                self.requests();
                drop(shown);
            }
        }
        self.requests();
        self.redraw_soon();
    }

    fn remote_state(&mut self, state: State) {
        let status = match &state {
            State::Connecting => RemoteStatus::Connecting,
            State::Connected => RemoteStatus::Connected,
            State::Lost(_) | State::Failed(_) => RemoteStatus::Down,
        };
        if state != State::Connecting {
            self.editor.ssh_questions_end();
            for (_, reply) in std::mem::take(&mut self.remote.asks) {
                reply.send(None).ok();
            }
        }
        match state {
            State::Lost(message) | State::Failed(message) => {
                self.editor.set_remote_error(message.clone());
                self.editor.set_message(message);
            }
            State::Connected if self.remote.place.is_some() => {
                let host = self
                    .backend
                    .remote()
                    .map_or_default(|r| r.host().to_owned());
                self.editor.set_message(format!("connected to {host}"));
                self.check_files();
            }
            State::Connected | State::Connecting => {}
        }
        self.editor.set_remote_status(status);
    }

    /// Claims the socket of the place's project on the target: a Querion
    /// running there takes the file and this one quits.
    fn claim_remote(&mut self, place: remote::Place, shown: Option<Guard>) {
        let Some(remote) = self.backend.remote() else {
            return;
        };
        let target = remote.target.authority();
        let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let token: Option<String> = None;
        let files: Vec<PathBuf> = place.file.iter().cloned().collect();
        let fallback = place.clone();
        let started = self.workers.blocking(
            move || {
                let claim = instance::claim_on(
                    runtime.as_deref(),
                    Some(&target),
                    &place.root,
                    &files,
                    token.as_deref(),
                );
                Outcome::Remote(RemoteEvent::Claimed {
                    place,
                    claim,
                    shown,
                })
            },
            move |_| {
                Outcome::Remote(RemoteEvent::Claimed {
                    place: fallback,
                    claim: instance::Claim::Alone,
                    shown: None,
                })
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.place_failed(message);
        }
    }

    /// Takes the place: working directory and root set, the session of
    /// the root on the target restored, or the named file opened.
    fn enter_remote(&mut self, place: remote::Place, claim: instance::Claim) {
        self.remote.placing = false;
        let listening = match claim {
            instance::Claim::Joined => {
                info!("{} runs in another Querion, quitting", place.root.display());
                self.quitting = Some(false);
                return;
            }
            instance::Claim::Own(listening) => Some(listening),
            instance::Claim::Alone => None,
        };
        if let Some(listening) = &listening {
            let spawner = self.workers.spawner();
            listening.deliver(move |joined| spawner.deliver(Outcome::Joined(joined)));
        }
        self.instance = listening;
        info!(
            "remote working directory {}, project root {}",
            place.dir.display(),
            place.root.display()
        );
        self.remote.home = self
            .backend
            .remote()
            .and_then(|remote| remote.client.session().ok())
            .map(|session| session.home.clone());
        self.editor.set_remote_home(self.remote.home.clone());
        self.editor
            .set_directories(place.dir.clone(), place.root.clone());
        self.retitle();
        let restore = self.config.settings.config.restore_session;
        let files = self
            .saver
            .files_for(&place.root, restore && place.file.is_none());
        if let Some(job) = self.saver.switch(&self.editor, files.clone())
            && let Err(err) = job.run()
        {
            warn!("cannot save the session: {err}");
        }
        let file = place.file.clone();
        self.remote.place = Some(place);
        self.editor.set_remote_placed();
        if let Some(file) = file {
            self.open_file(&file, Place::Focused);
        } else {
            let workspace = files
                .as_ref()
                .filter(|_| restore)
                .map(crate::session::load_workspace);
            match workspace {
                Some(Ok(Some(workspace))) => {
                    self.editor.restore_session(workspace.active_first());
                }
                Some(Err(problem)) => self.editor.set_message(problem),
                Some(Ok(None)) | None => {}
            }
        }
        self.check_walk();
    }

    /// `path` as typed in a remote Querion: `~` the remote home, relative
    /// to the remote working directory.
    pub(super) fn remote_typed(&self, typed: &Path) -> io::Result<PathBuf> {
        let not_yet = || {
            let host = self
                .backend
                .remote()
                .map_or_default(|r| r.host().to_owned());
            io::Error::new(
                io::ErrorKind::NotConnected,
                format!("connecting to {host}…"),
            )
        };
        if typed.is_absolute() {
            return Ok(typed.to_path_buf());
        }
        if let Ok(rest) = typed.strip_prefix("~") {
            let home = self.remote.home.as_ref().ok_or_else(not_yet)?;
            return Ok(if rest.as_os_str().is_empty() {
                home.clone()
            } else {
                home.join(rest)
            });
        }
        if self.remote.place.is_none() {
            return Err(not_yet());
        }
        Ok(self.editor.working_dir().join(typed))
    }

    /// Takes the requests a remote Querion refuses or drops, and those
    /// that wait for the place; the rest is returned to be carried out.
    pub(super) fn route_remote(&mut self, request: Request) -> Option<Request> {
        if !self.backend.is_remote() {
            return Some(request);
        }
        match route(&request) {
            Route::Here => Some(request),
            Route::Placed if self.remote.place.is_some() => Some(request),
            Route::Placed => {
                if !self.remote.placing {
                    self.not_placed(&request);
                }
                None
            }
            Route::Refused(message) => {
                self.refuse(request, message);
                None
            }
            Route::Idle => {
                if let Request::LanguageServer { .. } = request
                    && !self.remote.logged_lsp()
                {
                    info!("no language servers start over ssh");
                }
                None
            }
        }
    }

    /// Answers a listing that will not get its place; while the place is
    /// being found, listings wait and are asked again with it.
    fn not_placed(&mut self, request: &Request) {
        let Some(remote) = self.editor.remote() else {
            return;
        };
        let message = remote
            .error
            .clone()
            .unwrap_or_else(|| format!("not connected to {}", remote.host));
        match request {
            Request::ListFiles { picker, .. } => {
                self.editor.picker_error(*picker, &message);
            }
            Request::ListDir {
                explorer,
                generation,
                ..
            } => {
                self.editor
                    .explorer_list_failed(*explorer, *generation, &message);
            }
            _ => {}
        }
    }

    fn refuse(&mut self, request: Request, message: &str) {
        match request {
            Request::OpenLog => {
                let message = match &self.log {
                    Some(path) => format!("the log is at {}", path.display()),
                    None => "no log file, logging to stderr".to_owned(),
                };
                self.editor.set_message(message);
            }
            Request::Grep {
                picker,
                search,
                root,
                pattern,
                options,
                documents,
            } => {
                let job =
                    crate::grep::GrepJob::new(picker, search, root, pattern, options, documents);
                self.grepped(job.failed(message.to_owned()));
            }
            Request::ResolveFileOps { op, .. } | Request::FileOp { op, .. } => {
                let failed = FileOpsOutcome {
                    failed: Some(FileOpFailure::new(message.to_owned())),
                    ..FileOpsOutcome::default()
                };
                self.editor.file_ops_done(op, failed);
            }
            Request::Format { document, seq, .. } => {
                self.editor
                    .format_result(document, seq, Err(message.into()), Instant::now());
            }
            _ => self.editor.set_message(message),
        }
    }

    /// The answer to ssh's question `ask`.
    pub(super) fn remote_answer(&mut self, ask: u64, answer: Option<Answer>) {
        if let Some(reply) = self.remote.asks.remove(&ask) {
            reply.send(answer).ok();
        }
    }

    /// `ssh_reconnect`: the next request may connect, and one starts.
    pub(super) fn ssh_reconnect(&mut self) {
        let Some(remote) = self.backend.remote().cloned() else {
            self.editor.set_message("not connected over ssh");
            return;
        };
        if !remote.client.allow_retry() {
            return;
        }
        if self.remote.place.is_none() {
            self.place_remote(remote);
            return;
        }
        let started = self.workers.blocking(
            move || {
                let state = match remote.client.session() {
                    Ok(_) => State::Connected,
                    Err(err) => State::Failed(err.to_string()),
                };
                Outcome::Remote(RemoteEvent::State(state))
            },
            |message| Outcome::Remote(RemoteEvent::State(State::Failed(message))),
        );
        if let Err(message) = started {
            warn!("{message}");
        }
    }

    /// `ssh_connect`'s target: a Querion is started on it, given the
    /// activation token once the compositor sends it.
    pub(super) fn ssh_connect(&mut self, target: String) {
        if let Err(err) = Target::parse(target.as_bytes()) {
            self.editor.set_message(format!("{target}: {err}"));
            return;
        }
        if self.launch.is_some() {
            return;
        }
        let shown = self.loader.start(format!("starting Querion on {target}"));
        self.remote.launch = Some(target);
        let dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        self.ask_launch_token(dir, ProjectOpen::NewWindow, shown);
    }

    /// Reads the ssh config's hosts on a worker for the target prompt.
    pub(super) fn read_ssh_hosts(&self, seq: u64) {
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

    /// Starts a Querion on `target` in `dir`.
    pub(super) fn launch_ssh(&mut self, dir: &Path, target: &str, token: Option<&str>) {
        let started = env::current_exe().and_then(|exe| {
            let mut command = crate::project::command(&exe, dir, token);
            command.arg("--").arg(target);
            crate::project::start(command)
        });
        match started {
            Ok(()) => {
                info!("started Querion on {target}");
                self.editor
                    .set_message(format!("started Querion on {target}"));
            }
            Err(err) => {
                warn!("cannot start Querion on {target}: {err}");
                self.editor
                    .set_message(format!("cannot start Querion on {target}: {err}"));
            }
        }
        self.redraw_soon();
    }
}

impl RemoteApp {
    /// False the first time: the missing servers are logged once.
    fn logged_lsp(&mut self) -> bool {
        std::mem::replace(&mut self.lsp_logged, true)
    }
}

/// `<name> — Querion — <host>`, the name and the host left out without.
fn title(name: Option<&str>, host: Option<&str>) -> String {
    let mut title = name.map_or_default(|name| format!("{name} — "));
    title.push_str("Querion");
    if let Some(host) = host {
        title.push_str(" — ");
        title.push_str(host);
    }
    title
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use querion_editor::Request;

    use super::{Route, route, title};

    #[test]
    fn title_names_the_project_then_querion_then_the_host() {
        assert_eq!(title(None, None), "Querion");
        assert_eq!(title(Some("querion"), None), "querion — Querion");
        assert_eq!(title(None, Some("box")), "Querion — box");
        assert_eq!(
            title(Some("querion"), Some("box")),
            "querion — Querion — box"
        );
    }

    #[test]
    fn git_and_servers_are_idle_and_writes_refused() {
        let path = PathBuf::from("/x");
        assert_eq!(route(&Request::OpenLog), Route::Refused("log"));
        assert_eq!(
            route(&Request::DatabaseOpen {
                session: querion_db_protocol::SessionId(1),
                path: path.clone(),
                access: querion_db_protocol::Access::default(),
            }),
            Route::Refused("sqlite files are not available over ssh")
        );
        assert_eq!(route(&Request::DatabaseRestart), Route::Here);
        assert_eq!(
            route(&Request::DatabaseConfig),
            Route::Refused("databases.toml is not editable over ssh; edit it on this machine")
        );
        assert_eq!(
            route(&Request::DatabaseEdit {
                id: 1,
                edit: querion_config::DatabaseEdit::Remove {
                    name: "a".to_owned(),
                },
                done: String::new(),
            }),
            Route::Here
        );
        for request in [
            Request::DatabaseHas {
                item: querion_db_protocol::KeyringItem::default(),
            },
            Request::DatabaseEnv {
                id: 1,
                path: PathBuf::from("/srv/app/.env"),
            },
        ] {
            assert_eq!(route(&request), Route::Here, "{request:?}");
        }
        assert_eq!(route(&Request::GitLogStop { load: 1 }), Route::Idle);
        assert_eq!(
            route(&Request::ProjectHead {
                seq: 1,
                root: path.clone(),
            }),
            Route::Idle
        );
        assert_eq!(
            route(&Request::ListPathDir { seq: 1, dir: path }),
            Route::Placed
        );
        assert_eq!(route(&Request::ScanRecovery), Route::Here);
    }
}

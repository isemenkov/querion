//! What the loader says about the binary's jobs. A job's `Guard` starts
//! an activity and its drop ends it, so return, panic, a thread that does
//! not start, a cancelled request and a dead server all end it alike.

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use querion_editor::{ActivityId, DocumentId, Editor, OperationStep, Origin, Request};

/// What happened to an activity, for the editor on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ActivityEvent {
    Started {
        id: ActivityId,
        label: String,
        origin: Origin,
        at: Instant,
    },
    Progress {
        id: ActivityId,
        label: String,
    },
    /// The new labels of several activities.
    Progresses(Vec<(ActivityId, String)>),
    Ended(ActivityId),
}

impl ActivityEvent {
    pub(crate) fn apply(self, editor: &mut Editor) {
        let activities = editor.activities_mut();
        match self {
            Self::Started {
                id,
                label,
                origin,
                at,
            } => activities.start_from(id, label, origin, at),
            Self::Progress { id, label } => activities.progress(id, label),
            Self::Progresses(labels) => {
                for (id, label) in labels {
                    activities.progress(id, label);
                }
            }
            Self::Ended(id) => activities.end(id),
        }
    }
}

type Sink = Arc<dyn Fn(ActivityEvent) + Send + Sync>;

/// Starts activities from any thread; the default one tells nobody.
#[derive(Clone, Default)]
pub(crate) struct Loader {
    sink: Option<Sink>,
    next: Arc<AtomicU64>,
}

impl fmt::Debug for Loader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Loader").finish_non_exhaustive()
    }
}

impl Loader {
    pub(crate) fn new(sink: Sink) -> Self {
        Self {
            sink: Some(sink),
            next: Arc::default(),
        }
    }

    fn send(&self, event: ActivityEvent) {
        if let Some(sink) = &self.sink {
            sink(event);
        }
    }

    pub(crate) fn start(&self, label: impl Into<String>) -> Guard {
        self.start_from(label, Origin::Querion)
    }

    pub(crate) fn start_from(&self, label: impl Into<String>, origin: Origin) -> Guard {
        let id = ActivityId(self.next.fetch_add(1, Ordering::Relaxed));
        self.send(ActivityEvent::Started {
            id,
            label: label.into(),
            origin,
            at: Instant::now(),
        });
        Guard {
            id,
            loader: self.clone(),
        }
    }

    /// New labels of several activities, in one event.
    pub(crate) fn progresses<'a>(&self, labels: impl IntoIterator<Item = (&'a Guard, String)>) {
        self.send(ActivityEvent::Progresses(
            labels
                .into_iter()
                .map(|(guard, label)| (guard.id, label))
                .collect(),
        ));
    }

    /// The activity of a request whose label the table gives; none for
    /// the others.
    pub(crate) fn of(&self, request: &Request) -> Option<Guard> {
        match shown(request, None) {
            Shown::Label(label) => Some(self.start(label)),
            _ => None,
        }
    }

    /// One activity of several parts, its label made by `join` of the
    /// texts of those still running and the number of all.
    pub(crate) fn group(
        &self,
        join: impl Fn(&[&str], usize) -> String + Send + Sync + 'static,
    ) -> Group {
        self.group_from(join, Origin::Querion)
    }

    pub(crate) fn group_from(
        &self,
        join: impl Fn(&[&str], usize) -> String + Send + Sync + 'static,
        origin: Origin,
    ) -> Group {
        Group {
            shared: Arc::new(Shared {
                loader: self.clone(),
                origin,
                join: Box::new(join),
                state: Mutex::default(),
            }),
        }
    }
}

/// An activity: it ends when this is dropped. It belongs in the job or
/// where its answer is waited for, never in a queue.
#[derive(Debug)]
pub(crate) struct Guard {
    id: ActivityId,
    loader: Loader,
}

impl Guard {
    /// Says something else from now on.
    pub(crate) fn progress(&self, label: impl Into<String>) {
        self.handle().progress(label);
    }

    /// What changes the label without keeping the activity running.
    pub(crate) fn handle(&self) -> Handle {
        Handle {
            id: self.id,
            loader: self.loader.clone(),
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.loader.send(ActivityEvent::Ended(self.id));
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Handle {
    id: ActivityId,
    loader: Loader,
}

impl Handle {
    pub(crate) fn progress(&self, label: impl Into<String>) {
        self.loader.send(ActivityEvent::Progress {
            id: self.id,
            label: label.into(),
        });
    }
}

/// Makes a group's label.
type Join = Box<dyn Fn(&[&str], usize) -> String + Send + Sync>;

/// Parts that show as one activity, started with the first and ended
/// with the last of them.
#[derive(Debug, Clone)]
pub(crate) struct Group {
    shared: Arc<Shared>,
}

struct Shared {
    loader: Loader,
    origin: Origin,
    join: Join,
    state: Mutex<Parts>,
}

impl fmt::Debug for Shared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shared").finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct Parts {
    /// The text of each part in order, `None` once it ended.
    texts: Vec<Option<String>>,
    guard: Option<Guard>,
    /// Ended as a whole: later parts show nothing.
    over: bool,
}

impl Parts {
    /// The group's label; none without a part running.
    fn label(&self, join: &Join) -> Option<String> {
        let running: Vec<&str> = self.texts.iter().flatten().map(String::as_str).collect();
        (!running.is_empty()).then(|| join(&running, self.texts.len()))
    }
}

impl Group {
    pub(crate) fn part(&self, text: impl Into<String>) -> Part {
        let shared = &self.shared;
        let mut state = shared.lock();
        let index = state.texts.len();
        state.texts.push(Some(text.into()));
        if !state.over
            && let Some(label) = state.label(&shared.join)
        {
            if let Some(guard) = &state.guard {
                guard.progress(label);
            } else {
                let origin = shared.origin.clone();
                state.guard = Some(shared.loader.start_from(label, origin));
            }
        }
        drop(state);
        Part {
            shared: Arc::clone(shared),
            index,
        }
    }

    /// Ends the activity, whatever parts still run.
    pub(crate) fn end(&self) {
        let mut state = self.shared.lock();
        state.over = true;
        state.guard = None;
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Parts> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One part of a `Group`, over when dropped.
#[derive(Debug)]
pub(crate) struct Part {
    shared: Arc<Shared>,
    index: usize,
}

impl Drop for Part {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.texts[self.index] = None;
        match state.label(&self.shared.join) {
            None => {
                state.texts.clear();
                state.guard = None;
            }
            Some(label) => {
                if let Some(guard) = &state.guard {
                    guard.progress(label);
                }
            }
        }
    }
}

/// The text of the first part still running.
pub(crate) fn first(running: &[&str], _: usize) -> String {
    running.first().map_or_default(|&text| text.to_owned())
}

/// `starting` the servers still starting.
pub(crate) fn starting(running: &[&str], _: usize) -> String {
    format!("starting {}", running.join(", "))
}

/// The files of a restored session: how far their opening is, or the one
/// file's own text.
pub(crate) fn restored(
    host: Option<String>,
) -> impl Fn(&[&str], usize) -> String + Send + Sync + 'static {
    move |running, total| {
        let on = host.as_ref().map_or_default(|host| format!(" on {host}"));
        match running {
            [only] if total == 1 => (*only).to_owned(),
            _ => format!("opening {}/{total} files{on}", total - running.len() + 1),
        }
    }
}

/// Where a request's work shows while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shown {
    /// In the loader.
    Label(String),
    /// In the loader, `formatting` the document.
    Formatting(DocumentId),
    /// In the loader, after the name of the server asked.
    Asked(&'static str),
    /// In the loader, by the project it is for.
    Project,
    /// In the loader while the editor waits for it, over several jobs.
    Followed,
    /// Where its rows or its text will be.
    Rows,
    Nothing,
}

/// The last name of `path`, the whole of it without one.
pub(crate) fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// `opening <name>`, with the `host` of a remote Querion.
pub(crate) fn opening(path: &Path, host: Option<&str>) -> String {
    let name = name(path);
    match host {
        Some(host) => format!("opening {name} on {host}"),
        None => format!("opening {name}"),
    }
}

fn connecting(name: &str) -> String {
    format!("connecting to {name}")
}

/// Where the work of every request shows, `host` being a remote Querion's.
/// No wildcard: a new request needs a decision here. `Nothing` is work
/// nobody waits for, that starts by itself while typing or that ends at
/// once.
#[allow(clippy::too_many_lines)]
pub(crate) fn shown(request: &Request, host: Option<&str>) -> Shown {
    let label = |label: &str| Shown::Label(label.to_owned());
    match request {
        Request::Open { path, .. } | Request::Reread { path, .. } => {
            Shown::Label(opening(path, host))
        }
        Request::Save { path, .. } => Shown::Label(format!("saving {}", name(path))),
        Request::Recover { restore: true } => label("restoring documents"),
        Request::SshConnect { target } => Shown::Label(format!("starting Querion on {target}")),
        Request::SshReconnect => Shown::Label(connecting(host.unwrap_or_default())),
        Request::DatabaseOpen { path, .. } => Shown::Label(opening(path, None)),
        Request::DatabaseConnect { connection, .. } => Shown::Label(connecting(&connection.name)),
        Request::DatabaseRun { .. } => label("running the statement"),
        Request::DatabaseExport { .. } => label("exporting rows"),
        Request::DatabaseMore { .. } => label("reading rows"),
        Request::DatabaseSchema { .. } => label("reading the schema"),
        Request::DatabasePasswords
        | Request::DatabaseForget { .. }
        | Request::DatabaseStore { .. }
        | Request::DatabaseHas { .. } => label("asking the keyring"),
        Request::DatabaseDockerList { .. } => label("listing containers"),
        Request::DatabaseDockerAccount { .. } => label("reading the container"),
        Request::DatabaseEnv { .. } => label("reading .env"),
        Request::DatabaseExportPath { .. } => label("checking the export path"),
        Request::OpenProject { .. } => Shown::Project,
        Request::Format { document, .. } => Shown::Formatting(*document),
        Request::Paste { .. }
        | Request::ResolveFileOps { .. }
        | Request::WillRenameFiles { .. }
        | Request::FileOp { .. }
        | Request::GitLogMore { .. } => Shown::Followed,
        Request::GitSync { command, .. } => Shown::Label(format!("git {}", command.name())),
        Request::GitCommitMessage { .. } | Request::GitRewordMessage { .. } => {
            label("opening the commit message")
        }
        Request::GitCommit { .. } => label("committing"),
        Request::GitReword(_) => label("rewording"),
        Request::GitSwitchRefs { .. } => label("reading branches"),
        Request::GitSwitch { to, .. } => Shown::Label(format!("switching to {}", to.label())),
        Request::GitBranchCreate { name, .. } => Shown::Label(format!("creating {name}")),
        Request::GitOperation { step, .. } => label(match step {
            OperationStep::Continue => "continuing",
            OperationStep::CheckAbort | OperationStep::Abort => "aborting",
        }),
        Request::GitStageFiles { unstage, .. } | Request::GitWriteIndex { unstage, .. } => {
            label(if *unstage { "unstaging" } else { "staging" })
        }
        Request::GitLogLoad { .. } => label("loading the log"),
        Request::GitLogRefs { .. } => label("reading refs"),
        Request::GitLogShow { .. } => label("reading the commit"),
        Request::GitCommitFiles { .. } => label("reading the commit's files"),
        Request::GitCommitFile { file, .. } => {
            Shown::Label(format!("reading {}", name(file.shown_path())))
        }
        Request::Hover { .. } => Shown::Asked("hover"),
        Request::Goto { kind, .. } => Shown::Asked(kind.feature()),
        Request::PrepareRename { .. } | Request::Rename { .. } => Shown::Asked("rename"),
        Request::CodeActions { .. } => Shown::Asked("code actions"),
        Request::ChooseAction { .. } => Shown::Asked("code action"),
        Request::ListFiles { .. }
        | Request::Grep { .. }
        | Request::GitStatus { .. }
        | Request::DocumentSymbols { .. }
        | Request::SyntaxSymbols { .. }
        | Request::WorkspaceSymbols { .. }
        | Request::ListDir { .. }
        | Request::Preview { .. }
        | Request::PreviewDir { .. }
        | Request::PreviewDiff { .. }
        | Request::PreviewCommit { .. } => Shown::Rows,
        Request::Recover { restore: false }
        | Request::Quit { .. }
        | Request::NewWindow { .. }
        | Request::CloseWindow { .. }
        | Request::OpenLog
        | Request::ProfileReport
        | Request::SshHosts { .. }
        | Request::DatabaseConfig
        | Request::DatabaseEdit { .. }
        | Request::DatabaseConsole { .. }
        | Request::DatabaseSetCommit { .. }
        | Request::DatabaseCancel { .. }
        | Request::DatabaseCloseRun { .. }
        | Request::DatabaseClose { .. }
        | Request::DatabaseRestart
        | Request::DatabaseAnswer { .. }
        | Request::DatabaseSshAnswer { .. }
        | Request::DatabaseKeep { .. }
        | Request::SetSelection { .. }
        | Request::CopyLocation { .. }
        | Request::OpenUrl { .. }
        | Request::ScanRecovery
        | Request::ReloadConfig
        | Request::SetTheme { .. }
        | Request::FindAll { .. }
        | Request::IndexWords { .. }
        | Request::ListPathDir { .. }
        | Request::Parse { .. }
        | Request::ParseBase { .. }
        | Request::LanguageServer { .. }
        | Request::DidChange { .. }
        | Request::DidSave { .. }
        | Request::DidClose { .. }
        | Request::GitRepo { .. }
        | Request::GitForget { .. }
        | Request::GitDiff { .. }
        | Request::ProjectHead { .. }
        | Request::ExplorerGitStatus { .. }
        | Request::RemoteAnswer { .. }
        | Request::GitSyncAnswer { .. }
        | Request::GitSyncCancel { .. }
        | Request::GitLogStop { .. }
        | Request::GitCommitComments { .. }
        | Request::RestartLanguageServer { .. }
        | Request::Run { .. }
        | Request::Completion { .. }
        | Request::Resolve { .. }
        | Request::SignatureHelp { .. }
        | Request::DocumentColors { .. }
        | Request::EditDone { .. }
        | Request::CancelGrep { .. }
        | Request::RankPicker { .. }
        | Request::PreviewColors { .. } => Shown::Nothing,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use querion_editor::{
        FileOp, GotoKind, ObjectId, PickerId, Place, ProjectAt, ProjectOpen, RefKind, RefsFor,
        Repo, Reword, RewordHead, StatusAt, SwitchRef, SyncCommand,
    };

    use super::*;
    use crate::workers::{Spawner, Workers};

    const LIMIT: Duration = Duration::from_secs(10);

    /// What happened to the activities of its loader.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct Recorder(Arc<Mutex<Vec<ActivityEvent>>>);

    impl Recorder {
        pub(crate) fn new() -> (Loader, Self) {
            let recorder = Self::default();
            let kept = recorder.clone();
            let loader = Loader::new(Arc::new(move |event| {
                kept.0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(event);
            }));
            (loader, recorder)
        }

        fn events(&self) -> Vec<ActivityEvent> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        /// The events to bring an editor's loader up to.
        pub(crate) fn apply(&self, editor: &mut Editor) {
            for event in self.events() {
                event.apply(editor);
            }
        }

        /// The labels of the activities running, oldest first.
        pub(crate) fn running(&self) -> Vec<String> {
            fn progress(running: &mut [(ActivityId, String)], id: ActivityId, label: String) {
                if let Some((_, old)) = running.iter_mut().find(|(other, _)| *other == id) {
                    *old = label;
                }
            }
            let mut running: Vec<(ActivityId, String)> = Vec::new();
            for event in self.events() {
                match event {
                    ActivityEvent::Started { id, label, .. } => running.push((id, label)),
                    ActivityEvent::Progress { id, label } => progress(&mut running, id, label),
                    ActivityEvent::Progresses(labels) => {
                        for (id, label) in labels {
                            progress(&mut running, id, label);
                        }
                    }
                    ActivityEvent::Ended(id) => running.retain(|(other, _)| *other != id),
                }
            }
            running.into_iter().map(|(_, label)| label).collect()
        }

        /// Every label said, in order.
        pub(crate) fn said(&self) -> Vec<String> {
            self.events()
                .into_iter()
                .flat_map(|event| match event {
                    ActivityEvent::Started { label, .. }
                    | ActivityEvent::Progress { label, .. } => vec![label],
                    ActivityEvent::Progresses(labels) => {
                        labels.into_iter().map(|(_, label)| label).collect()
                    }
                    ActivityEvent::Ended(_) => Vec::new(),
                })
                .collect()
        }

        /// How many events told new labels.
        pub(crate) fn updates(&self) -> usize {
            self.events()
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        ActivityEvent::Progress { .. } | ActivityEvent::Progresses(_)
                    )
                })
                .count()
        }

        pub(crate) fn started(&self) -> usize {
            self.events()
                .iter()
                .filter(|event| matches!(event, ActivityEvent::Started { .. }))
                .count()
        }

        fn until_ended(&self) {
            let deadline = Instant::now() + LIMIT;
            while !self.running().is_empty() {
                assert!(Instant::now() < deadline, "still running");
                std::thread::yield_now();
            }
        }
    }

    fn workers() -> Workers<Result<u32, String>> {
        Workers::new(1, Arc::new(|| {})).unwrap_or_else(|err| panic!("{err}"))
    }

    fn result(workers: &Workers<Result<u32, String>>) -> Result<u32, String> {
        let deadline = Instant::now() + LIMIT;
        loop {
            if let Some(result) = workers.take().pop() {
                return result;
            }
            assert!(Instant::now() < deadline, "no result");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_guard_ends_when_its_job_returns_after_its_result() {
        let (loader, recorder) = Recorder::new();
        let workers = workers();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        workers
            .blocking_held(
                loader.start("opening a"),
                move || {
                    wait.recv().ok();
                    Ok(1)
                },
                Err,
            )
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(recorder.running(), ["opening a"]);
        go.send(()).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(result(&workers), Ok(1));
        recorder.until_ended();
    }

    #[test]
    fn the_result_is_there_before_the_end() {
        #[derive(Debug)]
        enum Told {
            Result,
            Ended,
        }
        let workers: Workers<Told> =
            Workers::new(1, Arc::new(|| {})).unwrap_or_else(|err| panic!("{err}"));
        let spawner: Spawner<Told> = workers.spawner();
        let loader = Loader::new(Arc::new(move |event| {
            if matches!(event, ActivityEvent::Ended(_)) {
                spawner.deliver(Told::Ended);
            }
        }));
        workers
            .blocking_held(loader.start("a"), || Told::Result, |_| Told::Result)
            .unwrap_or_else(|err| panic!("{err}"));
        let deadline = Instant::now() + LIMIT;
        let mut told = Vec::new();
        while told.len() < 2 {
            assert!(Instant::now() < deadline, "{told:?}");
            told.extend(workers.take());
        }
        assert!(matches!(told[..], [Told::Result, Told::Ended]), "{told:?}");
    }

    #[test]
    fn a_guard_ends_when_its_job_panics_or_never_starts() {
        let (loader, recorder) = Recorder::new();
        let workers = workers();
        workers
            .blocking_held(loader.start("a"), || panic!("boom"), Err)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(result(&workers), Err("boom".to_owned()));
        recorder.until_ended();
        let job = {
            let shown = loader.start("b");
            move || drop(shown)
        };
        assert_eq!(recorder.running(), ["b"]);
        drop(job);
        assert_eq!(recorder.running(), Vec::<String>::new());
    }

    #[test]
    fn a_handle_changes_the_label_and_keeps_nothing_running() {
        let (loader, recorder) = Recorder::new();
        let guard = loader.start("git pull");
        let handle = guard.handle();
        handle.progress("git pull: receiving objects 45%");
        assert_eq!(recorder.running(), ["git pull: receiving objects 45%"]);
        drop(guard);
        assert_eq!(recorder.running(), Vec::<String>::new());
        handle.progress("late");
        assert_eq!(recorder.running(), Vec::<String>::new());
    }

    #[test]
    fn a_group_is_one_activity_named_by_the_parts_still_running() {
        let (loader, recorder) = Recorder::new();
        let group = loader.group(first);
        let one = group.part("a: hover");
        let two = group.part("b: hover");
        assert_eq!(recorder.running(), ["a: hover"]);
        drop(one);
        assert_eq!(recorder.running(), ["b: hover"]);
        drop(two);
        assert_eq!(recorder.running(), Vec::<String>::new());
        assert_eq!(recorder.started(), 1);

        let group = loader.group(starting);
        let one = group.part("a");
        let two = group.part("b");
        assert_eq!(recorder.running(), ["starting a, b"]);
        drop((one, two));
        assert_eq!(recorder.running(), Vec::<String>::new());

        let group = loader.group(first);
        let part = group.part("a: hover");
        group.end();
        assert_eq!(recorder.running(), Vec::<String>::new());
        drop((part, group.part("late")));
        assert_eq!(recorder.running(), Vec::<String>::new());
    }

    #[test]
    fn restored_files_count_up_and_one_is_named() {
        let (loader, recorder) = Recorder::new();
        let group = loader.group(restored(Some("box".to_owned())));
        let one = group.part(opening(Path::new("/w/a"), Some("box")));
        assert_eq!(recorder.running(), ["opening a on box"]);
        let two = group.part(opening(Path::new("/w/b"), Some("box")));
        let three = group.part(opening(Path::new("/w/c"), Some("box")));
        assert_eq!(recorder.running(), ["opening 1/3 files on box"]);
        drop(two);
        assert_eq!(recorder.running(), ["opening 2/3 files on box"]);
        drop((one, three));
        assert_eq!(recorder.running(), Vec::<String>::new());
        let again = group.part(opening(Path::new("/w/d"), Some("box")));
        assert_eq!(recorder.running(), ["opening d on box"], "a new batch");
        drop(again);
    }

    fn at() -> StatusAt {
        StatusAt {
            path: None,
            dir: PathBuf::from("/w"),
        }
    }

    fn commit() -> ObjectId {
        ObjectId::parse(&"1".repeat(40)).unwrap_or_else(|| panic!("no id"))
    }

    fn repo() -> Repo {
        Repo {
            root: PathBuf::from("/w"),
            git_dir: PathBuf::from("/w/.git"),
            common_dir: PathBuf::from("/w/.git"),
        }
    }

    fn open(place: Place) -> Request {
        Request::Open {
            path: PathBuf::from("/w/src/main.rs"),
            place,
        }
    }

    fn picker() -> PickerId {
        let mut editor = Editor::with_builtin_commands();
        let invocation = querion_editor::Invocation::new(Instant::now());
        editor
            .run("file_picker", invocation)
            .unwrap_or_else(|err| panic!("{err}"));
        editor
            .picker()
            .map_or_else(|| panic!("no picker"), querion_editor::Picker::id)
    }

    fn document() -> DocumentId {
        let editor = Editor::new();
        editor.focused_view().document()
    }

    #[test]
    fn files_are_named_with_the_host_of_a_remote_querion() {
        let label = |request: &Request, host| match shown(request, host) {
            Shown::Label(label) => label,
            other => panic!("{other:?}"),
        };
        assert_eq!(label(&open(Place::Focused), None), "opening main.rs");
        assert_eq!(
            label(&open(Place::Hidden), Some("box")),
            "opening main.rs on box"
        );
        let reread = Request::Reread {
            document: document(),
            version: 1,
            path: PathBuf::from("/w/a.bin"),
            hex: true,
        };
        assert_eq!(label(&reread, None), "opening a.bin");
        assert_eq!(
            label(&Request::Recover { restore: true }, None),
            "restoring documents"
        );
        assert_eq!(
            label(
                &Request::SshConnect {
                    target: "ssh://box/x".to_owned()
                },
                None
            ),
            "starting Querion on ssh://box/x"
        );
        assert_eq!(
            label(&Request::SshReconnect, Some("box")),
            "connecting to box"
        );
    }

    #[test]
    fn git_work_is_named() {
        let sync = Request::GitSync {
            job: 1,
            command: SyncCommand::Pull,
            at: at(),
            remote: None,
            modified: Vec::new(),
        };
        let switch = Request::GitSwitch {
            root: PathBuf::from("/w"),
            to: SwitchRef::Ref {
                kind: RefKind::Local,
                name: "dev".to_owned(),
            },
            modified: Vec::new(),
        };
        let operation = |step| Request::GitOperation {
            step,
            at: at(),
            modified: Vec::new(),
        };
        let stage = |unstage| Request::GitStageFiles {
            repo: repo(),
            head: true,
            unstage,
            files: Vec::new(),
            resolve: None,
        };
        let cases = [
            (sync, "git pull"),
            (switch, "switching to dev"),
            (
                Request::GitBranchCreate {
                    at: at(),
                    name: "dev".to_owned(),
                },
                "creating dev",
            ),
            (
                Request::GitSwitchRefs {
                    seq: 1,
                    at: at(),
                    modified: Vec::new(),
                },
                "reading branches",
            ),
            (
                Request::GitCommitMessage {
                    seq: 1,
                    at: at(),
                    amend: false,
                    open: Vec::new(),
                },
                "opening the commit message",
            ),
            (
                Request::GitCommit {
                    repo: repo(),
                    file: PathBuf::new(),
                    comment: "#".to_owned(),
                    amend: false,
                },
                "committing",
            ),
            (operation(OperationStep::Continue), "continuing"),
            (operation(OperationStep::Abort), "aborting"),
            (stage(false), "staging"),
            (stage(true), "unstaging"),
            (
                Request::GitLogRefs {
                    load: 1,
                    repo: repo(),
                    purpose: RefsFor::Refresh,
                },
                "reading refs",
            ),
        ];
        for (request, label) in cases {
            assert_eq!(shown(&request, None), Shown::Label(label.to_owned()));
        }
    }

    #[test]
    fn rewording_is_named() {
        let cases = [
            (
                Request::GitRewordMessage {
                    seq: 1,
                    repo: repo(),
                    id: commit(),
                    confirmed: false,
                },
                "opening the commit message",
            ),
            (
                Request::GitReword(Box::new(Reword {
                    repo: repo(),
                    id: commit(),
                    file: PathBuf::new(),
                    comment: "#".to_owned(),
                    head: RewordHead {
                        id: commit(),
                        branch: None,
                    },
                })),
                "rewording",
            ),
        ];
        for (request, label) in cases {
            assert_eq!(shown(&request, None), Shown::Label(label.to_owned()));
        }
    }

    #[test]
    fn server_requests_listings_and_followed_work_show_elsewhere() {
        let doc = document();
        let position = querion_core::position::LineCol { line: 0, col: 0 };
        let goto = Request::Goto {
            document: doc,
            version: 1,
            seq: 1,
            kind: GotoKind::TypeDefinition,
            position,
        };
        assert_eq!(shown(&goto, None), Shown::Asked("type definition"));
        let rename = Request::Rename {
            document: doc,
            version: 1,
            seq: 1,
            position,
            new_name: String::new(),
        };
        assert_eq!(shown(&rename, None), Shown::Asked("rename"));
        let project = Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/w")),
            how: ProjectOpen::Switch,
        };
        assert_eq!(shown(&project, None), Shown::Project);
        for request in [
            Request::ResolveFileOps {
                op: 1,
                ops: Vec::<FileOp>::new(),
            },
            Request::WillRenameFiles {
                op: 1,
                files: Vec::new(),
            },
            Request::FileOp {
                op: 1,
                ops: Vec::new(),
            },
            Request::GitLogMore { load: 1 },
        ] {
            assert_eq!(shown(&request, None), Shown::Followed, "{request:?}");
        }
        for request in [
            Request::ListFiles {
                picker: picker(),
                root: PathBuf::new(),
            },
            Request::GitStatus {
                seq: 1,
                at: at(),
                glob: None,
            },
            Request::ListDir {
                explorer: picker(),
                generation: 1,
                dir: PathBuf::new(),
                hidden: false,
            },
        ] {
            assert_eq!(shown(&request, None), Shown::Rows, "{request:?}");
        }
    }

    #[test]
    fn background_work_shows_nothing() {
        let doc = document();
        for request in [
            Request::Quit { force: false },
            Request::ScanRecovery,
            Request::Recover { restore: false },
            Request::ReloadConfig,
            Request::SshHosts { seq: 1 },
            Request::ListPathDir {
                seq: 1,
                dir: PathBuf::new(),
            },
            Request::IndexWords {
                document: doc,
                version: 1,
                text: querion_core::Rope::new(),
            },
            Request::DidSave { document: doc },
            Request::GitForget { document: doc },
            Request::ProjectHead {
                seq: 1,
                root: PathBuf::new(),
            },
            Request::ExplorerGitStatus {
                explorer: picker(),
                generation: 1,
                dir: PathBuf::new(),
            },
            Request::GitSyncCancel { jobs: Vec::new() },
            Request::CancelGrep { picker: picker() },
        ] {
            assert_eq!(shown(&request, None), Shown::Nothing, "{request:?}");
        }
    }
}

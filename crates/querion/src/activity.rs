//! What the loader says about the binary's jobs. A job's `Guard` starts
//! an activity and its drop ends it, so return, panic, a thread that does
//! not start and a cancelled request all end it alike.

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use querion_editor::{ActivityId, DocumentId, Editor, Request};

/// What happened to an activity, for the editor on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ActivityEvent {
    Started {
        id: ActivityId,
        label: String,
        at: Instant,
    },
    Progress {
        id: ActivityId,
        label: String,
    },
    Ended(ActivityId),
}

impl ActivityEvent {
    pub(crate) fn apply(self, editor: &mut Editor) {
        let activities = editor.activities_mut();
        match self {
            Self::Started { id, label, at } => activities.start(id, label, at),
            Self::Progress { id, label } => activities.progress(id, label),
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
        let id = ActivityId(self.next.fetch_add(1, Ordering::Relaxed));
        self.send(ActivityEvent::Started {
            id,
            label: label.into(),
            at: Instant::now(),
        });
        Guard {
            id,
            loader: self.clone(),
        }
    }

    /// The activity of a request whose label the table gives; none for
    /// the others.
    pub(crate) fn of(&self, request: &Request) -> Option<Guard> {
        match shown(request) {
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
        Group {
            shared: Arc::new(Shared {
                loader: self.clone(),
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
        if let Some(label) = state.label(&shared.join) {
            if let Some(guard) = &state.guard {
                guard.progress(label);
            } else {
                state.guard = Some(shared.loader.start(label));
            }
        }
        drop(state);
        Part {
            shared: Arc::clone(shared),
            index,
        }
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

/// The files of a restored session: how far their opening is, or the one
/// file's own text.
pub(crate) fn restored(running: &[&str], total: usize) -> String {
    match running {
        [only] if total == 1 => (*only).to_owned(),
        _ => format!("opening {}/{total} files", total - running.len() + 1),
    }
}

/// Where a request's work shows while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shown {
    /// In the loader.
    Label(String),
    /// In the loader, `formatting` the document.
    Formatting(DocumentId),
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

pub(crate) fn opening(path: &Path) -> String {
    format!("opening {}", name(path))
}

fn connecting(name: &str) -> String {
    format!("connecting to {name}")
}

/// Where the work of every request shows.
/// No wildcard: a new request needs a decision here. `Nothing` is work
/// nobody waits for, that starts by itself while typing or that ends at
/// once.
pub(crate) fn shown(request: &Request) -> Shown {
    let label = |label: &str| Shown::Label(label.to_owned());
    match request {
        Request::Open { path, .. } | Request::DatabaseOpen { path, .. } => {
            Shown::Label(opening(path))
        }
        Request::Save { path, .. } => Shown::Label(format!("saving {}", name(path))),
        Request::Recover { restore: true } => label("restoring documents"),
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
        Request::Paste { .. } | Request::ResolveFileOps { .. } | Request::FileOp { .. } => {
            Shown::Followed
        }
        Request::ListFiles { .. }
        | Request::SyntaxSymbols { .. }
        | Request::ListDir { .. }
        | Request::Preview { .. }
        | Request::PreviewDir { .. } => Shown::Rows,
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
        | Request::RankPicker { .. }
        | Request::PreviewColors { .. } => Shown::Nothing,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use querion_editor::{FileOp, PickerId, Place, ProjectAt, ProjectOpen};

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
                    ActivityEvent::Ended(_) => Vec::new(),
                })
                .collect()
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
        let first = |running: &[&str], _| running.first().map_or_default(|&text| text.to_owned());
        let (loader, recorder) = Recorder::new();
        let group = loader.group(first);
        let one = group.part("reading a");
        let two = group.part("reading b");
        assert_eq!(recorder.running(), ["reading a"]);
        drop(one);
        assert_eq!(recorder.running(), ["reading b"]);
        drop(two);
        assert_eq!(recorder.running(), Vec::<String>::new());
        assert_eq!(recorder.started(), 1);
    }

    #[test]
    fn restored_files_count_up_and_one_is_named() {
        let (loader, recorder) = Recorder::new();
        let group = loader.group(restored);
        let one = group.part(opening(Path::new("/w/a")));
        assert_eq!(recorder.running(), ["opening a"]);
        let two = group.part(opening(Path::new("/w/b")));
        let three = group.part(opening(Path::new("/w/c")));
        assert_eq!(recorder.running(), ["opening 1/3 files"]);
        drop(two);
        assert_eq!(recorder.running(), ["opening 2/3 files"]);
        drop((one, three));
        assert_eq!(recorder.running(), Vec::<String>::new());
        let again = group.part(opening(Path::new("/w/d")));
        assert_eq!(recorder.running(), ["opening d"], "a new batch");
        drop(again);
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
    fn files_and_restores_are_named() {
        let label = |request: &Request| match shown(request) {
            Shown::Label(label) => label,
            other => panic!("{other:?}"),
        };
        assert_eq!(label(&open(Place::Focused)), "opening main.rs");
        assert_eq!(label(&open(Place::Tab)), "opening main.rs");
        assert_eq!(
            label(&Request::Recover { restore: true }),
            "restoring documents"
        );
    }

    #[test]
    fn projects_listings_and_followed_work_show_elsewhere() {
        let project = Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/w")),
            how: ProjectOpen::Switch,
        };
        assert_eq!(shown(&project), Shown::Project);
        for request in [
            Request::ResolveFileOps {
                op: 1,
                ops: Vec::<FileOp>::new(),
            },
            Request::FileOp {
                op: 1,
                ops: Vec::new(),
            },
        ] {
            assert_eq!(shown(&request), Shown::Followed, "{request:?}");
        }
        for request in [
            Request::ListFiles {
                picker: picker(),
                root: PathBuf::new(),
            },
            Request::ListDir {
                explorer: picker(),
                generation: 1,
                dir: PathBuf::new(),
                hidden: false,
            },
        ] {
            assert_eq!(shown(&request), Shown::Rows, "{request:?}");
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
            Request::OpenLog,
        ] {
            assert_eq!(shown(&request), Shown::Nothing, "{request:?}");
        }
    }
}

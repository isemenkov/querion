//! Background work the user waits for: what the loader in the minibuffer
//! says about it and which views say they load. The binary starts and
//! ends activities; nothing here reads the clock.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::editor::Editor;
use crate::picker::{PickerId, PreviewBody};
use crate::view::ViewId;

/// How long work runs before anything says so.
pub const LOADER_DELAY: Duration = Duration::from_millis(300);
/// How long the loader stays once shown, at least.
pub const LOADER_HOLD: Duration = Duration::from_millis(500);
/// From how long on the loader counts the seconds.
pub const LOADER_SECONDS: Duration = Duration::from_secs(3);

/// One activity, numbered by the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ActivityId(pub u64);

/// One language server, numbered by the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ServerId(pub u64);

/// Whose work an activity is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Origin {
    /// Work Querion does itself.
    #[default]
    Querion,
    /// A request, which the progress of one of `servers` is shown with,
    /// after `what`.
    Request {
        what: String,
        servers: Vec<ServerId>,
    },
    /// Progress a server tells of.
    Server { id: ServerId, name: String },
}

/// What the loader shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loader {
    pub label: String,
    /// How long it runs, from `LOADER_SECONDS` on.
    pub seconds: Option<u64>,
    /// The other activities running for `LOADER_DELAY`; progress shown
    /// with a request is counted with it.
    pub others: usize,
    /// Whether it tells of a host that does not answer.
    pub warning: bool,
}

#[derive(Debug, Clone)]
struct Running {
    id: ActivityId,
    label: String,
    origin: Origin,
    started: Instant,
}

/// What counts as one in the loader: an activity, or a request with the
/// progress it waits for.
#[derive(Debug, Clone, Copy)]
struct Entry<'a> {
    running: &'a Running,
    progress: Option<&'a Running>,
}

impl Entry<'_> {
    fn label(&self) -> String {
        match (&self.running.origin, self.progress) {
            (Origin::Request { what, .. }, Some(progress)) => named(what, &progress.label),
            (Origin::Server { name, .. }, _) => named(name, &self.running.label),
            _ => self.running.label.clone(),
        }
    }
}

fn named(name: &str, label: &str) -> String {
    if label.is_empty() {
        name.to_owned()
    } else {
        format!("{name}: {label}")
    }
}

/// The loader as last shown.
#[derive(Debug, Clone)]
struct Shown {
    loader: Loader,
    since: Instant,
    /// Whether an activity is shown, which the loader is held for; a
    /// question or a silent host goes at once.
    held: bool,
    /// Since when nothing is there to show.
    over: Option<Instant>,
}

/// The activities running, what comes before them, and the loader.
#[derive(Debug, Clone, Default)]
pub struct Activities {
    /// The oldest first.
    running: Vec<Running>,
    question: Option<String>,
    silent: Option<(String, Instant)>,
    /// The seconds of `silent` as last brought up to date.
    silent_for: u64,
    shown: Option<Shown>,
}

impl Activities {
    pub fn start(&mut self, id: ActivityId, label: String, at: Instant) {
        self.start_from(id, label, Origin::Querion, at);
    }

    /// As `start`, the label of a server's progress without its name.
    pub fn start_from(&mut self, id: ActivityId, label: String, origin: Origin, at: Instant) {
        let place = self.running.partition_point(|other| other.started <= at);
        self.running.insert(
            place,
            Running {
                id,
                label,
                origin,
                started: at,
            },
        );
    }

    /// What activity `id` says from now on; one that ended is ignored.
    pub fn progress(&mut self, id: ActivityId, label: String) {
        if let Some(running) = self.running.iter_mut().find(|running| running.id == id) {
            running.label = label;
        }
    }

    pub fn end(&mut self, id: ActivityId) {
        self.running.retain(|running| running.id != id);
    }

    /// The question that waits for something else to close; shown first.
    pub fn set_question(&mut self, question: Option<String>) {
        self.question = question;
    }

    /// What says that a host does not answer, and since when; shown
    /// before every activity.
    pub fn set_silent(&mut self, silent: Option<(String, Instant)>) {
        self.silent = silent;
    }

    /// What says that a host does not answer, and for how many seconds.
    #[must_use]
    pub fn silent(&self) -> Option<(&str, u64)> {
        let (label, _) = self.silent.as_ref()?;
        Some((label, self.silent_for))
    }

    /// Whether work runs, shown or not.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        !self.running.is_empty()
    }

    #[must_use]
    pub fn loader(&self) -> Option<&Loader> {
        self.shown.as_ref().map(|shown| &shown.loader)
    }

    /// What runs for `LOADER_DELAY` at `now`: Querion's own work and
    /// requests, the oldest first, each request with the oldest progress
    /// of its servers, then the other progress.
    fn entries(&self, now: Instant) -> Vec<Entry<'_>> {
        let (progress, own): (Vec<&Running>, Vec<&Running>) = self
            .running
            .iter()
            .filter(|running| running.started + LOADER_DELAY <= now)
            .partition(|running| matches!(running.origin, Origin::Server { .. }));
        let mut entries: Vec<Entry<'_>> = own
            .into_iter()
            .map(|running| {
                let progress = progress
                    .iter()
                    .copied()
                    .find(|progress| waits_for(&running.origin, &progress.origin));
                Entry { running, progress }
            })
            .collect();
        let alone: Vec<Entry<'_>> = progress
            .into_iter()
            .filter(|progress| {
                let shown = |entry: &Entry<'_>| {
                    entry
                        .progress
                        .is_some_and(|joined| joined.id == progress.id)
                };
                !entries.iter().any(shown)
            })
            .map(|running| Entry {
                running,
                progress: None,
            })
            .collect();
        entries.extend(alone);
        entries
    }

    /// What there is to show at `now`, and whether it is an activity.
    fn front(&self, now: Instant) -> Option<(Loader, bool)> {
        let entries = self.entries(now);
        if let Some(question) = &self.question {
            let loader = Loader {
                label: question.clone(),
                seconds: None,
                others: entries.len(),
                warning: false,
            };
            return Some((loader, false));
        }
        if let Some((label, since)) = &self.silent {
            let loader = Loader {
                label: label.clone(),
                seconds: seconds(*since, now),
                others: entries.len(),
                warning: true,
            };
            return Some((loader, false));
        }
        let first = entries.first()?;
        let loader = Loader {
            label: first.label(),
            seconds: seconds(first.running.started, now),
            others: entries.len() - 1,
            warning: false,
        };
        Some((loader, true))
    }

    /// Until when the loader stays after `over`, when nothing is there to
    /// show any more: the rest of its hold, and until work that started
    /// as the shown one ended is shown itself.
    fn stays(&self, shown: &Shown, over: Instant) -> Instant {
        let next = self
            .running
            .iter()
            .map(|running| running.started)
            .filter(|&started| started <= over + LOADER_DELAY)
            .max()
            .map_or(over, |started| started + LOADER_DELAY);
        next.max(shown.since + LOADER_HOLD)
    }

    /// Brings the loader up to `now`; true when it changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let before = (self.loader().cloned(), self.silent_for);
        self.silent_for = self.silent.as_ref().map_or(0, |&(_, since)| {
            now.saturating_duration_since(since).as_secs()
        });
        match self.front(now) {
            Some((loader, held)) => {
                let since = self.shown.as_ref().map_or(now, |shown| shown.since);
                self.shown = Some(Shown {
                    loader,
                    since,
                    held,
                    over: None,
                });
            }
            None => {
                if let Some(mut shown) = self.shown.take().filter(|shown| shown.held) {
                    let over = *shown.over.get_or_insert(now);
                    if now < self.stays(&shown, over) {
                        self.shown = Some(shown);
                    }
                }
            }
        }
        (self.loader(), self.silent_for) != (before.0.as_ref(), before.1)
    }

    /// When `tick` next has something to do, the seconds aside.
    #[must_use]
    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        let due = self
            .running
            .iter()
            .map(|running| running.started + LOADER_DELAY)
            .filter(|&at| at > now);
        let gone = self
            .shown
            .as_ref()
            .and_then(|shown| Some(self.stays(shown, shown.over?)));
        due.chain(gone).min()
    }
}

/// Whether a request of `origin` is shown with progress of `progress`.
fn waits_for(origin: &Origin, progress: &Origin) -> bool {
    match (origin, progress) {
        (Origin::Request { servers, .. }, Origin::Server { id, .. }) => servers.contains(id),
        _ => false,
    }
}

fn seconds(since: Instant, now: Instant) -> Option<u64> {
    let took = now.saturating_duration_since(since);
    (took >= LOADER_SECONDS).then_some(took.as_secs())
}

/// Something shown empty until work ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Wait {
    /// The rows of a picker or explorer.
    List(PickerId),
    Preview(PickerId),
    /// A view of a restored session waiting for its file.
    View(ViewId),
}

/// What is shown empty, since when it was first seen so, and whether it
/// says so.
#[derive(Debug, Clone, Default)]
pub(crate) struct Loading(BTreeMap<Wait, (Instant, bool)>);

impl Loading {
    /// Takes what waits now; true when what is said changed.
    fn sync(&mut self, waits: &[Wait], now: Instant) -> bool {
        let mut changed = false;
        self.0.retain(|wait, (_, said)| {
            let still = waits.contains(wait);
            changed |= *said && !still;
            still
        });
        for &wait in waits {
            let (since, said) = self.0.entry(wait).or_insert((now, false));
            if !*said && *since + LOADER_DELAY <= now {
                *said = true;
                changed = true;
            }
        }
        changed
    }

    fn says(&self, wait: Wait) -> bool {
        self.0.get(&wait).is_some_and(|(_, said)| *said)
    }

    fn any(&self) -> bool {
        self.0.values().any(|(_, said)| *said)
    }

    fn deadline(&self) -> Option<Instant> {
        self.0
            .values()
            .filter(|(_, said)| !said)
            .map(|(since, _)| *since + LOADER_DELAY)
            .min()
    }
}

impl Editor {
    #[must_use]
    pub const fn activities(&self) -> &Activities {
        &self.activities
    }

    pub const fn activities_mut(&mut self) -> &mut Activities {
        &mut self.activities
    }

    /// What the loader shows in every window.
    #[must_use]
    pub fn loader(&self) -> Option<&Loader> {
        self.activities.loader()
    }

    /// Brings the loader and what loads up to `now`; true when what is
    /// drawn changed.
    pub fn tick_activities(&mut self, now: Instant) -> bool {
        self.activities.question = self.held_ssh_question();
        let mut waits: Vec<Wait> = self.restoring_views().map(Wait::View).collect();
        self.in_every_window(|editor| {
            let Some(id) = editor.overlay_id() else {
                return;
            };
            let stale = match (&editor.window.picker, &editor.window.explorer) {
                (Some(picker), _) => picker.is_stale(),
                (None, Some(explorer)) => explorer.is_stale(),
                (None, None) => false,
            };
            if stale {
                waits.push(Wait::List(id));
            }
            if editor
                .picker_preview()
                .is_some_and(|pane| matches!(pane.body, PreviewBody::Loading))
            {
                waits.push(Wait::Preview(id));
            }
        });
        let loading = self.loading.sync(&waits, now);
        let closed = self.close_idle_tree_sessions(now);
        self.activities.tick(now) || loading || closed
    }

    /// When `tick_activities` next has something to do; what it shows
    /// moves in between.
    #[must_use]
    pub fn activity_deadline(&self, now: Instant) -> Option<Instant> {
        self.activities
            .deadline(now)
            .into_iter()
            .chain(self.loading.deadline())
            .chain(self.tree_deadline())
            .min()
    }

    /// Whether a spinner is shown.
    #[must_use]
    pub fn is_animated(&self) -> bool {
        self.loader().is_some() || self.loading.any()
    }

    /// Whether the open picker or explorer waits for rows long enough to
    /// say so.
    #[must_use]
    pub fn list_loading(&self) -> bool {
        self.overlay_id()
            .is_some_and(|id| self.loading.says(Wait::List(id)))
    }

    /// Whether the preview waits for its text long enough to say so.
    #[must_use]
    pub fn preview_loading(&self) -> bool {
        self.overlay_id()
            .is_some_and(|id| self.loading.says(Wait::Preview(id)))
    }

    /// Whether the view waits for the file of a restored session long
    /// enough to say so.
    #[must_use]
    pub fn view_loading(&self, view: ViewId) -> bool {
        self.loading.says(Wait::View(view))
    }

    /// The name of the file the view of a restored session waits for.
    #[must_use]
    pub fn waiting_name(&self, view: ViewId) -> Option<String> {
        self.waiting_path(view).map(file_name)
    }

    /// The ssh question that cannot open before what is open closes.
    fn held_ssh_question(&self) -> Option<String> {
        let remote = self.remote.as_ref()?;
        self.ssh_question_held()
            .then(|| format!("{} asks a question, close this to answer", remote.host))
    }
}

/// The last name of `path`, the whole of it without one.
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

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

/// What the loader shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loader {
    pub label: String,
    /// How long it runs, from `LOADER_SECONDS` on.
    pub seconds: Option<u64>,
    /// The other activities running for `LOADER_DELAY`.
    pub others: usize,
}

#[derive(Debug, Clone)]
struct Running {
    id: ActivityId,
    label: String,
    started: Instant,
}

/// The loader as last shown.
#[derive(Debug, Clone)]
struct Shown {
    loader: Loader,
    since: Instant,
    /// Since when nothing is there to show.
    over: Option<Instant>,
}

/// The activities running and the loader.
#[derive(Debug, Clone, Default)]
pub struct Activities {
    /// The oldest first.
    running: Vec<Running>,
    shown: Option<Shown>,
}

impl Activities {
    pub fn start(&mut self, id: ActivityId, label: String, at: Instant) {
        let place = self.running.partition_point(|other| other.started <= at);
        self.running.insert(
            place,
            Running {
                id,
                label,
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

    /// Whether work runs, shown or not.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        !self.running.is_empty()
    }

    #[must_use]
    pub fn loader(&self) -> Option<&Loader> {
        self.shown.as_ref().map(|shown| &shown.loader)
    }

    /// What there is to show at `now`: the oldest activity running for
    /// `LOADER_DELAY`.
    fn front(&self, now: Instant) -> Option<Loader> {
        let mut shown = self
            .running
            .iter()
            .filter(|running| running.started + LOADER_DELAY <= now);
        let first = shown.next()?;
        Some(Loader {
            label: first.label.clone(),
            seconds: seconds(first.started, now),
            others: shown.count(),
        })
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
        let before = self.loader().cloned();
        match self.front(now) {
            Some(loader) => {
                let since = self.shown.as_ref().map_or(now, |shown| shown.since);
                self.shown = Some(Shown {
                    loader,
                    since,
                    over: None,
                });
            }
            None => {
                if let Some(mut shown) = self.shown.take() {
                    let over = *shown.over.get_or_insert(now);
                    if now < self.stays(&shown, over) {
                        self.shown = Some(shown);
                    }
                }
            }
        }
        self.loader() != before.as_ref()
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
}

/// The last name of `path`, the whole of it without one.
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

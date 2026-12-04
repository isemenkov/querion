//! The work a server tells of through `$/progress`, in the loader.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use querion_editor::{Origin, ServerId};
use querion_lsp::protocol::{Id, WorkDoneProgress};

use crate::activity::{Guard, Loader};

/// How far apart a server's reports reach the UI thread, at least.
const RATE: Duration = Duration::from_millis(100);
/// How many chars of a title or message are kept.
const TEXT_LIMIT: usize = 200;

/// One token's work.
#[derive(Debug)]
struct Work {
    guard: Guard,
    title: String,
    message: String,
    percentage: Option<u8>,
    /// The label the loader has.
    told: String,
}

impl Work {
    fn label(&self) -> String {
        label(&self.title, &self.message, self.percentage)
    }

    fn changed(&self) -> bool {
        self.told != self.label()
    }
}

/// A server's work, over as a whole when dropped.
#[derive(Debug)]
pub(super) struct Progress {
    loader: Loader,
    server: ServerId,
    name: String,
    works: BTreeMap<Id, Work>,
    /// When the loader was last told of a begin or of reports.
    last: Option<Instant>,
}

impl Progress {
    pub(super) const fn new(loader: Loader, server: ServerId, name: String) -> Self {
        Self {
            loader,
            server,
            name,
            works: BTreeMap::new(),
            last: None,
        }
    }

    pub(super) fn take(&mut self, token: Id, progress: WorkDoneProgress, now: Instant) {
        match progress {
            WorkDoneProgress::Begin {
                title,
                message,
                percentage,
            } => {
                let title = line(&title);
                let message = line(&message.unwrap_or_default());
                let told = label(&title, &message, percentage);
                let origin = Origin::Server {
                    id: self.server,
                    name: self.name.clone(),
                };
                if self.due().is_none() {
                    self.last = Some(now);
                }
                let guard = self.loader.start_from(told.clone(), origin);
                self.works.insert(
                    token,
                    Work {
                        guard,
                        title,
                        message,
                        percentage,
                        told,
                    },
                );
            }
            WorkDoneProgress::Report {
                message,
                percentage,
            } => {
                let Some(work) = self.works.get_mut(&token) else {
                    return;
                };
                if let Some(message) = message {
                    work.message = line(&message);
                }
                work.percentage = percentage;
                if self.due().is_some_and(|due| due <= now) {
                    self.update(now);
                }
            }
            WorkDoneProgress::End => {
                self.works.remove(&token);
            }
        }
    }

    /// When the loader is told of the reports it does not have yet.
    pub(super) fn due(&self) -> Option<Instant> {
        let last = self.last?;
        self.works
            .values()
            .any(Work::changed)
            .then_some(last + RATE)
    }

    /// Tells the loader the newest of every work reported on.
    pub(super) fn update(&mut self, now: Instant) {
        let mut labels = Vec::new();
        for work in self.works.values_mut().filter(|work| work.changed()) {
            work.told = work.label();
            labels.push((&work.guard, work.told.clone()));
        }
        if !labels.is_empty() {
            self.loader.progresses(labels);
            self.last = Some(now);
        }
    }

    pub(super) fn end_all(&mut self) {
        self.works.clear();
    }
}

fn label(title: &str, message: &str, percentage: Option<u8>) -> String {
    let percentage = percentage.map_or_default(|percentage| format!("{percentage}%"));
    let parts: Vec<&str> = [title, message, &percentage]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    parts.join("  ")
}

/// The start of `text` on one line, without control characters.
fn line(text: &str) -> String {
    let text: String = text
        .chars()
        .take(TEXT_LIMIT)
        .filter(|c| c.is_whitespace() || !c.is_control())
        .collect();
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ")
}

#[cfg(test)]
mod tests;

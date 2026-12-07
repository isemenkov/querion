use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use log::{info, warn};

use crate::file as file_io;
use crate::recovery::{self, OpenDoc, Recovered, Recovery, Restored};
use crate::workers;

use super::{App, Outcome};
use crate::recovery::WriteDone;

/// The recovery files, and what their last scan found.
#[derive(Debug)]
pub(super) struct RecoveryState {
    pub(super) files: Recovery,
    /// What the last scan found, for the answer to the offer.
    pub(super) found: Vec<Recovered>,
    /// A scan result waiting for the start-up file's open result.
    pub(super) held_offer: Option<Vec<Recovered>>,
}

impl App {
    /// Whether the start-up file or restored files are still being read.
    pub(super) fn waiting_opens(&self) -> bool {
        self.opening || self.editor.is_restoring()
    }

    /// Makes the recovery offer held for the start-up opens once they are
    /// answered.
    pub(super) fn release_offer(&mut self) {
        if !self.waiting_opens()
            && let Some(found) = self.recovery.held_offer.take()
        {
            self.offer(found);
        }
    }

    /// Writes the session on a worker when its time has come.
    pub(super) fn write_session(&mut self, now: Instant) {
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

    /// Looks for crashed sessions' documents on a worker.
    pub(super) fn scan_recovery(&mut self, manual: bool) {
        let Some(shared) = self.recovery.files.shared() else {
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

    pub(super) fn offer(&mut self, found: Vec<Recovered>) {
        let names: Vec<String> = found.iter().map(Recovered::name).collect();
        if !found.is_empty() {
            info!("{} unsaved documents from a crash", found.len());
        }
        self.recovery.found = found;
        self.editor.offer_recovery(&names);
    }

    /// The answer to the offer: restore on a worker, or remove the files.
    pub(super) fn recover(&mut self, restore: bool) {
        let found = std::mem::take(&mut self.recovery.found);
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
    pub(super) fn restored(&mut self, restored: Restored) {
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
        self.recovery.files.restored(retire, Instant::now());
        self.recovery
            .files
            .sync(&self.editor, Instant::now(), false);
        self.redraw_soon();
    }

    /// Starts the writer when its time has come.
    pub(super) fn write_recovery(&mut self, now: Instant) {
        if self.recovery.files.deadline().is_none_or(|at| at > now) {
            return;
        }
        let Some(job) = self.recovery.files.start() else {
            return;
        };
        let unstarted = job.clone();
        let panicked = job.clone();
        let started = self.workers.blocking(
            move || Outcome::RecoveryWritten(job.run()),
            move |message| Outcome::RecoveryWritten(panicked.failed(&message)),
        );
        if let Err(message) = started
            && let Some(message) = self.recovery.files.finish(unstarted.failed(&message))
        {
            self.editor.set_message(message);
        }
    }

    pub(super) fn recovery_written(&mut self, done: WriteDone) {
        if let Some(message) = self.recovery.files.finish(done) {
            self.editor.set_message(message);
            self.redraw_soon();
        }
    }

    pub(super) fn scanned(&mut self, manual: bool, found: Vec<Recovered>) {
        if !manual && self.waiting_opens() {
            self.recovery.held_offer = Some(found).filter(|found| !found.is_empty());
        } else if manual || !found.is_empty() {
            self.offer(found);
        }
        self.redraw_soon();
    }
}

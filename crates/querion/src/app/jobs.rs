use std::collections::BTreeMap;
use std::env;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use log::{debug, warn};
use querion_core::Rope;
use querion_editor::{DocumentId, FormatSource, PickerId, Place, Request};
use winit::event_loop::ActiveEventLoop;

use crate::activity;
use crate::disk::{self, SaveDone, SaveJob};
use crate::file::{self as file_io, Loaded};
use crate::find::{FindDone, FindJob};
use crate::list_dir;
use crate::parse::{ParseDone, ParseJob};
use crate::paths;
use crate::walk::{FILE_CAP, Listed, RankDone, RankJob, Walk};

use super::{App, Outcome, failure, measure, text_settings};
use crate::disk::Checked;
use querion_core::ChangeSet;
use querion_render::TextSystem;

/// The file listings running, by picker, with what stops each.
#[derive(Debug, Default)]
pub(super) struct Listings {
    pub(super) walk: BTreeMap<PickerId, Arc<AtomicBool>>,
}

impl App {
    pub(super) fn finished(&mut self, event_loop: &ActiveEventLoop, outcome: Outcome) {
        match outcome {
            Outcome::Fonts(Ok(text)) => self.fonts_loaded(*text),
            Outcome::Fonts(Err(message)) => {
                self.fail(event_loop, format!("cannot load fonts: {message}"));
            }
            Outcome::Opened {
                path,
                place,
                result,
            } => self.opened(path, place, result),
            Outcome::Saved(done) => self.saved(done),
            Outcome::Checked(results) => self.checked(results),
            Outcome::Clipboard(event) => self.clipboard(event),
            Outcome::RecoveryWritten(done) => self.recovery_written(done),
            Outcome::Scanned { manual, found } => self.scanned(manual, found),
            Outcome::Restored(restored) => self.restored(restored),
            Outcome::Found(done) => self.found(done),
            Outcome::Listed(listed) => self.listed(listed),
            Outcome::PathListed { seq, entries } => self.path_listed(seq, &entries),
            Outcome::Ranked(done) => self.ranked(done),
            Outcome::Parsed(done) => self.parsed(done),
            Outcome::Database(done) => self.database_done(done),
            Outcome::ExportPath { id, checked } => self.editor.export_path_checked(id, checked),
            Outcome::DatabasesMade(made) | Outcome::ConsoleMade(made) => self.databases_made(made),
            Outcome::DatabasesEdited { id, read, done } => self.databases_edited(id, read, done),
            Outcome::EnvRead { id, read } => self.env_read(id, read),
            Outcome::SessionWritten(result) => self.session_written(result),
            Outcome::Logo(result) => self.logo_decoded(result),
            Outcome::LogoResized(size, result) => self.logo_resized(size, result),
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
            } => self.formatted(document, seq, result),
        }
    }

    pub(super) fn opened(&mut self, path: PathBuf, place: Place, result: io::Result<Loaded>) {
        self.disk.opened(&mut self.editor, path, place, result);
        self.requests();
        self.opening = false;
        self.release_offer();
        self.redraw_soon();
    }

    /// Runs the document's external formatter on a worker.
    pub(super) fn start_format(
        &mut self,
        document: DocumentId,
        seq: u64,
        text: Rope,
        source: FormatSource,
    ) {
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

    pub(super) fn saved(&mut self, done: SaveDone) {
        self.saves.running.remove(&done.document);
        if let Some(next) = self.disk.saved(&mut self.editor, done) {
            self.start_save(next);
        }
        self.redraw_soon();
    }

    /// Hands a tree to the editor and starts the waiting parse of the
    /// same document.
    pub(super) fn parsed(&mut self, done: ParseDone) {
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

    /// Hands search hits to the editor and starts the waiting search.
    pub(super) fn found(&mut self, done: FindDone) {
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
    pub(super) fn listed(&mut self, listed: Listed) {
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
    pub(super) fn start_path_dir(&mut self, seq: u64, dir: PathBuf) {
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

    pub(super) fn path_listed(&mut self, seq: u64, entries: &[querion_editor::DirEntry]) {
        if self.editor.path_dir_result(seq, entries) {
            self.redraw_soon();
        }
    }

    /// Hands a ranking to the picker and starts the waiting one.
    pub(super) fn ranked(&mut self, done: RankDone) {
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
    pub(super) fn check_walk(&mut self) {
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
    pub(super) fn start_walk(&mut self, picker: PickerId, root: PathBuf) {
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
    pub(super) fn start_rank(&mut self, job: RankJob) {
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

    /// Carries out the requests the editor queued.
    pub(super) fn requests(&mut self) {
        for request in self.editor.take_requests() {
            match request {
                Request::Open { path, place } => self.open_file(&path, place),
                request @ Request::Save { .. } => self.save(request),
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
                Request::SetSelection { target, text } => self.set_selection(target, text),
                Request::Paste { target, seq } => self.paste(target, seq),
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
                | Request::DatabaseApply { .. }
                | Request::DatabaseReview { .. }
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
                | Request::DatabaseListening { .. }
                | Request::DatabaseDockerAccount { .. }) => self.database_request(request),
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
    pub(super) fn job(&mut self, request: Request) {
        match request {
            Request::FindAll {
                document,
                version,
                generation,
                pattern,
                text,
            } => self.find_all(FindJob {
                document,
                version,
                generation,
                pattern,
                text,
            }),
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
            } => self.rank(RankJob {
                picker,
                generation,
                query,
                kind,
                items,
                narrow,
            }),
            _ => {}
        }
    }

    fn find_all(&mut self, job: FindJob) {
        if let Some(job) = self.finder.request(job) {
            self.start_find(job);
        }
    }

    fn rank(&mut self, job: RankJob) {
        if let Some(job) = self.ranker.request(job) {
            self.start_rank(job);
        }
    }

    fn save(&mut self, request: Request) {
        let home = env::var_os("HOME");
        if let Some(job) = self.disk.save(&mut self.editor, request, home.as_deref()) {
            self.start_save(job);
        }
    }

    /// Shows the document open at the resolved path at `place`, or reads
    /// the file on a worker.
    pub(super) fn open_file(&mut self, typed: &std::path::Path, place: Place) {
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

    /// Finds the hits of a search on a worker; one that cannot start lets
    /// the waiting one try.
    pub(super) fn start_find(&mut self, job: FindJob) {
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
    pub(super) fn start_parse(&mut self, job: ParseJob) {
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

    pub(super) fn start_save(&mut self, job: SaveJob) {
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
    pub(super) fn check_files(&self) {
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

    fn fonts_loaded(&mut self, mut text: TextSystem) {
        debug!(
            "fonts ready {} µs after start",
            self.started.elapsed().as_micros()
        );
        text.set_settings(text_settings(&self.config.settings.config));
        self.editor.set_measure(measure(&text));
        self.text = Some(text);
        self.redraw_soon();
    }

    fn checked(&mut self, results: Vec<Checked>) {
        self.disk.checked(&mut self.editor, results);
        self.redraw_soon();
    }

    fn session_written(&mut self, result: Result<(), String>) {
        if let Some(message) = self.saver.finish(result) {
            self.editor.set_message(message);
            self.redraw_soon();
        }
    }

    fn formatted(&mut self, document: DocumentId, seq: u64, result: Result<ChangeSet, String>) {
        if self
            .editor
            .format_result(document, seq, result, Instant::now())
        {
            self.requests();
        }
        self.redraw_soon();
    }
}

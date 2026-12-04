use std::backtrace::Backtrace;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::panic;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use log::{debug, warn};
use querion_core::{ChangeSet, Rope};
use querion_editor::{DocumentId, Editor, Encoding, FileText, path_text};

use crate::file::{self, Stamp};
use crate::log_file::PanicLog;
use crate::lsp::Groups;
use crate::paths::create_private_dir;
use crate::remote::Backend;

/// Pause after the last input before unwritten documents are written.
pub(crate) const PAUSE: Duration = Duration::from_secs(4);
/// Longest wait after the first unwritten change, for long typing runs.
pub(crate) const CAP: Duration = Duration::from_secs(60);

const MAGIC: &str = "querion-recovery 1";
/// The format of entries of a remote Querion, with a `target` line.
const MAGIC_REMOTE: &str = "querion-recovery 2";
const LOCK: &str = "lock";
const SUFFIX: &str = ".txt";
const MAX_HEADER: u64 = 64 * 1024;
const TEMP_TRIES: u32 = 100;
/// How long the panic hook waits for a writer job holding the session.
const HOOK_WAIT: Duration = Duration::from_secs(2);
const HOOK_POLL: Duration = Duration::from_millis(10);

/// What a recovery file says about its document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) path: Option<PathBuf>,
    /// The `ssh://` authority of a remote Querion's document.
    pub(crate) target: Option<String>,
    pub(crate) encoding: Encoding,
    pub(crate) written_ms: u64,
}

impl Header {
    fn encode(&self) -> Vec<u8> {
        let magic = if self.target.is_some() {
            MAGIC_REMOTE
        } else {
            MAGIC
        };
        let mut out = format!("{magic}\npath ").into_bytes();
        match &self.path {
            None => out.push(b'-'),
            Some(path) => out.extend_from_slice(path_text::encode(path).as_bytes()),
        }
        if let Some(target) = &self.target {
            out.extend_from_slice(format!("\ntarget {target}").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "\nencoding {}\nwritten-ms {}\n\n",
                self.encoding.name(),
                self.written_ms
            )
            .as_bytes(),
        );
        out
    }

    /// Reads the header and the empty line after it; the text follows.
    fn read(reader: &mut impl BufRead) -> io::Result<Self> {
        let mut limited = reader.take(MAX_HEADER);
        let mut line = |what: &str| -> io::Result<Vec<u8>> {
            let mut buf = Vec::new();
            limited.read_until(b'\n', &mut buf)?;
            if buf.pop() != Some(b'\n') {
                return Err(invalid(format!("the header ends before {what}")));
            }
            Ok(buf)
        };
        let magic = line("the magic line")?;
        let remote = match magic.as_slice() {
            m if m == MAGIC.as_bytes() => false,
            m if m == MAGIC_REMOTE.as_bytes() => true,
            m if m.starts_with(b"querion-recovery ") => {
                return Err(invalid("unknown recovery file version".to_owned()));
            }
            _ => return Err(invalid("not a recovery file".to_owned())),
        };
        let path_line = line("the path")?;
        let path = match field(&path_line, "path")? {
            b"-" => None,
            encoded => Some(path_text::decode(encoded).map_err(|err| invalid(err.to_string()))?),
        };
        let target = if remote {
            let target_line = line("the target")?;
            let target = std::str::from_utf8(field(&target_line, "target")?)
                .ok()
                .filter(|target| target.starts_with("ssh://"))
                .ok_or_else(|| invalid("bad target".to_owned()))?;
            Some(target.to_owned())
        } else {
            None
        };
        let encoding_line = line("the encoding")?;
        let encoding = match field(&encoding_line, "encoding")? {
            b"UTF-8" => Encoding::Utf8,
            b"UTF-8 BOM" => Encoding::Utf8Bom,
            _ => return Err(invalid("unknown encoding".to_owned())),
        };
        let time_line = line("the time")?;
        let written_ms = std::str::from_utf8(field(&time_line, "written-ms")?)
            .ok()
            .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|digits| digits.parse().ok())
            .ok_or_else(|| invalid("bad written-ms".to_owned()))?;
        if !line("the text")?.is_empty() {
            return Err(invalid("no empty line after the header".to_owned()));
        }
        Ok(Self {
            path,
            target,
            encoding,
            written_ms,
        })
    }
}

fn field<'a>(line: &'a [u8], name: &str) -> io::Result<&'a [u8]> {
    line.strip_prefix(name.as_bytes())
        .and_then(|rest| rest.strip_prefix(b" "))
        .ok_or_else(|| invalid(format!("no {name} line")))
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn now_ms() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

fn file_name(id: DocumentId) -> String {
    format!("{id}{SUFFIX}")
}

/// A modified document as the UI thread last saw it.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    id: DocumentId,
    path: Option<PathBuf>,
    encoding: Encoding,
    version: u64,
    text: Rope,
    /// Whether the session's file holds this version.
    written: bool,
}

impl Entry {
    fn same(&self, other: &Self) -> bool {
        self.id == other.id
            && self.version == other.version
            && self.path == other.path
            && self.encoding == other.encoding
            && self.written == other.written
    }
}

#[derive(Debug, Default)]
struct Session {
    /// The session dir and its locked `lock` file, once made.
    dir: Option<(PathBuf, File)>,
    /// Set on quit and exit: nothing is written any more.
    closed: bool,
}

/// What the UI thread, the writer job and the panic hook share: this
/// session's dir under `root` and the snapshot of modified documents.
#[derive(Debug)]
pub(crate) struct Shared {
    root: PathBuf,
    name: String,
    /// The `ssh://` authority the documents of a remote Querion are on.
    target: Option<String>,
    session: Mutex<Session>,
    snapshot: Mutex<Vec<Entry>>,
}

impl Shared {
    /// The session is `<start-ms>-<pid>`; its dir is made on the first
    /// write.
    #[cfg(test)]
    pub(crate) fn new(root: PathBuf) -> Arc<Self> {
        Self::on(root, None)
    }

    /// As `new`, for the documents of a remote Querion on `target`.
    pub(crate) fn on(root: PathBuf, target: Option<String>) -> Arc<Self> {
        Arc::new(Self {
            root,
            target,
            name: format!("{}-{}", now_ms(), process::id()),
            session: Mutex::new(Session::default()),
            snapshot: Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    /// `patient` waits as long as it takes; otherwise up to `HOOK_WAIT`,
    /// for the panic hook, whose thread may hold the lock itself.
    fn session(&self, patient: bool) -> io::Result<MutexGuard<'_, Session>> {
        if patient {
            return Ok(self.locked());
        }
        let until = Instant::now() + HOOK_WAIT;
        loop {
            match self.session.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    thread::sleep(HOOK_POLL);
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::other("the session dir is busy"));
                }
            }
        }
    }

    fn locked(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The session dir, made under a dot name with a locked `lock` file
    /// and renamed into place, so a scan never sees it unlocked.
    fn dir(&self, session: &mut Session) -> io::Result<PathBuf> {
        if session.closed {
            return Err(io::Error::other("the session has ended"));
        }
        if let Some((dir, _)) = &session.dir {
            return Ok(dir.clone());
        }
        create_private_dir(&self.root)?;
        let building = self.root.join(format!(".{}.new", self.name));
        DirBuilder::new().mode(0o700).create(&building)?;
        let made = (|| {
            let lock = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(building.join(LOCK))?;
            lock.try_lock().map_err(|err| match err {
                fs::TryLockError::Error(err) => err,
                fs::TryLockError::WouldBlock => io::Error::other("the session lock is taken"),
            })?;
            let dir = self.root.join(&self.name);
            fs::rename(&building, &dir)?;
            File::open(&self.root)?.sync_all()?;
            Ok((dir, lock))
        })();
        match made {
            Ok((dir, lock)) => {
                debug!("recovery files go to {}", dir.display());
                session.dir = Some((dir.clone(), lock));
                Ok(dir)
            }
            Err(err) => {
                let _ = fs::remove_dir_all(&building);
                Err(err)
            }
        }
    }

    /// Temp, write, `sync_all`, rename, dir `sync_all`; the temp is
    /// removed on failure. Only the temp's creation and the rename hold
    /// the session lock, so the text is written without it.
    fn write(&self, entry: &Entry, patient: bool) -> io::Result<()> {
        let header = Header {
            path: entry.path.clone(),
            target: self.target.clone(),
            encoding: entry.encoding,
            written_ms: now_ms(),
        };
        let (dir, temp, file) = {
            let mut session = self.session(patient)?;
            let dir = self.dir(&mut session)?;
            let (temp, file) = create_temp(&dir, entry.id)?;
            (dir, temp, file)
        };
        let result = fill(&file, &header, &entry.text).and_then(|()| {
            let session = self.session(patient)?;
            if session.closed {
                return Err(io::Error::other("the session has ended"));
            }
            fs::rename(&temp, dir.join(file_name(entry.id)))?;
            File::open(&dir)?.sync_all()
        });
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn remove(&self, id: DocumentId) -> io::Result<()> {
        let session = self.locked();
        let Some((dir, _)) = &session.dir else {
            return Ok(());
        };
        match fs::remove_file(dir.join(file_name(id))) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }

    fn swap(&self, entries: Vec<Entry>) {
        *self.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = entries;
    }

    /// Writes the snapshot's unwritten documents and removes files of
    /// documents no longer in it; returns how many documents the session
    /// keeps. Not `patient`: the snapshot is skipped while its lock is
    /// held, as it is when the panicking thread holds it.
    pub(crate) fn write_unwritten(&self, patient: bool) -> io::Result<usize> {
        let entries = if patient {
            self.snapshot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        } else {
            match self.snapshot.try_lock() {
                Ok(guard) => guard.clone(),
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().clone(),
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::other("the snapshot is busy"));
                }
            }
        };
        let mut first = Ok(());
        for entry in entries.iter().filter(|entry| !entry.written) {
            if let Err(err) = self.write(entry, patient)
                && first.is_ok()
            {
                first = Err(err);
            }
        }
        let keep: BTreeSet<String> = entries.iter().map(|entry| file_name(entry.id)).collect();
        if let Err(err) = self.remove_others(&keep, patient)
            && first.is_ok()
        {
            first = Err(err);
        }
        first.map(|()| entries.len())
    }

    fn remove_others(&self, keep: &BTreeSet<String>, patient: bool) -> io::Result<()> {
        let session = self.session(patient)?;
        let Some((dir, _)) = &session.dir else {
            return Ok(());
        };
        for entry in fs::read_dir(dir)? {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(SUFFIX) && !name.starts_with('.') && !keep.contains(name.as_ref()) {
                fs::remove_file(dir.join(name.as_ref()))?;
            }
        }
        Ok(())
    }

    /// Ends the session on quit: its dir goes, and nothing is written
    /// after.
    pub(crate) fn quit(&self) {
        let mut session = self.locked();
        session.closed = true;
        if let Some((dir, lock)) = session.dir.take() {
            if let Err(err) = fs::remove_dir_all(&dir) {
                warn!("cannot remove {}: {err}", dir.display());
            }
            drop(lock);
        }
    }

    /// Ends the session keeping its files for the next start, after
    /// writing what is unwritten; returns how many documents it keeps.
    pub(crate) fn keep(&self) -> io::Result<usize> {
        let kept = self.write_unwritten(true);
        self.locked().closed = true;
        kept
    }
}

/// `.<id>.txt.<pid>-<n>` in `dir`, mode `0600`.
fn create_temp(dir: &Path, id: DocumentId) -> io::Result<(PathBuf, File)> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    for _ in 0..TEMP_TRIES {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{}.{}-{n}", file_name(id), process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
        {
            Ok(file) => return Ok((temp, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free temporary file name",
    ))
}

fn fill(file: &File, header: &Header, text: &Rope) -> io::Result<()> {
    let mut out = BufWriter::with_capacity(64 * 1024, file);
    out.write_all(&header.encode())?;
    for chunk in text.chunks() {
        out.write_all(chunk.as_bytes())?;
    }
    out.flush()?;
    drop(out);
    file.sync_all()
}

/// The next write: `PAUSE` after the last input, at most `CAP` after the
/// first unwritten change, at once when `urgent`; none while a job runs
/// or with nothing unwritten.
pub(crate) fn due(
    last_input: Option<Instant>,
    first: Option<Instant>,
    running: bool,
    urgent: bool,
) -> Option<Instant> {
    if running {
        return None;
    }
    let first = first?;
    if urgent {
        return Some(first);
    }
    let pause = last_input.map_or(first, |input| input.max(first)) + PAUSE;
    Some(pause.min(first + CAP))
}

/// What the writer's next run depends on.
#[derive(Debug, Clone, Copy)]
struct Timing {
    last_input: Option<Instant>,
    /// When the oldest change not yet written was seen.
    first: Option<Instant>,
    running: bool,
    /// Restored documents: write at once.
    urgent: bool,
}

/// The recovery state the UI thread keeps: which versions the session's
/// files hold, and when the writer runs next.
#[derive(Debug)]
pub(crate) struct Recovery {
    shared: Option<Arc<Shared>>,
    entries: Vec<Entry>,
    written: BTreeMap<DocumentId, u64>,
    /// Documents whose write failed for a full disk, at that version.
    full: BTreeMap<DocumentId, u64>,
    timing: Timing,
    /// A write failed; the next try waits for input.
    stalled: bool,
    warned: bool,
    /// Files of crashed sessions to remove once this session's write
    /// after the restore is synced.
    retire: Vec<PathBuf>,
}

impl Recovery {
    /// Inert without `shared`.
    pub(crate) const fn new(shared: Option<Arc<Shared>>) -> Self {
        Self {
            shared,
            entries: Vec::new(),
            written: BTreeMap::new(),
            full: BTreeMap::new(),
            timing: Timing {
                last_input: None,
                first: None,
                running: false,
                urgent: false,
            },
            stalled: false,
            warned: false,
            retire: Vec::new(),
        }
    }

    /// The documents took a new path: their recovery files are written
    /// again with it.
    pub(crate) fn moved(&mut self, documents: impl IntoIterator<Item = DocumentId>) {
        for document in documents {
            self.written.remove(&document);
            self.full.remove(&document);
        }
    }

    pub(crate) fn shared(&self) -> Option<&Arc<Shared>> {
        self.shared.as_ref()
    }

    /// Takes the editor's modified documents into the snapshot, `input`
    /// after a key or text.
    pub(crate) fn sync(&mut self, editor: &Editor, now: Instant, input: bool) {
        let Some(shared) = &self.shared else {
            return;
        };
        let entries: Vec<Entry> = editor
            .documents()
            .filter(|(_, doc)| doc.is_modified() && doc.read_only().is_none())
            .map(|(id, doc)| Entry {
                id,
                path: doc.path().map(Path::to_path_buf),
                encoding: doc.encoding(),
                version: doc.version(),
                text: doc.text().clone(),
                written: self.written.get(&id) == Some(&doc.version()),
            })
            .collect();
        let changed = entries.len() != self.entries.len()
            || entries.iter().zip(&self.entries).any(|(a, b)| !a.same(b));
        if changed {
            shared.swap(entries.clone());
            self.entries = entries;
        }
        if input {
            self.timing.last_input = Some(now);
            self.stalled = false;
        }
        if !self.pending() {
            self.timing.first = None;
        } else if self.timing.first.is_none() && !self.stalled {
            self.timing.first = Some(now);
        }
    }

    fn blocked(&self, entry: &Entry) -> bool {
        self.full.get(&entry.id) == Some(&entry.version)
    }

    fn pending(&self) -> bool {
        let ids: BTreeSet<DocumentId> = self.entries.iter().map(|entry| entry.id).collect();
        self.entries
            .iter()
            .any(|entry| !entry.written && !self.blocked(entry))
            || self.written.keys().any(|id| !ids.contains(id))
            || !self.retire.is_empty()
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.shared.as_ref()?;
        let Timing {
            last_input,
            first,
            running,
            urgent,
        } = self.timing;
        due(last_input, first, running, urgent)
    }

    /// The writer job for what is unwritten now.
    pub(crate) fn start(&mut self) -> Option<WriteJob> {
        let shared = Arc::clone(self.shared.as_ref()?);
        if self.timing.running {
            return None;
        }
        let ids: BTreeSet<DocumentId> = self.entries.iter().map(|entry| entry.id).collect();
        let write: Vec<Entry> = self
            .entries
            .iter()
            .filter(|entry| !entry.written && !self.blocked(entry))
            .cloned()
            .collect();
        let remove: Vec<DocumentId> = self
            .written
            .keys()
            .filter(|id| !ids.contains(id))
            .copied()
            .collect();
        let held = self.entries.iter().any(|entry| self.blocked(entry));
        let retire = if held {
            Vec::new()
        } else {
            self.retire.clone()
        };
        self.timing.running = true;
        self.timing.urgent = false;
        self.timing.first = None;
        Some(WriteJob {
            shared,
            write,
            remove,
            retire,
        })
    }

    /// Records a finished writer job; the message is for the status bar,
    /// once per session.
    pub(crate) fn finish(&mut self, done: WriteDone) -> Option<String> {
        self.timing.running = false;
        for (id, version) in done.written {
            self.written.insert(id, version);
            self.full.remove(&id);
        }
        for id in done.removed {
            self.written.remove(&id);
            self.full.remove(&id);
        }
        if done.retired {
            self.retire.clear();
        }
        let mut message = None;
        for (id, version, err) in &done.failed {
            if err.kind() == io::ErrorKind::StorageFull {
                self.full.insert(*id, *version);
            }
            if self.warned {
                debug!("cannot write recovery files: {err}");
            } else {
                warn!("cannot write recovery files: {err}");
                self.warned = true;
                message = Some(format!("cannot write recovery files: {err}"));
            }
        }
        self.stalled = !done.failed.is_empty();
        message
    }

    /// Files of crashed sessions now restored or discarded into this one:
    /// removed after the next write, which runs at once.
    pub(crate) fn restored(&mut self, files: Vec<PathBuf>, now: Instant) {
        if self.shared.is_none() {
            return;
        }
        self.retire.extend(files);
        self.timing.urgent = true;
        self.stalled = false;
        self.timing.first.get_or_insert(now);
    }
}

/// One run of the writer.
#[derive(Debug, Clone)]
pub(crate) struct WriteJob {
    shared: Arc<Shared>,
    write: Vec<Entry>,
    remove: Vec<DocumentId>,
    retire: Vec<PathBuf>,
}

#[derive(Debug, Default)]
pub(crate) struct WriteDone {
    written: Vec<(DocumentId, u64)>,
    removed: Vec<DocumentId>,
    failed: Vec<(DocumentId, u64, io::Error)>,
    retired: bool,
}

impl WriteJob {
    pub(crate) fn run(&self) -> WriteDone {
        let mut done = WriteDone::default();
        for entry in &self.write {
            match self.shared.write(entry, true) {
                Ok(()) => done.written.push((entry.id, entry.version)),
                Err(err) => done.failed.push((entry.id, entry.version, err)),
            }
        }
        for &id in &self.remove {
            match self.shared.remove(id) {
                Ok(()) => done.removed.push(id),
                Err(err) => done.failed.push((id, 0, err)),
            }
        }
        if done.failed.is_empty() && !self.retire.is_empty() {
            match retire(&self.retire) {
                Ok(()) => done.retired = true,
                Err(err) => warn!("cannot remove recovered files: {err}"),
            }
        }
        done
    }

    /// Every document of the job failed with `message`.
    pub(crate) fn failed(&self, message: &str) -> WriteDone {
        WriteDone {
            failed: self
                .write
                .iter()
                .map(|entry| {
                    (
                        entry.id,
                        entry.version,
                        io::Error::other(message.to_owned()),
                    )
                })
                .collect(),
            ..WriteDone::default()
        }
    }
}

/// A document a crashed session left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Recovered {
    pub(crate) file: PathBuf,
    pub(crate) header: Header,
}

impl Recovered {
    pub(crate) fn name(&self) -> String {
        self.header
            .path
            .as_deref()
            .map_or_else(|| "[scratch]".to_owned(), name)
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Documents of dead sessions under `root`, oldest first: session dirs
/// other than `own` whose lock can be taken. Only headers are read.
/// Unreadable files are logged and left; dead dirs without documents
/// are removed.
#[cfg(test)]
pub(crate) fn scan(root: &Path, own: &str) -> Vec<Recovered> {
    scan_on(root, own, None)
}

/// As `scan`, keeping only the documents of `target`, `None` for local
/// ones; the others stay for the Querion they belong to.
pub(crate) fn scan_on(root: &Path, own: &str, target: Option<&str>) -> Vec<Recovered> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            warn!("cannot read {}: {err}", root.display());
            return Vec::new();
        }
    };
    let mut found = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        if name.as_bytes().starts_with(b".")
            || name == own
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let dir = entry.path();
        let lock = match File::open(dir.join(LOCK)) {
            Ok(lock) => match lock.try_lock() {
                Ok(()) => Some(lock),
                Err(fs::TryLockError::WouldBlock) => continue,
                Err(fs::TryLockError::Error(err)) => {
                    warn!("cannot lock {}: {err}", dir.join(LOCK).display());
                    continue;
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => {
                warn!("cannot open {}: {err}", dir.join(LOCK).display());
                continue;
            }
        };
        let (documents, unreadable) = session_files(&dir);
        if documents.is_empty() && unreadable == 0 {
            debug!("removing empty recovery dir {}", dir.display());
            if let Err(err) = fs::remove_dir_all(&dir) {
                warn!("cannot remove {}: {err}", dir.display());
            }
        }
        drop(lock);
        found.extend(
            documents
                .into_iter()
                .filter(|document| document.header.target.as_deref() == target),
        );
    }
    found.sort_by(|a, b| (a.header.written_ms, &a.file).cmp(&(b.header.written_ms, &b.file)));
    found
}

/// The readable documents in a dead session dir and how many were not.
fn session_files(dir: &Path) -> (Vec<Recovered>, usize) {
    let mut documents = Vec::new();
    let mut unreadable = 0;
    let Ok(entries) = fs::read_dir(dir) else {
        warn!("cannot read {}", dir.display());
        return (documents, 1);
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || !name.ends_with(SUFFIX) {
            continue;
        }
        let file = entry.path();
        let header = File::open(&file).and_then(|f| Header::read(&mut BufReader::new(f)));
        match header {
            Ok(header) => documents.push(Recovered { file, header }),
            Err(err) => {
                warn!("cannot read recovery file {}: {err}", file.display());
                unreadable += 1;
            }
        }
    }
    (documents, unreadable)
}

/// The text after the header.
fn read_text(file: &Path) -> io::Result<(Header, Rope)> {
    let mut reader = BufReader::new(File::open(file)?);
    let header = Header::read(&mut reader)?;
    let text = Rope::from_reader(reader)?;
    Ok((header, text))
}

/// Removes recovered files, then each dir of theirs left with nothing
/// but its lock and temps.
///
/// # Errors
///
/// The first failure; the rest is still tried.
pub(crate) fn retire(files: &[PathBuf]) -> io::Result<()> {
    let mut first = Ok(());
    let mut keep = |result: io::Result<()>| {
        if let Err(err) = result
            && err.kind() != io::ErrorKind::NotFound
            && first.is_ok()
        {
            first = Err(err);
        }
    };
    let mut dirs = BTreeSet::new();
    for file in files {
        keep(fs::remove_file(file));
        if let Some(dir) = file.parent() {
            dirs.insert(dir.to_path_buf());
        }
    }
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let empty = entries.filter_map(Result::ok).all(|entry| {
            let name = entry.file_name();
            name == LOCK || name.as_bytes().starts_with(b".")
        });
        if empty {
            keep(fs::remove_dir_all(&dir));
        }
    }
    first
}

/// A document open in the editor at a recovered path, as the restore job
/// starts.
#[derive(Debug, Clone)]
pub(crate) struct OpenDoc {
    pub(crate) id: DocumentId,
    pub(crate) version: u64,
    pub(crate) text: Rope,
}

/// One restored document: its base, and one step per recovered copy.
#[derive(Debug)]
pub(crate) struct Item {
    pub(crate) path: Option<PathBuf>,
    pub(crate) base: FileText,
    pub(crate) stamp: Option<Stamp>,
    pub(crate) open: Option<(DocumentId, u64)>,
    pub(crate) encoding: Encoding,
    pub(crate) steps: Vec<Step>,
    pub(crate) files: Vec<PathBuf>,
    pub(crate) notes: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct Step {
    pub(crate) changes: ChangeSet,
    pub(crate) text: Rope,
}

#[derive(Debug, Default)]
pub(crate) struct Restored {
    pub(crate) items: Vec<Item>,
    /// How many documents equal their file now, and their files.
    pub(crate) saved: usize,
    pub(crate) saved_files: Vec<PathBuf>,
    pub(crate) failures: Vec<String>,
}

/// Recovered copies of one document with their texts.
type Group = (Option<PathBuf>, Vec<(Recovered, Rope)>);

/// Runs on a worker: reads the recovered texts, groups them by path in
/// `written-ms` order and diffs each against the one before, the first
/// against the file at the path now or the document open there.
#[cfg(test)]
pub(crate) fn restore(found: Vec<Recovered>, open: &BTreeMap<PathBuf, OpenDoc>) -> Restored {
    restore_in(&Backend::Local, found, open)
}

/// As `restore`, the files read from `backend`.
pub(crate) fn restore_in(
    backend: &Backend,
    found: Vec<Recovered>,
    open: &BTreeMap<PathBuf, OpenDoc>,
) -> Restored {
    let mut restored = Restored::default();
    let mut groups: Vec<Group> = Vec::new();
    for recovered in found {
        let text = match read_text(&recovered.file) {
            Ok((_, text)) => text,
            Err(err) => {
                warn!(
                    "cannot read recovery file {}: {err}",
                    recovered.file.display()
                );
                restored
                    .failures
                    .push(format!("cannot restore {}: {err}", recovered.name()));
                continue;
            }
        };
        let path = recovered.header.path.clone();
        match groups
            .iter_mut()
            .find(|(other, _)| path.is_some() && *other == path)
        {
            Some((_, copies)) => copies.push((recovered, text)),
            None => groups.push((path, vec![(recovered, text)])),
        }
    }
    for (path, mut copies) in groups {
        copies.sort_by_key(|(recovered, _)| recovered.header.written_ms);
        let files: Vec<PathBuf> = copies.iter().map(|(r, _)| r.file.clone()).collect();
        let newest = copies.last().map_or(0, |(r, _)| r.header.written_ms);
        let encoding = copies
            .last()
            .map_or(Encoding::Utf8, |(r, _)| r.header.encoding);
        let mut notes = Vec::new();
        let (base, stamp, open_doc, known) =
            base(backend, path.as_deref(), open, encoding, &mut notes);
        if let Some(path) = path.as_deref()
            && changed_after(backend, path, newest)
        {
            notes.push(format!("{} changed on disk after the crash", name(path)));
        }
        if known && copies.last().is_some_and(|(_, text)| *text == base.text) {
            restored.saved += 1;
            restored.saved_files.extend(files);
            continue;
        }
        let mut previous = base.text.clone();
        let mut steps = Vec::new();
        for (_, text) in copies {
            let changes = file::diff(&previous, &text);
            if !changes.is_identity() {
                steps.push(Step {
                    changes,
                    text: text.clone(),
                });
            }
            previous = text;
        }
        restored.items.push(Item {
            path,
            base,
            stamp,
            open: open_doc,
            encoding,
            steps,
            files,
            notes,
        });
    }
    restored
}

/// The base text, its stamp, the open document and whether the base is
/// the real text at the path (not an empty stand-in).
fn base(
    backend: &Backend,
    path: Option<&Path>,
    open: &BTreeMap<PathBuf, OpenDoc>,
    encoding: Encoding,
    notes: &mut Vec<String>,
) -> (FileText, Option<Stamp>, Option<(DocumentId, u64)>, bool) {
    let empty = FileText {
        encoding,
        ..FileText::new(Rope::new())
    };
    let Some(path) = path else {
        return (empty, None, None, false);
    };
    if let Some(doc) = open.get(path) {
        let base = FileText::new(doc.text.clone());
        return (base, None, Some((doc.id, doc.version)), true);
    }
    match backend.read(path, crate::file::ReadAs::Text) {
        Ok(loaded) => match loaded.file.read_only {
            None => (loaded.file, Some(loaded.stamp), None, true),
            Some(why) => {
                notes.push(format!(
                    "{} is {} on disk, restored over empty text",
                    name(path),
                    why.reason()
                ));
                (empty, Some(loaded.stamp), None, false)
            }
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => (empty, None, None, true),
        Err(err) => {
            notes.push(format!(
                "cannot read {}: {err}, restored over empty text",
                name(path)
            ));
            (empty, None, None, false)
        }
    }
}

fn changed_after(backend: &Backend, path: &Path, written_ms: u64) -> bool {
    if let Some(remote) = backend.remote() {
        return remote
            .client
            .session()
            .and_then(|session| crate::remote::files::stat(&session, path))
            .ok()
            .and_then(|attrs| attrs.times)
            .is_some_and(|(_, mtime)| u64::from(mtime) * 1000 > written_ms);
    }
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|mtime| mtime.duration_since(UNIX_EPOCH).ok())
        .is_some_and(|mtime| u64::try_from(mtime.as_millis()).unwrap_or(u64::MAX) > written_ms)
}

/// Installs the panic hook. On the `ui` thread it first kills the
/// language servers' process groups and writes the snapshot's unwritten
/// documents; on any thread it then logs the panic
/// with a backtrace through `log` (stderr without one, or when its lock
/// is held), then runs the hook that was set before.
pub(crate) fn install_hook(
    shared: Option<Arc<Shared>>,
    log: Option<PanicLog>,
    ui: ThreadId,
    groups: Groups,
) {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let current = thread::current();
        if current.id() == ui {
            groups.try_kill_all();
        }
        let kept = match &shared {
            Some(shared) if current.id() == ui => Some(shared.write_unwritten(false)),
            _ => None,
        };
        let location = info
            .location()
            .map_or_else(|| "an unknown place".to_owned(), ToString::to_string);
        let message = info.payload_as_str().unwrap_or("Box<dyn Any>");
        let mut line = format!(
            "thread '{}' panicked at {location}: {message}",
            current.name().unwrap_or("<unnamed>")
        );
        match kept {
            Some(Ok(0)) | None => {}
            Some(Ok(n)) => {
                let _ = write!(line, "; {n} unsaved documents kept for recovery");
            }
            Some(Err(err)) => {
                let _ = write!(line, "; cannot write recovery files: {err}");
            }
        }
        let _ = write!(line, "\n{}", Backtrace::force_capture());
        let logged = log
            .as_ref()
            .is_some_and(|log| log.error("querion::panic", &line));
        if !logged {
            let _ = io::stderr().write_all(format!("{line}\n").as_bytes());
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests;

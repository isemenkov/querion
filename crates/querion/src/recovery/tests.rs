use std::env;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, ExitStatus, Stdio};

use proptest::prelude::*;
use querion_editor::{Invocation, Mode, Place, ReadOnly};

use super::*;
use crate::log_file::{FileLogger, MAX_BYTES};
use crate::test_dir::TestDir;

const CHILD: &str = "QUERION_RECOVERY_TEST_CHILD";
const CHILD_STATE: &str = "QUERION_RECOVERY_TEST_STATE";
const CHILD_LIMIT: Duration = Duration::from_secs(60);

fn header(path: Option<&str>, encoding: Encoding) -> Header {
    Header {
        path: path.map(PathBuf::from),
        target: None,
        encoding,
        written_ms: 1_700_000_000_123,
    }
}

fn round_trip(header: &Header, text: &str) -> io::Result<(Header, String)> {
    let mut bytes = header.encode();
    bytes.extend_from_slice(text.as_bytes());
    let mut reader = BufReader::new(bytes.as_slice());
    let back = Header::read(&mut reader)?;
    let mut rest = String::new();
    reader.read_to_string(&mut rest)?;
    Ok((back, rest))
}

fn parse(bytes: &[u8]) -> io::Result<Header> {
    Header::read(&mut BufReader::new(bytes))
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).map_or(0, |meta| meta.permissions().mode() & 0o777)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).map_or_default(|entries| {
        entries
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    });
    names.sort();
    names
}

/// A session with a name of its own: several start in one millisecond.
fn fresh(root: &Path) -> Arc<Shared> {
    fresh_on(root, None)
}

/// As `fresh`, for the documents of a remote Querion on `target`.
fn fresh_on(root: &Path, target: Option<&str>) -> Arc<Shared> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    Arc::new(Shared {
        root: root.to_path_buf(),
        name: format!("{}-{}{n:04}", now_ms(), process::id()),
        target: target.map(str::to_owned),
        session: Mutex::new(Session::default()),
        snapshot: Mutex::new(Vec::new()),
    })
}

fn ok<T>(result: io::Result<T>) -> T {
    result.unwrap_or_else(|err| panic!("{err}"))
}

impl Shared {
    /// As a crash leaves it: the dir stays, the lock is released.
    fn die(&self) {
        self.locked().dir = None;
    }

    fn session_dir(&self) -> PathBuf {
        self.root.join(&self.name)
    }
}

/// A shared session under its own temp dir.
struct Setup {
    dir: TestDir,
    shared: Arc<Shared>,
    recovery: Recovery,
    editor: Editor,
}

impl Setup {
    fn new() -> Self {
        let dir = TestDir::new("recovery");
        let shared = fresh(&dir.path().join("recovery"));
        let recovery = Recovery::new(Some(Arc::clone(&shared)));
        Self {
            dir,
            shared,
            recovery,
            editor: Editor::with_builtin_commands(),
        }
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        ok(fs::write(&path, text));
        path
    }

    fn open(&mut self, name: &str, text: &str) -> DocumentId {
        let path = self.file(name, text);
        self.editor
            .open_file(path, FileText::new(Rope::from_str(text)), Place::Focused)
    }

    fn type_text(&mut self, text: &str) {
        self.editor.set_mode(Mode::Insert);
        assert_eq!(self.editor.insert_text(text, Instant::now()), Ok(true));
        self.editor.set_mode(Mode::Normal);
    }

    fn sync(&mut self, now: Instant) {
        self.recovery.sync(&self.editor, now, true);
    }

    /// Runs the writer now, as the deadline would.
    fn write(&mut self) {
        let job = self
            .recovery
            .start()
            .unwrap_or_else(|| panic!("no writer job"));
        let done = job.run();
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        self.recovery.finish(done);
        self.recovery.sync(&self.editor, Instant::now(), false);
    }

    fn files(&self) -> Vec<String> {
        names(&self.shared.session_dir())
    }
}

fn recovered_text(file: &Path) -> String {
    ok(read_text(file)).1.to_string()
}

#[test]
fn headers_round_trip() {
    for header in [
        header(Some("/home/u/a b.txt"), Encoding::Utf8),
        header(Some("/tmp/é%中\n\t"), Encoding::Utf8Bom),
        header(Some("-"), Encoding::Utf8),
        header(None, Encoding::Utf8Bom),
    ] {
        let back = round_trip(&header, "text\nmore");
        assert_eq!(ok(back), (header, "text\nmore".to_owned()));
    }
    let raw = Header {
        path: Some(PathBuf::from(OsString::from_vec(b"/a/\xFF\x00%".to_vec()))),
        ..header(None, Encoding::Utf8)
    };
    let encoded = String::from_utf8(raw.encode()).unwrap_or_default();
    assert!(encoded.contains("path /a/%FF%00%25\n"), "{encoded}");
    assert_eq!(ok(round_trip(&raw, "")), (raw, String::new()));
}

#[test]
fn the_header_reads_as_written() {
    let text = String::from_utf8(header(None, Encoding::Utf8).encode()).unwrap_or_default();
    assert_eq!(
        text,
        "querion-recovery 1\npath -\nencoding UTF-8\nwritten-ms 1700000000123\n\n"
    );
}

#[test]
fn a_remote_header_names_its_target_in_version_2() {
    let remote = Header {
        target: Some("ssh://me@box:22".to_owned()),
        ..header(Some("/srv/a"), Encoding::Utf8)
    };
    let text = String::from_utf8(remote.encode()).unwrap_or_default();
    assert_eq!(
        text,
        "querion-recovery 2\npath /srv/a\ntarget ssh://me@box:22\nencoding UTF-8\nwritten-ms 1700000000123\n\n"
    );
    let back = round_trip(&remote, "text").map(|(header, _)| header);
    assert_eq!(back.ok(), Some(remote));
    let unknown = parse(b"querion-recovery 3\npath /a\nencoding UTF-8\nwritten-ms 1\n\n");
    assert_eq!(
        unknown.map_err(|err| err.to_string()),
        Err("unknown recovery file version".to_owned())
    );
    let local_target =
        parse(b"querion-recovery 2\npath /a\ntarget /x\nencoding UTF-8\nwritten-ms 1\n\n");
    assert!(local_target.is_err());
}

#[test]
fn bad_headers_are_rejected() {
    for bad in [
        &b""[..],
        b"querion-recovery 1\npath /a\nencoding UTF-8\nwritten-ms 1\n",
        b"querion-recovery 2\npath /a\nencoding UTF-8\nwritten-ms 1\n\n",
        b"querion-recovery 1\npath /a%G0\nencoding UTF-8\nwritten-ms 1\n\n",
        b"querion-recovery 1\npath /a%2\nencoding UTF-8\nwritten-ms 1\n\n",
        b"querion-recovery 1\npath \nencoding UTF-8\nwritten-ms 1\n\n",
        b"querion-recovery 1\npath /a\nencoding Latin-1\nwritten-ms 1\n\n",
        b"querion-recovery 1\npath /a\nencoding UTF-8\nwritten-ms -1\n\n",
        b"querion-recovery 1\npath /a\nencoding UTF-8\nwritten-ms 1\nx\n",
        b"querion-recovery 1\nencoding UTF-8\npath /a\nwritten-ms 1\n\n",
        b"querion-recovery 1",
    ] {
        let err = parse(bad).err().map(|err| err.kind());
        assert_eq!(
            err,
            Some(io::ErrorKind::InvalidData),
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
    let mut long = b"querion-recovery 1\npath /".to_vec();
    long.extend(vec![b'a'; usize::try_from(MAX_HEADER).unwrap_or(0)]);
    long.extend_from_slice(b"\nencoding UTF-8\nwritten-ms 1\n\n");
    assert!(parse(&long).is_err());
}

proptest! {
    #[test]
    fn any_path_and_text_round_trip(
        path in prop::collection::vec(1u8..=255, 1..64),
        text in "\\PC*",
        bom in any::<bool>(),
        written_ms in any::<u64>(),
    ) {
        let header = Header {
            path: Some(PathBuf::from(OsString::from_vec(path))),
            target: None,
            encoding: if bom { Encoding::Utf8Bom } else { Encoding::Utf8 },
            written_ms,
        };
        let back = round_trip(&header, &text).map_err(|err| TestCaseError::fail(err.to_string()))?;
        prop_assert_eq!(back, (header, text));
    }
}

#[test]
fn a_write_makes_the_locked_session_dir_and_a_private_file() {
    let mut s = Setup::new();
    let id = s.open("a.txt", "disk");
    s.type_text("x");
    s.sync(Instant::now());
    s.write();
    let dir = s.shared.session_dir();
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(s.shared.root()), 0o700);
    assert_eq!(s.files(), [file_name(id), LOCK.to_owned()]);
    let file = dir.join(file_name(id));
    assert_eq!(mode(&file), 0o600);
    let (header, text) = ok(read_text(&file));
    assert_eq!(header.path, Some(s.dir.path().join("a.txt")));
    assert_eq!(header.encoding, Encoding::Utf8);
    assert_eq!(text, "xdisk");
    let lock = ok(File::open(dir.join(LOCK)));
    assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
    assert_eq!(names(s.shared.root()), [s.shared.name().to_owned()]);
}

#[test]
fn a_rewrite_replaces_the_file_and_leaves_no_temp() {
    let mut s = Setup::new();
    let id = s.open("a.txt", "disk");
    s.type_text("x");
    s.sync(Instant::now());
    s.write();
    s.type_text("y");
    s.sync(Instant::now());
    s.write();
    let file = s.shared.session_dir().join(file_name(id));
    assert_eq!(recovered_text(&file), "xydisk");
    assert_eq!(s.files().len(), 2);
}

#[test]
fn a_bom_document_is_written_without_the_bom() {
    let mut s = Setup::new();
    let path = s.file("bom.txt", "a");
    let file = FileText {
        encoding: Encoding::Utf8Bom,
        ..FileText::new(Rope::from_str("a"))
    };
    let id = s.editor.open_file(path, file, Place::Focused);
    s.type_text("b");
    s.sync(Instant::now());
    s.write();
    let bytes = ok(fs::read(s.shared.session_dir().join(file_name(id))));
    assert!(bytes.ends_with(b"\n\nba"));
    let (header, _) = ok(read_text(&s.shared.session_dir().join(file_name(id))));
    assert_eq!(header.encoding, Encoding::Utf8Bom);
}

#[test]
fn a_failed_write_leaves_no_temp_and_says_so_once() {
    let mut s = Setup::new();
    s.open("a.txt", "disk");
    s.type_text("x");
    s.sync(Instant::now());
    s.write();
    let dir = s.shared.session_dir();
    ok(fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)));
    s.type_text("y");
    s.sync(Instant::now());
    let job = s.recovery.start().unwrap_or_else(|| panic!("no job"));
    let done = job.run();
    ok(fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)));
    if done.failed.is_empty() {
        return;
    }
    let message = s.recovery.finish(done);
    assert!(
        message
            .as_deref()
            .is_some_and(|m| m.starts_with("cannot write recovery files: ")),
        "{message:?}"
    );
    assert_eq!(s.files().len(), 2);
    assert!(s.recovery.finish(job.failed("again")).is_none());
}

#[test]
fn sync_follows_modified_documents() {
    let mut s = Setup::new();
    let a = s.open("a.txt", "a");
    s.type_text("1");
    let b = s.open("b.txt", "b");
    s.type_text("2");
    let c = s.open("c.txt", "c");
    s.type_text("3");
    s.open("d.txt", "d");
    s.sync(Instant::now());
    let ids: Vec<DocumentId> = s.recovery.entries.iter().map(|entry| entry.id).collect();
    assert_eq!(ids, [a, b, c]);
    let shared: Vec<DocumentId> = s
        .shared
        .snapshot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(shared, ids);
    s.write();
    assert_eq!(s.files().len(), 4);

    let revision = s
        .editor
        .document(a)
        .map_or_else(|err| panic!("{err}"), |doc| doc.history().current());
    assert_eq!(s.editor.mark_saved(a, revision), Ok(()));
    assert_eq!(s.editor.close_document(b), Ok(()));
    assert_eq!(s.editor.show_document(c), Ok(()));
    let undone = s.editor.run("undo", Invocation::new(Instant::now()));
    assert_eq!(undone, Ok(()));
    s.sync(Instant::now());
    assert!(s.recovery.entries.is_empty());
    let job = s.recovery.start().unwrap_or_else(|| panic!("no job"));
    assert!(job.write.is_empty());
    assert_eq!(job.remove, [a, b, c]);
    s.recovery.finish(job.run());
    assert_eq!(s.files(), ["lock"]);
}

#[test]
fn the_writer_gets_only_unwritten_versions() {
    let mut s = Setup::new();
    s.open("a.txt", "a");
    s.type_text("1");
    let b = s.open("b.txt", "b");
    s.type_text("2");
    s.sync(Instant::now());
    s.write();
    s.type_text("3");
    s.sync(Instant::now());
    let job = s.recovery.start().unwrap_or_else(|| panic!("no job"));
    let ids: Vec<(DocumentId, u64)> = job.write.iter().map(|e| (e.id, e.version)).collect();
    assert_eq!(ids, [(b, 2)]);
    assert_eq!(job.remove, []);
    assert!(s.recovery.start().is_none());
}

#[test]
fn the_snapshot_skips_read_only_documents() {
    let mut s = Setup::new();
    let file = FileText {
        read_only: Some(ReadOnly::Binary),
        ..FileText::new(Rope::from_str("a\0"))
    };
    let id = s
        .editor
        .open_file(s.dir.path().join("bin"), file, Place::Focused);
    s.editor.mark_unsaved(id).ok();
    s.sync(Instant::now());
    assert!(s.recovery.entries.is_empty());
    assert_eq!(s.recovery.deadline(), None);
}

#[test]
fn due_follows_pause_cap_and_urgency() {
    let t = Instant::now();
    let s = |n: u64| t + Duration::from_secs(n);
    assert_eq!(due(Some(t), None, false, false), None);
    assert_eq!(due(Some(t), Some(t), false, false), Some(s(4)));
    assert_eq!(due(Some(s(10)), Some(t), false, false), Some(s(14)));
    assert_eq!(due(Some(s(59)), Some(t), false, false), Some(s(60)));
    assert_eq!(due(Some(s(100)), Some(t), false, false), Some(s(60)));
    assert_eq!(due(None, Some(s(2)), false, false), Some(s(6)));
    assert_eq!(due(Some(t), Some(s(2)), false, false), Some(s(6)));
    assert_eq!(due(Some(s(30)), Some(t), false, true), Some(t));
    assert_eq!(due(Some(t), Some(t), true, false), None);
    assert_eq!(due(Some(t), Some(t), true, true), None);
}

#[test]
fn the_deadline_follows_input() {
    let mut s = Setup::new();
    let t = Instant::now();
    s.open("a.txt", "a");
    s.sync(t);
    assert_eq!(s.recovery.deadline(), None);
    s.type_text("x");
    s.sync(t);
    assert_eq!(s.recovery.deadline(), Some(t + PAUSE));
    for n in 1..20 {
        s.type_text("x");
        s.sync(t + Duration::from_secs(3 * n));
    }
    assert_eq!(s.recovery.deadline(), Some(t + CAP));
    let job = s.recovery.start().unwrap_or_else(|| panic!("no job"));
    s.type_text("y");
    s.sync(t + CAP);
    assert_eq!(s.recovery.deadline(), None);
    s.recovery.finish(job.run());
    s.recovery.sync(&s.editor, t + CAP, false);
    assert_eq!(s.recovery.deadline(), Some(t + CAP + PAUSE));
    s.write();
    assert_eq!(s.recovery.deadline(), None);
}

#[test]
fn a_full_disk_waits_for_the_next_change() {
    let mut s = Setup::new();
    let t = Instant::now();
    let a = s.open("a.txt", "a");
    s.type_text("x");
    s.sync(t);
    let job = s.recovery.start().unwrap_or_else(|| panic!("no job"));
    let version = job.write[0].version;
    let full = WriteDone {
        failed: vec![(a, version, io::Error::from(io::ErrorKind::StorageFull))],
        ..WriteDone::default()
    };
    assert!(s.recovery.finish(full).is_some());
    s.sync(t + PAUSE);
    assert_eq!(s.recovery.deadline(), None);
    s.type_text("y");
    s.sync(t + CAP);
    assert_eq!(s.recovery.deadline(), Some(t + CAP + PAUSE));
}

#[test]
fn another_failure_retries_after_input_only() {
    let mut s = Setup::new();
    let t = Instant::now();
    s.open("a.txt", "a");
    s.type_text("x");
    s.sync(t);
    let job = s.recovery.start().unwrap_or_else(|| panic!("no job"));
    s.recovery.finish(job.failed("broken"));
    s.recovery.sync(&s.editor, t + PAUSE, false);
    assert_eq!(s.recovery.deadline(), None);
    s.sync(t + CAP);
    assert_eq!(s.recovery.deadline(), Some(t + CAP + PAUSE));
}

#[test]
fn an_inert_recovery_never_wakes() {
    let mut editor = Editor::with_builtin_commands();
    let mut recovery = Recovery::new(None);
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.insert_text("x", Instant::now()), Ok(true));
    recovery.sync(&editor, Instant::now(), true);
    recovery.restored(vec![PathBuf::from("/x")], Instant::now());
    assert_eq!(recovery.deadline(), None);
    assert!(recovery.start().is_none());
}

/// A dead session holding `texts` as written by `Shared`, oldest first.
fn dead_session(root: &Path, texts: &[(Option<&Path>, &str)]) -> Arc<Shared> {
    dead_session_on(root, None, texts)
}

fn dead_session_on(
    root: &Path,
    target: Option<&str>,
    texts: &[(Option<&Path>, &str)],
) -> Arc<Shared> {
    let shared = fresh_on(root, target);
    let mut editor = Editor::with_builtin_commands();
    for (path, text) in texts {
        let id = match path {
            Some(path) => editor.open_file(
                path.to_path_buf(),
                FileText::new(Rope::new()),
                Place::Focused,
            ),
            None => editor.open_document(Rope::new(), None),
        };
        let entry = Entry {
            id,
            path: path.map(Path::to_path_buf),
            encoding: Encoding::Utf8,
            version: 1,
            text: Rope::from_str(text),
            written: false,
        };
        ok(shared.write(&entry, true));
        thread::sleep(Duration::from_millis(2));
    }
    shared.die();
    shared
}

#[test]
fn scan_lists_dead_sessions_only() {
    let s = Setup::new();
    let root = s.shared.root().to_path_buf();
    let path = s.file("a.txt", "disk");
    let dead = dead_session(&root, &[(Some(&path), "one"), (None, "two")]);
    let live = fresh(&root);
    let entry = Entry {
        id: s.editor.focused_view().document(),
        path: None,
        encoding: Encoding::Utf8,
        version: 1,
        text: Rope::from_str("live"),
        written: false,
    };
    ok(live.write(&entry, true));
    ok(fs::create_dir_all(root.join(".123-4.new")));
    ok(fs::write(root.join(".123-4.new").join("0.txt"), b"x"));
    let found = scan(&root, s.shared.name());
    let files: Vec<&Path> = found.iter().map(|r| r.file.as_path()).collect();
    assert_eq!(found.len(), 2, "{files:?}");
    assert!(found.iter().all(|r| r.file.starts_with(dead.session_dir())));
    assert_eq!(found[0].header.path, Some(path));
    assert_eq!(found[0].name(), "a.txt");
    assert_eq!(found[1].name(), "[scratch]");
    assert!(found[0].header.written_ms <= found[1].header.written_ms);
    assert_eq!(scan(&root, live.name()).len(), 2);
    let own = scan(&root, dead.name());
    assert!(own.is_empty(), "{own:?}");
    assert!(root.join(".123-4.new").exists());
}

#[test]
fn scan_offers_each_querion_only_the_documents_of_its_target() {
    let s = Setup::new();
    let root = s.shared.root().to_path_buf();
    let path = Path::new("/srv/a.txt");
    let remote = dead_session_on(&root, Some("ssh://box"), &[(Some(path), "remote")]);
    let local = dead_session(&root, &[(Some(path), "local")]);
    let texts = |target: Option<&str>| -> Vec<String> {
        scan_on(&root, s.shared.name(), target)
            .iter()
            .map(|found| recovered_text(&found.file))
            .collect()
    };
    assert_eq!(texts(None), ["local"]);
    assert_eq!(texts(Some("ssh://box")), ["remote"]);
    assert_eq!(texts(Some("ssh://other")), Vec::<String>::new());
    assert!(remote.session_dir().exists());
    assert!(local.session_dir().exists());
}

#[test]
fn scan_removes_empty_dead_dirs_and_leaves_bad_files() {
    let s = Setup::new();
    let root = s.shared.root().to_path_buf();
    let empty = dead_session(&root, &[]);
    ok(create_private_dir(&empty.session_dir()));
    ok(fs::write(empty.session_dir().join(LOCK), b""));
    let bad = dead_session(&root, &[(None, "ok")]);
    ok(fs::write(bad.session_dir().join("99.txt"), b"not a header"));
    let found = scan(&root, s.shared.name());
    assert!(!empty.session_dir().exists());
    assert_eq!(found.len(), 1);
    assert!(bad.session_dir().join("99.txt").exists());
    ok(retire(&[found[0].file.clone()]));
    assert!(bad.session_dir().join("99.txt").exists());
    assert_eq!(names(&bad.session_dir()), ["99.txt", "lock"]);
}

#[test]
fn a_missing_root_scans_empty() {
    let dir = TestDir::new("recovery");
    assert_eq!(scan(&dir.path().join("none"), "x"), []);
}

#[test]
fn discard_removes_the_files_and_the_dir() {
    let s = Setup::new();
    let root = s.shared.root().to_path_buf();
    let dead = dead_session(&root, &[(None, "a"), (None, "b")]);
    let found = scan(&root, s.shared.name());
    assert_eq!(found.len(), 2);
    let files: Vec<PathBuf> = found.into_iter().map(|r| r.file).collect();
    ok(retire(&files));
    assert!(!dead.session_dir().exists());
}

fn restore_one(s: &Setup, path: &Path, recovered: &str) -> Restored {
    dead_session(s.shared.root(), &[(Some(path), recovered)]);
    let found = scan(s.shared.root(), s.shared.name());
    restore(found, &BTreeMap::new())
}

#[test]
fn restore_diffs_against_the_file() {
    let s = Setup::new();
    let path = s.file("a.txt", "one two");
    ok(File::options()
        .write(true)
        .open(&path)
        .and_then(|f| f.set_modified(UNIX_EPOCH + Duration::from_secs(1))));
    let restored = restore_one(&s, &path, "one 2");
    assert_eq!(restored.saved, 0);
    let [item] = restored.items.as_slice() else {
        panic!("{restored:?}");
    };
    assert_eq!(item.base.text, "one two");
    assert!(item.stamp.is_some());
    assert!(item.notes.is_empty(), "{:?}", item.notes);
    assert_eq!(item.steps.len(), 1);
    let mut text = item.base.text.clone();
    ok(item.steps[0]
        .changes
        .apply(&mut text)
        .map_err(|e| io::Error::other(e.to_string())));
    assert_eq!(text, "one 2");
    assert_eq!(item.files.len(), 1);
}

#[test]
fn restore_without_the_file_starts_empty() {
    let s = Setup::new();
    let path = s.dir.path().join("gone.txt");
    let restored = restore_one(&s, &path, "text");
    let [item] = restored.items.as_slice() else {
        panic!("{restored:?}");
    };
    assert_eq!(item.base.text, "");
    assert_eq!(item.stamp, None);
    assert_eq!(item.notes, Vec::<String>::new());
}

#[test]
fn restore_of_text_equal_to_the_file_is_already_saved() {
    let s = Setup::new();
    let path = s.file("a.txt", "same");
    let restored = restore_one(&s, &path, "same");
    assert!(restored.items.is_empty());
    assert_eq!(restored.saved, 1);
    assert_eq!(restored.saved_files.len(), 1);
}

#[test]
fn restore_says_when_the_file_changed_after_the_crash() {
    let s = Setup::new();
    let path = s.file("a.txt", "old");
    dead_session(s.shared.root(), &[(Some(&path), "recovered")]);
    thread::sleep(Duration::from_millis(5));
    ok(fs::write(&path, "newer"));
    let found = scan(s.shared.root(), s.shared.name());
    let restored = restore(found, &BTreeMap::new());
    let [item] = restored.items.as_slice() else {
        panic!("{restored:?}");
    };
    assert_eq!(item.notes, ["a.txt changed on disk after the crash"]);
    assert_eq!(item.base.text, "newer");
}

#[test]
fn restore_over_a_read_only_file_uses_an_empty_base() {
    let s = Setup::new();
    let path = s.dir.path().join("bin");
    ok(fs::write(&path, b"a\0b"));
    ok(File::options()
        .write(true)
        .open(&path)
        .and_then(|f| f.set_modified(UNIX_EPOCH + Duration::from_secs(1))));
    let restored = restore_one(&s, &path, "text");
    let [item] = restored.items.as_slice() else {
        panic!("{restored:?}");
    };
    assert_eq!(item.base.text, "");
    assert!(item.stamp.is_some());
    assert_eq!(
        item.notes,
        ["bin is binary on disk, restored over empty text"]
    );
}

#[test]
fn copies_of_one_path_restore_oldest_first() {
    let s = Setup::new();
    let path = s.file("a.txt", "disk");
    ok(File::options()
        .write(true)
        .open(&path)
        .and_then(|f| f.set_modified(UNIX_EPOCH + Duration::from_secs(1))));
    dead_session(s.shared.root(), &[(Some(&path), "older")]);
    thread::sleep(Duration::from_millis(5));
    dead_session(s.shared.root(), &[(Some(&path), "newer")]);
    let found = scan(s.shared.root(), s.shared.name());
    assert_eq!(found.len(), 2);
    let restored = restore(found, &BTreeMap::new());
    let [item] = restored.items.as_slice() else {
        panic!("{restored:?}");
    };
    let texts: Vec<String> = item
        .steps
        .iter()
        .map(|step| step.text.to_string())
        .collect();
    assert_eq!(texts, ["older", "newer"]);
    assert_eq!(item.files.len(), 2);
    let mut editor = Editor::with_builtin_commands();
    for step in &item.steps {
        ok(editor
            .restore(
                item.path.clone(),
                item.base.clone(),
                &step.changes,
                item.encoding,
            )
            .map_err(|e| io::Error::other(e.to_string())));
    }
    assert_eq!(editor.focused_document().text(), "newer");
}

#[test]
fn restore_onto_an_open_document_uses_its_text() {
    let mut s = Setup::new();
    let path = s.file("a.txt", "disk");
    let id = s.open("a.txt", "disk");
    s.type_text("edited ");
    dead_session(s.shared.root(), &[(Some(&path), "recovered")]);
    let found = scan(s.shared.root(), s.shared.name());
    let doc = s
        .editor
        .document(id)
        .cloned()
        .unwrap_or_else(|err| panic!("{err}"));
    let open = BTreeMap::from([(
        path,
        OpenDoc {
            id,
            version: doc.version(),
            text: doc.text().clone(),
        },
    )]);
    let restored = restore(found, &open);
    let [item] = restored.items.as_slice() else {
        panic!("{restored:?}");
    };
    assert_eq!(item.base.text, "edited disk");
    assert_eq!(item.open, Some((id, doc.version())));
}

#[test]
fn an_unreadable_copy_is_not_restored() {
    let s = Setup::new();
    let path = s.file("a.txt", "disk");
    dead_session(s.shared.root(), &[(Some(&path), "x")]);
    let found = scan(s.shared.root(), s.shared.name());
    let mut bytes = ok(fs::read(&found[0].file));
    bytes.push(0xFF);
    ok(fs::write(&found[0].file, bytes));
    let restored = restore(found.clone(), &BTreeMap::new());
    assert!(restored.items.is_empty());
    assert_eq!(restored.failures.len(), 1);
    assert!(found[0].file.exists());
}

#[test]
fn old_sessions_go_only_after_the_restored_write() {
    let mut s = Setup::new();
    let path = s.file("a.txt", "disk");
    let dead = dead_session(s.shared.root(), &[(Some(&path), "recovered")]);
    let found = scan(s.shared.root(), s.shared.name());
    let restored = restore(found, &BTreeMap::new());
    let Some(item) = restored.items.into_iter().next() else {
        panic!("nothing restored");
    };
    let id = ok(s
        .editor
        .restore(
            item.path.clone(),
            item.base.clone(),
            &item.steps[0].changes,
            item.encoding,
        )
        .map_err(|e| io::Error::other(e.to_string())));
    let now = Instant::now();
    s.recovery.restored(item.files, now);
    s.recovery.sync(&s.editor, now, false);
    assert_eq!(s.recovery.deadline(), Some(now));
    let job = s.recovery.start().unwrap_or_else(|| panic!("no job"));
    assert!(dead.session_dir().exists());
    let done = job.run();
    assert!(done.retired);
    s.recovery.finish(done);
    assert!(!dead.session_dir().exists());
    let own = s.shared.session_dir().join(file_name(id));
    assert_eq!(recovered_text(&own), "recovered");
    assert_eq!(s.recovery.retire, Vec::<PathBuf>::new());
}

#[test]
fn quit_removes_the_session_and_stops_writes() {
    let mut s = Setup::new();
    s.open("a.txt", "a");
    s.type_text("x");
    s.sync(Instant::now());
    s.write();
    assert!(s.shared.session_dir().exists());
    s.shared.quit();
    assert!(!s.shared.session_dir().exists());
    s.type_text("y");
    s.sync(Instant::now());
    let job = s.recovery.start().unwrap_or_else(|| panic!("no job"));
    assert!(!job.run().failed.is_empty());
    assert!(!s.shared.session_dir().exists());
}

#[test]
fn keep_writes_what_is_unwritten_and_keeps_the_files() {
    let mut s = Setup::new();
    let a = s.open("a.txt", "a");
    s.type_text("x");
    s.sync(Instant::now());
    s.write();
    s.type_text("y");
    let b = s.open("b.txt", "b");
    s.type_text("z");
    s.sync(Instant::now());
    assert_eq!(ok(s.shared.keep()), 2);
    assert_eq!(
        recovered_text(&s.shared.session_dir().join(file_name(a))),
        "xya"
    );
    assert_eq!(
        recovered_text(&s.shared.session_dir().join(file_name(b))),
        "zb"
    );
    s.shared.die();
    assert_eq!(scan(s.shared.root(), "other").len(), 2);
}

#[test]
fn keep_without_modified_documents_keeps_nothing() {
    let s = Setup::new();
    assert_eq!(ok(s.shared.keep()), 0);
    assert!(!s.shared.session_dir().exists());
}

fn child(mode: &str, name: &str) -> (TestDir, ExitStatus) {
    let dir = TestDir::new(name);
    let exe = ok(env::current_exe());
    let mut child = ok(Command::new(exe)
        .args(["--exact", "recovery::tests::panic_child", "--nocapture"])
        .env(CHILD, mode)
        .env(CHILD_STATE, dir.path())
        .env("RUST_BACKTRACE", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn());
    let until = Instant::now() + CHILD_LIMIT;
    loop {
        if let Some(status) = ok(child.try_wait()) {
            return (dir, status);
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the {mode} child hung");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn child_log(dir: &TestDir) -> String {
    fs::read_to_string(dir.path().join("querion.log")).unwrap_or_default()
}

fn child_files(dir: &TestDir) -> Vec<String> {
    let root = dir.path().join("recovery");
    let Some(session) = names(&root).into_iter().next() else {
        return Vec::new();
    };
    names(&root.join(session))
        .into_iter()
        .filter(|name| name.ends_with(SUFFIX))
        .collect()
}

/// Run by the tests below as a child process; does nothing otherwise.
#[test]
fn panic_child() {
    let (Some(mode), Some(state)) = (env::var_os(CHILD), env::var_os(CHILD_STATE)) else {
        return;
    };
    let state = PathBuf::from(state);
    let logger = ok(FileLogger::open(state.join("querion.log"), MAX_BYTES));
    let shared = Shared::new(state.join("recovery"));
    let mut editor = Editor::with_builtin_commands();
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.insert_text("unsaved text", Instant::now()), Ok(true));
    let mut recovery = Recovery::new(Some(Arc::clone(&shared)));
    recovery.sync(&editor, Instant::now(), true);
    install_hook(
        Some(shared),
        Some(logger.panic_log()),
        thread::current().id(),
        crate::lsp::Groups::default(),
    );
    match mode.to_str() {
        Some("main") => panic!("child main boom"),
        Some("thread") => {
            let joined = thread::Builder::new()
                .name("child-worker".to_owned())
                .spawn(|| panic!("child thread boom"))
                .map(thread::JoinHandle::join);
            assert!(matches!(joined, Ok(Err(_))));
        }
        Some("held") => logger.panic_log().hold(|| panic!("child held boom")),
        _ => {}
    }
}

#[test]
fn a_ui_thread_panic_writes_the_files_and_logs_a_backtrace() {
    let (dir, status) = child("main", "hook-main");
    assert!(!status.success());
    assert_eq!(child_files(&dir).len(), 1);
    let root = dir.path().join("recovery");
    let found = scan(&root, "none");
    assert_eq!(found.len(), 1);
    assert_eq!(recovered_text(&found[0].file), "unsaved text");
    let log = child_log(&dir);
    assert!(log.contains(" ERROR "), "{log}");
    assert!(log.contains("querion::panic: thread '"), "{log}");
    assert!(log.contains("panicked at "), "{log}");
    assert!(
        log.contains("child main boom; 1 unsaved documents kept for recovery"),
        "{log}"
    );
    assert!(log.lines().count() > 2, "no backtrace: {log}");
}

#[test]
fn a_worker_panic_is_logged_without_files() {
    let (dir, status) = child("thread", "hook-thread");
    assert!(status.success());
    assert_eq!(child_files(&dir), Vec::<String>::new());
    let log = child_log(&dir);
    assert!(log.contains("thread 'child-worker' panicked at "), "{log}");
    assert!(log.contains("child thread boom"), "{log}");
}

#[test]
fn a_panic_holding_the_log_lock_still_writes_and_exits() {
    let (dir, status) = child("held", "hook-held");
    assert!(!status.success());
    assert_eq!(child_files(&dir).len(), 1);
    assert!(!child_log(&dir).contains("child held boom"));
}

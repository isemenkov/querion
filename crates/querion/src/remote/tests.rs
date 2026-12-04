use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use querion_core::Rope;
use querion_editor::{Answer, Editor, Encoding, Place, ReadOnly, Request};
use querion_remote::Target;

use super::client::{Asker, Client, SILENCE, Spawn, State};
use super::{Backend, Remote};
use crate::activity::tests::Recorder;
use crate::disk::{self, Disk};
use crate::file::{ReadAs, SaveError, Stamp};
use crate::lsp::Groups;
use crate::test_dir::TestDir;
use crate::walk::{Listed, Walk};

const SFTP_SERVERS: [&str; 4] = [
    "/usr/lib/openssh/sftp-server",
    "/usr/libexec/openssh/sftp-server",
    "/usr/libexec/sftp-server",
    "/usr/lib/ssh/sftp-server",
];

fn sftp_server() -> PathBuf {
    SFTP_SERVERS
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("no sftp-server in {SFTP_SERVERS:?}"))
}

fn ok<T>(result: io::Result<T>) -> T {
    result.unwrap_or_else(|err| panic!("{err}"))
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        ok(fs::create_dir_all(parent));
    }
    ok(fs::write(path, bytes));
}

fn mode(path: &Path) -> u32 {
    ok(fs::metadata(path)).permissions().mode() & 0o7777
}

fn chmod(path: &Path, mode: u32) {
    ok(fs::set_permissions(path, fs::Permissions::from_mode(mode)));
}

/// Names in `dir` starting with `.`, where save temps would be left.
fn temps(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = ok(fs::read_dir(dir))
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.contains(".querion-"))
        .collect();
    names.sort();
    names
}

/// A client whose "ssh" is a plain `sftp-server` started in `dir`, and
/// the states it reported.
struct Server {
    client: Arc<Client>,
    states: Arc<Mutex<Vec<State>>>,
    groups: Groups,
    recorder: Recorder,
}

impl Server {
    fn new(dir: &Path, extra: &[&str]) -> Self {
        let mut args = vec!["-d".into(), dir.as_os_str().to_owned()];
        args.extend(extra.iter().map(Into::into));
        Self::spawn(
            Spawn {
                program: sftp_server().into_os_string(),
                args,
            },
            None,
        )
    }

    fn spawn(spawn: Spawn, asker: Option<Asker>) -> Self {
        let states = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&states);
        let groups = Groups::default();
        let (loader, recorder) = Recorder::new();
        let client = Client::new(
            "box".to_owned(),
            spawn,
            asker,
            groups.clone(),
            Arc::new(move |state| {
                if let Ok(mut states) = seen.lock() {
                    states.push(state);
                }
            }),
            loader,
        );
        Self {
            client,
            states,
            groups,
            recorder,
        }
    }

    fn backend(&self) -> Backend {
        let target = Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
        Backend::Remote(Remote {
            target,
            client: Arc::clone(&self.client),
        })
    }

    fn states(&self) -> Vec<State> {
        self.states.lock().map_or_default(|states| states.clone())
    }
}

fn text_of(backend: &Backend, path: &Path) -> String {
    ok(backend.read(path, ReadAs::Text)).file.text.to_string()
}

fn save(
    backend: &Backend,
    path: &Path,
    text: &str,
    expected: Option<Stamp>,
) -> Result<Stamp, SaveError> {
    backend.save(path, &Rope::from(text), Encoding::Utf8, expected, false)
}

fn stamp(backend: &Backend, path: &Path) -> Option<Stamp> {
    let mut stamps = backend.stamps(&[path.to_path_buf()]);
    ok(stamps.pop().unwrap_or_else(|| panic!("no stamp")))
}

#[test]
fn reads_decode_as_local_files_do() {
    let dir = TestDir::new("remote-read");
    let server = Server::new(dir.path(), &[]);
    let backend = server.backend();
    write(&dir.path().join("bom"), b"\xef\xbb\xbfhi\r\n");
    write(&dir.path().join("bin"), b"a\0b");
    write(&dir.path().join("bad"), b"a\xffb");
    let big = (0..200_000).fold(String::new(), |mut big, n| {
        big.push_str(&n.to_string());
        big.push('\n');
        big
    });
    write(&dir.path().join("big"), big.as_bytes());

    let bom = ok(backend.read(&dir.path().join("bom"), ReadAs::Text)).file;
    assert_eq!(bom.encoding, Encoding::Utf8Bom);
    assert_eq!(bom.text.to_string(), "hi\r\n");
    let bin = ok(backend.read(&dir.path().join("bin"), ReadAs::Text)).file;
    assert_eq!(bin.read_only, Some(ReadOnly::Binary));
    let bad = ok(backend.read(&dir.path().join("bad"), ReadAs::Text)).file;
    assert_eq!(bad.read_only, Some(ReadOnly::InvalidUtf8));
    assert_eq!(text_of(&backend, &dir.path().join("big")), big);
    let hex = ok(backend.read(&dir.path().join("bin"), ReadAs::Hex)).file;
    assert_eq!(hex.read_only, Some(ReadOnly::Hex));
    let opened = ok(backend.read(&dir.path().join("bin"), ReadAs::BinaryAsHex)).file;
    assert_eq!(opened.read_only, Some(ReadOnly::Hex));
    assert_eq!(opened.text, querion_editor::hex::dump(b"a\0b"));

    let missing = backend.read(&dir.path().join("none"), ReadAs::Text);
    assert_eq!(
        missing.map(drop).map_err(|err| err.kind()),
        Err(io::ErrorKind::NotFound)
    );
    let not_file = backend.read(dir.path(), ReadAs::Text);
    assert_eq!(
        not_file.map(drop).map_err(|err| err.to_string()),
        Err("not a regular file".to_owned())
    );
}

#[test]
fn a_new_file_is_created_with_the_servers_umask() {
    let dir = TestDir::new("remote-new");
    let server = Server::new(dir.path(), &["-u", "022"]);
    let backend = server.backend();
    let path = dir.path().join("new.txt");
    let saved = save(&backend, &path, "fresh\n", None).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(ok(fs::read_to_string(&path)), "fresh\n");
    assert_eq!(mode(&path), 0o644);
    assert_eq!(stamp(&backend, &path), Some(saved));
    assert_eq!(temps(dir.path()), Vec::<String>::new());
}

#[test]
fn an_existing_file_keeps_its_mode_and_a_symlink_its_target() {
    let dir = TestDir::new("remote-save");
    let server = Server::new(dir.path(), &[]);
    let backend = server.backend();
    let real = dir.path().join("real.txt");
    write(&real, b"old\n");
    chmod(&real, 0o640);
    let link = dir.path().join("link.txt");
    ok(symlink(&real, &link));
    let before = stamp(&backend, &link);

    let saved = save(&backend, &link, "new text\n", before);
    assert!(saved.is_ok(), "{saved:?}");
    assert_eq!(ok(fs::read_to_string(&real)), "new text\n");
    assert_eq!(mode(&real), 0o640);
    assert!(ok(fs::symlink_metadata(&link)).file_type().is_symlink());
    assert_eq!(temps(dir.path()), Vec::<String>::new());
}

#[test]
fn a_file_changed_on_disk_is_not_saved() {
    let dir = TestDir::new("remote-changed");
    let server = Server::new(dir.path(), &[]);
    let backend = server.backend();
    let path = dir.path().join("a.txt");
    write(&path, b"one\n");
    let read = ok(backend.read(&path, ReadAs::Text)).stamp;
    write(&path, b"someone else\n");

    let saved = save(&backend, &path, "mine\n", Some(read));
    assert!(matches!(saved, Err(SaveError::Changed)), "{saved:?}");
    assert_eq!(ok(fs::read_to_string(&path)), "someone else\n");
    let forced = backend.save(
        &path,
        &Rope::from("mine\n"),
        Encoding::Utf8,
        Some(read),
        true,
    );
    assert!(forced.is_ok(), "{forced:?}");
    assert_eq!(ok(fs::read_to_string(&path)), "mine\n");
}

#[test]
fn without_posix_rename_the_file_is_written_in_place() {
    let dir = TestDir::new("remote-in-place");
    let server = Server::new(dir.path(), &["-P", "posix-rename"]);
    let backend = server.backend();
    let path = dir.path().join("a.txt");
    write(&path, b"one\n");
    let ino = std::os::unix::fs::MetadataExt::ino(&ok(fs::metadata(&path)));
    let before = stamp(&backend, &path);

    let saved = save(&backend, &path, "two\n", before);
    assert!(saved.is_ok(), "{saved:?}");
    assert_eq!(ok(fs::read_to_string(&path)), "two\n");
    assert_eq!(
        std::os::unix::fs::MetadataExt::ino(&ok(fs::metadata(&path))),
        ino
    );
    assert_eq!(temps(dir.path()), Vec::<String>::new());
}

#[test]
fn a_directory_refusing_the_temp_gets_the_file_written_in_place() {
    let dir = TestDir::new("remote-locked");
    let locked = dir.path().join("locked");
    let path = locked.join("a.txt");
    write(&path, b"one\n");
    chmod(&locked, 0o555);
    let server = Server::new(dir.path(), &[]);
    let backend = server.backend();
    let before = stamp(&backend, &path);

    let saved = save(&backend, &path, "two\n", before);
    chmod(&locked, 0o755);
    assert!(saved.is_ok(), "{saved:?}");
    assert_eq!(ok(fs::read_to_string(&path)), "two\n");
    assert_eq!(temps(&locked), Vec::<String>::new());
}

#[test]
fn the_focus_check_reloads_a_file_changed_remotely() {
    let dir = TestDir::new("remote-check");
    let server = Server::new(dir.path(), &[]);
    let backend = server.backend();
    let path = dir.path().join("a.txt");
    write(&path, b"one\n");
    let mut editor = Editor::with_builtin_commands();
    let mut disk = Disk::default();
    let opened = disk.opened(
        &mut editor,
        path.clone(),
        Place::Focused,
        backend.read(&path, ReadAs::Text),
    );
    assert!(opened);
    write(&path, b"changed remotely\n");

    let results = disk::check_in(&backend, disk.checks(&editor));
    disk.checked(&mut editor, results);
    assert_eq!(
        editor.focused_document().text().to_string(),
        "changed remotely\n"
    );
    assert_eq!(stamp(&backend, &dir.path().join("gone")), None);
}

/// The walk of an editor's file picker on `root`.
fn walk_of(root: &Path) -> Walk {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(root.to_path_buf(), root.to_path_buf());
    let ran = editor.run(
        "file_picker",
        querion_editor::Invocation::new(Instant::now()),
    );
    assert_eq!(ran, Ok(()));
    let walk = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::ListFiles { picker, root } => Some(Walk::new(picker, root)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no ListFiles"));
    Walk {
        global: false,
        ..walk
    }
}

/// The labels of the walk of `root` locally and over `backend`, sorted.
fn walks(
    backend: &Backend,
    root: &Path,
    cap: usize,
    batch: usize,
) -> (Vec<String>, Vec<String>, Vec<usize>) {
    let walk = Walk {
        cap,
        batch,
        ..walk_of(root)
    };
    let collect = |backend: &Backend, sizes: &mut Vec<usize>| {
        let mut labels = Vec::new();
        let last = backend.walk(&walk, &AtomicBool::new(false), |listed| {
            if let Listed::Batch { labels: got, .. } = listed {
                sizes.push(got.len());
                labels.extend(got);
            }
        });
        let Listed::Done { labels: got, .. } = last else {
            panic!("{last:?}");
        };
        labels.extend(got);
        labels.sort();
        labels
    };
    let local = collect(&Backend::Local, &mut Vec::new());
    let mut sizes = Vec::new();
    let remote = collect(backend, &mut sizes);
    (local, remote, sizes)
}

#[test]
fn the_walk_follows_the_local_rules() {
    let dir = TestDir::new("remote-walk");
    let root = dir.path();
    ok(fs::create_dir_all(root.join(".git/info")));
    write(&root.join(".git/info/exclude"), b"excluded.txt\n");
    write(&root.join(".gitignore"), b"*.log\nbuild/\n");
    write(&root.join("src/.ignore"), b"secret.rs\n");
    for name in [
        "a.txt",
        "x.log",
        "excluded.txt",
        "build/out.txt",
        "src/main.rs",
        "src/secret.rs",
        "src/deep/b.rs",
        ".hidden/c.txt",
        ".dot",
    ] {
        write(&root.join(name), b"x");
    }
    ok(symlink(root.join("src"), root.join("linked-dir")));
    ok(symlink(root.join("a.txt"), root.join("linked-file")));
    let server = Server::new(root, &[]);
    let backend = server.backend();

    let (local, remote, sizes) = walks(&backend, root, 1000, 2);
    assert_eq!(
        remote,
        ["a.txt", "linked-file", "src/deep/b.rs", "src/main.rs"]
    );
    assert_eq!(remote, local);
    assert!(sizes.iter().all(|&size| size <= 2), "{sizes:?}");

    let (_, capped, _) = walks(&backend, root, 2, 100);
    assert_eq!(capped.len(), 2);
}

#[test]
fn a_stopped_walk_ends_with_no_labels() {
    let dir = TestDir::new("remote-stop");
    write(&dir.path().join("a.txt"), b"x");
    let server = Server::new(dir.path(), &[]);
    let walk = walk_of(dir.path());
    let last = server.backend().walk(&walk, &AtomicBool::new(true), |_| {});
    assert!(
        matches!(&last, Listed::Done { labels, capped: false, .. } if labels.is_empty()),
        "{last:?}"
    );
}

#[test]
fn the_target_is_placed_at_its_project_root() {
    let dir = TestDir::new("remote-place");
    let root = dir.path().join("repo");
    ok(fs::create_dir_all(root.join(".git")));
    write(&root.join("sub/deep/a.rs"), b"x");
    let server = Server::new(dir.path(), &[]);
    let place = |path: &str| {
        let target = Target::parse(format!("ssh://box{path}").as_bytes())
            .unwrap_or_else(|err| panic!("{err}"));
        let remote = Remote {
            target,
            client: Arc::clone(&server.client),
        };
        ok(Backend::place(&remote))
    };
    let real = ok(fs::canonicalize(&root));

    let in_dir = place(&format!("{}/sub/deep", root.display()));
    assert_eq!(in_dir.dir, real.join("sub/deep"));
    assert_eq!(in_dir.root, real);
    assert_eq!(in_dir.file, None);
    let file = place(&format!("{}/sub/deep/a.rs", root.display()));
    assert_eq!(file.dir, real.join("sub/deep"));
    assert_eq!(file.file, Some(real.join("sub/deep/a.rs")));
    let new = place("/~/repo/new.txt");
    assert_eq!(new.root, real);
    assert_eq!(
        new.file.map(|file| file.ends_with("repo/new.txt")),
        Some(true)
    );
}

#[test]
fn a_remote_querion_records_its_project_root_but_not_the_home() {
    let dir = TestDir::new("remote-record");
    let root = dir.path().join("repo");
    ok(fs::create_dir_all(root.join(".git")));
    write(&root.join("sub/a.rs"), b"x");
    write(&dir.path().join("notes.txt"), b"x");
    let server = Server::new(dir.path(), &[]);
    let home = ok(server.client.session()).home.clone();
    let place = |path: &str| {
        let target = Target::parse(format!("ssh://box{path}").as_bytes())
            .unwrap_or_else(|err| panic!("{err}"));
        let remote = Remote {
            target,
            client: Arc::clone(&server.client),
        };
        ok(Backend::place(&remote))
    };
    let in_repo = place("/~/repo/sub/a.rs");
    let file = in_repo.file.clone().unwrap_or_else(|| panic!("no file"));
    assert_eq!(
        crate::project::under_root(&file, &in_repo.root, Some(&home)),
        Some(in_repo.root.clone())
    );
    let at_home = place("/~");
    assert_eq!(at_home.root, home);
    assert_eq!(
        crate::project::under_root(&home.join("notes.txt"), &at_home.root, Some(&home)),
        None
    );
}

#[test]
fn listings_mark_symlinked_directories() {
    let dir = TestDir::new("remote-list");
    write(&dir.path().join("d/f"), b"x");
    write(&dir.path().join("f"), b"x");
    ok(symlink(dir.path().join("d"), dir.path().join("l")));
    let server = Server::new(dir.path(), &[]);
    let mut items = ok(server.backend().read_dir(dir.path()));
    items.sort_by(|a, b| a.name.cmp(&b.name));
    let kinds: Vec<(String, bool, bool)> = items
        .into_iter()
        .map(|item| {
            (
                item.name.to_string_lossy().into_owned(),
                item.is_dir,
                item.is_symlink,
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("d".to_owned(), true, false),
            ("f".to_owned(), false, false),
            ("l".to_owned(), true, true),
        ]
    );
}

#[test]
fn a_lost_connection_fails_requests_and_the_next_one_reconnects() {
    let dir = TestDir::new("remote-loss");
    write(&dir.path().join("a.txt"), b"one\n");
    let server = Server::new(dir.path(), &[]);
    let backend = server.backend();
    let session = ok(server.client.session());
    server.client.drop_connection();

    let failed = super::files::stat(&session, &dir.path().join("a.txt"));
    assert_eq!(
        failed.map(drop).map_err(|err| err.to_string()),
        Err("connection to box lost".to_owned())
    );
    assert_eq!(text_of(&backend, &dir.path().join("a.txt")), "one\n");
    let states = server.states();
    assert_eq!(states.first(), Some(&State::Connecting));
    assert!(
        states.contains(&State::Lost("connection to box lost".to_owned())),
        "{states:?}"
    );
    assert_eq!(states.last(), Some(&State::Connected));
}

#[test]
fn a_host_that_does_not_answer_is_told_until_a_packet_comes() {
    let dir = TestDir::new("remote-silent");
    write(&dir.path().join("a"), b"text");
    let server = Server::new(dir.path(), &[]);
    let backend = server.backend();
    let path = dir.path().join("a");
    let later = || Instant::now() + SILENCE;
    assert_eq!(server.client.silent_since(later()), None, "not connected");
    assert_eq!(text_of(&backend, &path), "text");
    assert_eq!(server.client.silent_since(later()), None, "nothing is out");

    let signal = |signal| {
        let pid = server.groups.pids()[0];
        let pid = rustix::process::Pid::from_raw(pid).unwrap_or_else(|| panic!("no pid"));
        rustix::process::kill_process_group(pid, signal).unwrap_or_else(|err| panic!("{err}"));
    };
    signal(rustix::process::Signal::STOP);
    let read = {
        let backend = backend.clone();
        let path = path.clone();
        thread::spawn(move || text_of(&backend, &path))
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let since = loop {
        if let Some(since) = server.client.silent_since(later()) {
            break since;
        }
        assert!(Instant::now() < deadline, "never silent");
        thread::sleep(Duration::from_millis(5));
    };
    assert!(since <= Instant::now());
    assert_eq!(
        server.client.silent_since(since + SILENCE.mul_f32(0.9)),
        None,
        "not yet"
    );
    signal(rustix::process::Signal::CONT);
    assert_eq!(read.join().ok().as_deref(), Some("text"));
    assert_eq!(server.client.silent_since(later()), None);
}

#[test]
fn connecting_shows_until_connected_or_failed() {
    let dir = TestDir::new("remote-shown");
    let server = Server::new(dir.path(), &[]);
    assert!(server.client.session().is_ok());
    assert_eq!(server.recorder.said(), ["connecting to box"]);
    assert_eq!(server.recorder.running(), Vec::<String>::new());
    let failing = Server::spawn(
        Spawn {
            program: "/bin/false".into(),
            args: Vec::new(),
        },
        None,
    );
    assert!(failing.client.session().is_err());
    assert_eq!(failing.recorder.said(), ["connecting to box"]);
    assert_eq!(failing.recorder.running(), Vec::<String>::new());
}

#[test]
fn a_failed_connect_waits_for_a_reconnect() {
    let server = Server::spawn(
        Spawn {
            program: "querion-no-such-ssh".into(),
            args: Vec::new(),
        },
        None,
    );
    let first = server
        .client
        .session()
        .map(drop)
        .map_err(|err| err.to_string());
    assert_eq!(first, Err("querion-no-such-ssh not found".to_owned()));
    let again = server.client.session().map(drop).map_err(|err| err.kind());
    assert_eq!(again, Err(io::ErrorKind::NotConnected));
    assert_eq!(server.states().len(), 2);
    assert!(server.client.allow_retry());
    assert!(server.client.session().is_err());
    assert_eq!(server.states().len(), 4);
}

/// A fake ssh that asks `$SSH_ASKPASS` for a password and serves SFTP
/// only for `secret`, and a stand-in for Querion's helper mode.
fn askpass_scripts(dir: &Path) -> (PathBuf, PathBuf) {
    let helper = dir.join("askpass");
    write(
        &helper,
        br#"#!/usr/bin/env python3
import os, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(os.environ["QUERION_ASKPASS"])
s.sendall(sys.argv[1].encode())
s.shutdown(socket.SHUT_WR)
reply = b""
while chunk := s.recv(4096):
    reply += chunk
if reply[:1] != b"\x01":
    sys.exit(1)
sys.stdout.write(reply[1:].decode() + "\n")
"#,
    );
    chmod(&helper, 0o755);
    let ssh = dir.join("ssh");
    let script = format!(
        "#!/bin/sh\n\
         [ \"$SSH_ASKPASS_REQUIRE\" = force ] || exit 3\n\
         answer=$(\"$SSH_ASKPASS\" \"me@box's password: \") || {{ echo 'Permission denied (password).' >&2; exit 255; }}\n\
         [ \"$answer\" = secret ] || {{ echo 'Permission denied (password).' >&2; exit 255; }}\n\
         exec {} -d {}\n",
        sftp_server().display(),
        dir.display()
    );
    write(&ssh, script.as_bytes());
    chmod(&ssh, 0o755);
    (ssh, helper)
}

fn asking(dir: &Path, answer: Option<&'static str>) -> (Server, mpsc::Receiver<String>) {
    let (ssh, helper) = askpass_scripts(dir);
    let sockets = dir.join("sockets");
    ok(fs::create_dir_all(&sockets));
    chmod(&sockets, 0o700);
    let (prompted, prompts) = mpsc::channel();
    let asker = Asker {
        program: helper,
        sockets,
        uid: rustix::process::getuid(),
        ask: Arc::new(move |prompt| {
            prompted.send(prompt).ok();
            let (reply, receiver) = mpsc::channel();
            reply
                .send(answer.map(|answer| Answer::new(answer.to_owned())))
                .ok();
            receiver
        }),
    };
    let server = Server::spawn(
        Spawn {
            program: ssh.into_os_string(),
            args: Vec::new(),
        },
        Some(asker),
    );
    (server, prompts)
}

#[test]
fn ssh_asks_through_the_askpass_socket() {
    let dir = TestDir::new("remote-askpass");
    write(&dir.path().join("a.txt"), b"one\n");
    let (server, prompts) = asking(dir.path(), Some("secret"));
    assert_eq!(
        text_of(&server.backend(), &dir.path().join("a.txt")),
        "one\n"
    );
    assert_eq!(
        prompts.try_recv().ok(),
        Some("me@box's password: ".to_owned())
    );
    assert_eq!(ok(fs::read_dir(dir.path().join("sockets"))).count(), 0);
}

#[test]
fn a_wrong_or_refused_answer_fails_with_sshs_last_line() {
    for answer in [Some("wrong"), None] {
        let dir = TestDir::new("remote-refused");
        let (server, prompts) = asking(dir.path(), answer);
        let failed = server
            .client
            .session()
            .map(drop)
            .map_err(|err| err.to_string());
        assert_eq!(
            failed,
            Err("cannot connect to box: Permission denied (password).".to_owned())
        );
        assert!(prompts.try_recv().is_ok());
    }
}

#[test]
fn a_remote_querion_refuses_requests_that_would_touch_local_files() {
    let mut editor = Editor::with_builtin_commands();
    editor.set_remote(Some(
        &Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}")),
    ));
    for (command, message) in [
        ("global_search", "project search is not available over ssh"),
        ("format", "formatting is not available over ssh"),
        ("git_continue", "git is not available over ssh"),
    ] {
        let ran = editor.run(command, querion_editor::Invocation::new(Instant::now()));
        assert_eq!(ran, Ok(()));
        assert_eq!(editor.message(), Some(message));
    }
    let requests = editor.take_requests();
    assert!(requests.is_empty(), "{requests:?}");
}

#[test]
fn explorer_listings_match_the_local_ones() {
    let dir = TestDir::new("remote-explorer");
    let root = dir.path();
    ok(fs::create_dir_all(root.join(".git/info")));
    write(&root.join(".git/info/exclude"), b"excluded\n");
    write(&root.join(".gitignore"), b"*.log\n");
    for name in ["b.txt", "a.log", "excluded", "sub/x", ".hidden"] {
        write(&root.join(name), b"x");
    }
    ok(symlink(root.join("sub"), root.join("to-sub")));
    ok(symlink(root.join("nowhere"), root.join("dangling")));
    let server = Server::new(root, &[]);
    let backend = server.backend();
    for hidden in [false, true] {
        let local = ok(crate::list_dir::entries(root, hidden, false));
        let remote = ok(crate::list_dir::entries_in(
            &backend, root, root, hidden, false,
        ));
        assert_eq!(remote, local, "hidden {hidden}");
    }
    let names: Vec<String> = crate::list_dir::path_entries(&backend, root)
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert!(names.contains(&".hidden".to_owned()), "{names:?}");
    assert!(names.contains(&"a.log".to_owned()), "{names:?}");
}

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::thread;

use querion_config::Languages;
use querion_editor::{FileText, Place};

use super::*;
use crate::activity::tests::Recorder;
use crate::test_dir::TestDir;

mod messages;

const LIMIT: Duration = Duration::from_secs(10);

/// A `sh` script that answers `initialize`, then runs `rest`. `$1` is a
/// file each start appends a line to; `recv` reads one message into
/// `$body`.
const PRELUDE: &str = r#"#!/bin/sh
echo start >> "$1"
send() { printf 'Content-Length: %d\r\n\r\n%s' "${#1}" "$1"; }
recv() {
  len=0
  while IFS= read -r line; do
    line=$(printf '%s' "$line" | tr -d '\r')
    [ -z "$line" ] && break
    case "$line" in Content-Length:*) len=${line#Content-Length: } ;; esac
  done
  [ "$len" -gt 0 ] || return 1
  body=$(dd bs=1 count="$len" 2>/dev/null)
}
send '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"positionEncoding":"utf-16","textDocumentSync":2}}}'
"#;

struct Fixture {
    dir: TestDir,
    editor: Editor,
    workers: Workers<LspDone>,
    lsp: Lsp,
    /// The requests the language servers do not take, opens aside.
    others: Vec<Request>,
}

impl Fixture {
    /// An editor whose `rust` language runs the script `rest` follows
    /// the prelude with.
    fn new(name: &str, rest: &str) -> Self {
        let dir = TestDir::new(name);
        let script = dir.path().join("server.sh");
        fs::write(&script, format!("{PRELUDE}{rest}")).unwrap_or_else(|e| panic!("{e}"));
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|e| panic!("{e}"));
        Self::with_command(dir, &script.display().to_string())
    }

    fn with_command(dir: TestDir, command: &str) -> Self {
        let starts = dir.path().join("starts").display().to_string();
        Self::with_args(dir, command, &format!("{starts:?}"))
    }

    fn with_args(dir: TestDir, command: &str, args: &str) -> Self {
        Self::with_server(dir, command, args, "")
    }

    /// The real `rust-analyzer`, checking into `target/` of the test's
    /// directory: `CARGO_TARGET_DIR` names the workspace's, whose build
    /// lock other cargo runs hold.
    fn rust_analyzer(dir: TestDir) -> Self {
        Self::with_server(
            dir,
            "rust-analyzer",
            "",
            "[language.language-server.initialization-options]\ncargo = { targetDir = \"target\" }\n",
        )
    }

    fn with_server(dir: TestDir, command: &str, args: &str, options: &str) -> Self {
        let source = format!(
            "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\nroots = [\"Cargo.toml\"]\n[language.language-server]\ncommand = {command:?}\nargs = [{args}]\n{options}"
        );
        let user = Languages::parse(&source, Path::new("languages.toml"), &["rust"])
            .unwrap_or_else(|e| panic!("{e:?}"));
        let mut editor = Editor::with_builtin_commands();
        editor.set_languages(Languages::builtin().merged(&user));
        editor.set_directories(dir.path().to_path_buf(), dir.path().to_path_buf());
        let workers = Workers::new(2, Arc::new(|| {})).unwrap_or_else(|e| panic!("{e}"));
        Self {
            dir,
            editor,
            workers,
            lsp: Lsp::new(Groups::default()),
            others: Vec::new(),
        }
    }

    fn open(&mut self, name: &str, text: &str) -> DocumentId {
        let path = self.dir.path().join(name);
        let doc = self
            .editor
            .open_file(path, FileText::new(Rope::from_str(text)), Place::Focused);
        self.requests();
        doc
    }

    /// Opens are read at once, as the app reads them on a worker.
    fn requests(&mut self) {
        loop {
            let requests = self.editor.take_requests();
            if requests.is_empty() {
                return;
            }
            for request in requests {
                match request {
                    Request::Open { path, place } => {
                        match crate::file::read(&path, crate::file::ReadAs::Text) {
                            Ok(loaded) => {
                                self.editor.open_file(path, loaded.file, place);
                            }
                            Err(err) => {
                                self.editor.hidden_open_failed(&path, &err.to_string());
                            }
                        }
                    }
                    request @ (Request::Save { .. } | Request::Quit { .. }) => {
                        self.others.push(request);
                    }
                    Request::ResolveFileOps { op, ops } => {
                        self.editor
                            .file_ops_resolved(op, crate::file_op::resolve(ops));
                    }
                    Request::WillRenameFiles { op, files } => {
                        self.lsp
                            .will_rename(&mut self.editor, op, &files, Instant::now());
                    }
                    request @ Request::FileOp { .. } => self.others.push(request),
                    request => self.lsp.request(&mut self.editor, &self.workers, request),
                }
            }
        }
    }

    /// Takes results until `done` holds.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        self.until_within(LIMIT, what, done);
    }

    /// Takes results until `done` holds or `limit` passes; whether it
    /// holds.
    fn wait(&mut self, limit: Duration, done: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + limit;
        while !done(self) {
            if Instant::now() >= deadline {
                return false;
            }
            for result in self.workers.take() {
                self.lsp.finished(&mut self.editor, &self.workers, result);
            }
            self.requests();
            thread::sleep(Duration::from_millis(5));
        }
        true
    }

    /// Clears the message and runs `ask` until `done` holds, waiting
    /// up to 5 s for an answer each time: a real server answers
    /// nothing useful, or fails with `content modified`, until it has
    /// indexed the crate, which takes longer on slow machines.
    fn retry(&mut self, what: &str, done: impl Fn(&Self) -> bool, ask: impl Fn(&mut Self)) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !done(self) {
            assert!(Instant::now() < deadline, "no {what}");
            self.editor.set_message("");
            ask(self);
            self.wait(Duration::from_secs(5), |f| {
                done(f) || f.editor.message().is_some_and(|m| !m.is_empty())
            });
            if !done(self) {
                thread::sleep(Duration::from_millis(200));
            }
        }
    }

    fn until_within(&mut self, limit: Duration, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + limit;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            for result in self.workers.take() {
                self.lsp.finished(&mut self.editor, &self.workers, result);
            }
            self.requests();
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn starts(&self) -> usize {
        fs::read_to_string(self.dir.path().join("starts"))
            .map_or_default(|text| text.lines().count())
    }

    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    fn server(&self) -> &Server {
        self.lsp
            .servers
            .values()
            .next()
            .unwrap_or_else(|| panic!("no server"))
    }

    fn ready(&self) -> bool {
        self.lsp
            .servers
            .values()
            .any(|server| matches!(server.state, State::Running { ready: Some(_), .. }))
    }

    fn waiting(&self) -> bool {
        self.lsp
            .servers
            .values()
            .any(|server| matches!(server.state, State::Waiting { .. }))
    }

    fn stopped(&self) -> bool {
        self.lsp
            .servers
            .values()
            .all(|server| matches!(server.state, State::Stopped))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.lsp.shutdown();
        self.lsp.kill_all();
    }
}

/// Whether the process runs; a zombie does not.
fn alive(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z'))
    })
}

#[test]
fn documents_open_after_the_handshake_and_diagnostics_arrive() {
    let rest = r#"
uri=$(cat "$(dirname "$0")/uri")
while recv; do
  printf '%s\n' "$body" >> "$(dirname "$0")/received"
  case "$body" in
    *didOpen*) send '{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"'"$uri"'","version":1,"diagnostics":[{"range":{"start":{"line":1,"character":2},"end":{"line":1,"character":40}},"severity":2,"source":"fake","message":"wide"}]}}' ;;
  esac
done
"#;
    let mut fixture = Fixture::new("lsp-open", rest);
    let path = fixture.dir.path().join("a.rs");
    let uri = querion_lsp::uri_from_path(&path).unwrap_or_default();
    fs::write(fixture.dir.path().join("uri"), &uri).unwrap_or_else(|e| panic!("{e}"));
    let doc = fixture.open("a.rs", "fn a() {}\n😀b\n");
    fixture.until("diagnostics", |f| {
        f.editor
            .document(doc)
            .is_ok_and(|d| !d.diagnostics().is_empty())
    });
    let diagnostics = fixture
        .editor
        .document(doc)
        .map_or_default(|d| d.diagnostics().to_vec());
    assert_eq!(
        diagnostics,
        [Diagnostic {
            start: 11,
            end: 12,
            severity: Severity::Warning,
            message: "wide".to_owned(),
            source: Some("fake".to_owned()),
            code: None,
            docs: None,
            server: 0,
        }]
    );
    fixture.until("didOpen", |f| f.file("received").contains("didOpen"));
    let received = fixture.file("received");
    assert!(received.contains(r#""method":"initialized""#), "{received}");
    assert!(
        received.contains(&format!(r#""uri":"{uri}""#)),
        "{received}"
    );
    assert!(
        received.contains(r#""text":"fn a() {}\n😀b\n""#),
        "{received}"
    );
    let pid = fixture.lsp.groups.pids()[0];
    assert_eq!(
        Pid::from_raw(pid).and_then(|pid| rustix::process::getpgid(Some(pid)).ok()),
        Pid::from_raw(pid)
    );
    let view = fixture.editor.focused();
    let tx = querion_core::Transaction::new(
        querion_core::ChangeSet::from_edits(13, [querion_core::Edit::insert(10, "x")])
            .unwrap_or_else(|e| panic!("{e}")),
    );
    fixture
        .editor
        .apply(view, &tx, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    fixture.until("didChange", |f| f.file("received").contains("didChange"));
    let received = fixture.file("received");
    assert!(
        received.contains(r#""contentChanges":[{"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":0}},"text":"x"}]"#),
        "{received}"
    );
    assert!(received.contains(r#""version":2"#), "{received}");
}

#[test]
fn a_crash_restarts_after_the_backoff_and_gives_up_at_the_limit() {
    let mut fixture = Fixture::new("lsp-crash", "exit 3\n");
    let doc = fixture.open("a.rs", "fn a() {}\n");
    for crash in 1..=BACKOFF.len() {
        fixture.until("a crash", Fixture::waiting);
        assert_eq!(fixture.starts(), crash);
        let due = fixture
            .lsp
            .deadline()
            .unwrap_or_else(|| panic!("no deadline"));
        let delay = due.saturating_duration_since(Instant::now());
        assert!(delay <= BACKOFF[crash - 1], "{delay:?} after crash {crash}");
        fixture.lsp.tick(
            &mut fixture.editor,
            &fixture.workers,
            due.checked_sub(Duration::from_millis(1)).unwrap_or(due),
        );
        assert!(fixture.waiting(), "started before its time");
        fixture.lsp.tick(&mut fixture.editor, &fixture.workers, due);
        assert!(!fixture.waiting());
    }
    fixture.until("the last crash", Fixture::stopped);
    assert_eq!(fixture.starts(), BACKOFF.len() + 1);
    assert_eq!(fixture.lsp.deadline(), None);
    assert_eq!(
        fixture.editor.message(),
        Some("server.sh stopped after 5 crashes")
    );
    fixture
        .editor
        .run_typed("lsp-restart", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    assert!(fixture.server().crashes.is_empty());
    fixture.until("a start after the restart", |f| {
        f.starts() == BACKOFF.len() + 2
    });
    fixture.until("its crash", Fixture::waiting);
    assert!(fixture.editor.document(doc).is_ok());
}

#[test]
fn a_broken_pipe_to_a_server_that_exited_reads_as_its_exit() {
    use std::os::unix::process::ExitStatusExt;
    let exited = || Some(Ok(ExitStatus::from_raw(3 << 8)));
    let broken = io::Error::from(io::ErrorKind::BrokenPipe);
    let other = io::Error::from(io::ErrorKind::PermissionDenied);
    assert_eq!(crash_reason(Some(&broken), exited()), "exit status: 3");
    assert_eq!(
        crash_reason(Some(&broken), None),
        format!("cannot write to the server: {broken}; did not exit")
    );
    assert_eq!(
        crash_reason(Some(&other), exited()),
        format!("cannot write to the server: {other}; exit status: 3")
    );
    assert_eq!(crash_reason(None, exited()), "exit status: 3");
    assert_eq!(crash_reason(None, None), "did not exit");
}

#[test]
fn a_missing_command_says_so_and_stays_stopped() {
    let dir = TestDir::new("lsp-missing");
    let command = dir.path().join("no-such-server").display().to_string();
    let mut fixture = Fixture::with_command(dir, &command);
    fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the missing command", |f| f.editor.message().is_some());
    assert_eq!(
        fixture.editor.message().map(str::to_owned),
        Some(format!("{command} not found"))
    );
    assert!(fixture.stopped());
    assert!(fixture.server().told_missing);
    assert_eq!(fixture.lsp.deadline(), None);
}

#[test]
fn shutdown_ends_the_server_and_kill_takes_its_children() {
    let rest = r#"
sleep 1000 &
echo $! > "$(dirname "$0")/child"
while recv; do
  case "$body" in
    *'"method":"shutdown"'*) send '{"jsonrpc":"2.0","id":2,"result":null}' ;;
    *'"method":"exit"'*) exit 0 ;;
  esac
done
"#;
    let mut fixture = Fixture::new("lsp-quit", rest);
    fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the handshake", Fixture::ready);
    fixture.until("the child", |f| !f.file("child").trim().is_empty());
    let child: i32 = fixture.file("child").trim().parse().unwrap_or_default();
    let server = fixture.lsp.groups.pids()[0];
    assert!(alive(child) && alive(server));
    let started = Instant::now();
    fixture.lsp.shutdown();
    fixture.until("the clean exit", |f| !f.lsp.running());
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    let deadline = Instant::now() + LIMIT;
    while alive(child) || alive(server) {
        assert!(Instant::now() < deadline, "the group outlived its server");
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fixture.lsp.groups.pids(), Vec::<i32>::new());
}

#[test]
fn kill_all_ends_a_server_that_ignores_shutdown() {
    let rest = "sleep 1000 &\necho $! > \"$(dirname \"$0\")/child\"\nexec sleep 1000\n";
    let mut fixture = Fixture::new("lsp-kill", rest);
    fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the child", |f| !f.file("child").trim().is_empty());
    let child: i32 = fixture.file("child").trim().parse().unwrap_or_default();
    let server = fixture.lsp.groups.pids()[0];
    fixture.lsp.groups.try_kill_all();
    let deadline = Instant::now() + LIMIT;
    while alive(child) || alive(server) {
        assert!(Instant::now() < deadline, "still running");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn roots_are_the_highest_marker_below_the_repository() {
    let dir = TestDir::new("lsp-root");
    let root = dir.path();
    let markers = ["Cargo.toml".to_owned()];
    for sub in ["repo/.git", "repo/crates/a/src", "loose/src"] {
        fs::create_dir_all(root.join(sub)).unwrap_or_else(|e| panic!("{e}"));
    }
    for file in ["Cargo.toml", "repo/Cargo.toml", "repo/crates/a/Cargo.toml"] {
        fs::write(root.join(file), "").unwrap_or_else(|e| panic!("{e}"));
    }
    assert_eq!(
        find_root(&root.join("repo/crates/a/src/lib.rs"), &markers),
        root.join("repo")
    );
    assert_eq!(
        find_root(&root.join("loose/src/main.rs"), &markers),
        root.to_path_buf()
    );
    assert_eq!(
        find_root(&root.join("loose/src/main.rs"), &[]),
        root.join("loose/src")
    );
}

#[test]
fn marker_roots_find_a_nested_app_and_none_without_a_marker() {
    let dir = TestDir::new("lsp-marker-root");
    let root = dir.path();
    let markers = ["jsconfig.json".to_owned()];
    for sub in ["repo/.git", "repo/app/src", "repo/lib"] {
        fs::create_dir_all(root.join(sub)).unwrap_or_else(|e| panic!("{e}"));
    }
    for file in [
        "jsconfig.json",
        "repo/package.json",
        "repo/app/jsconfig.json",
    ] {
        fs::write(root.join(file), "").unwrap_or_else(|e| panic!("{e}"));
    }
    let app = root.join("repo/app/src/a.js");
    assert_eq!(
        find_marker_root(&app, &markers),
        Some(root.join("repo/app"))
    );
    assert_eq!(
        find_root(&app, &["package.json".to_owned()]),
        root.join("repo")
    );
    assert_eq!(
        find_marker_root(&root.join("repo/lib/b.js"), &markers),
        None
    );
    assert_eq!(find_marker_root(&app, &[]), None);
}

#[test]
fn lsp_positions_become_chars_clamped_to_the_text() {
    let rope = Rope::from_str("a😀b\r\nxyz");
    let text = rope.slice(..);
    let at = |line, character, encoding| char_at(text, Position::new(line, character), encoding);
    assert_eq!(at(0, 3, Encoding::Utf16), 2);
    assert_eq!(at(0, 2, Encoding::Utf16), 1);
    assert_eq!(at(0, 5, Encoding::Utf8), 2);
    assert_eq!(at(0, 3, Encoding::Utf8), 1);
    assert_eq!(at(0, 2, Encoding::Utf32), 2);
    assert_eq!(at(0, 99, Encoding::Utf16), 3);
    assert_eq!(at(0, 99, Encoding::Utf8), 3);
    assert_eq!(at(0, 99, Encoding::Utf32), 3);
    assert_eq!(at(1, 1, Encoding::Utf16), 6);
    assert_eq!(at(7, 0, Encoding::Utf16), 8);
    let item = querion_lsp::Diagnostic {
        range: querion_lsp::Range {
            start: Position::new(1, 0),
            end: Position::new(1, 2),
        },
        severity: None,
        code: Some(querion_lsp::Code::Number(7)),
        href: Some("https://x/7".to_owned()),
        source: None,
        message: "m".to_owned(),
    };
    let converted = diagnostic(text, &item, Encoding::Utf16);
    assert_eq!(
        (
            converted.start,
            converted.end,
            converted.severity,
            converted.code,
            converted.docs
        ),
        (
            5,
            7,
            Severity::Error,
            Some("7".to_owned()),
            Some("https://x/7".to_owned())
        )
    );
    for (severity, expected) in [
        (querion_lsp::Severity::Information, Severity::Info),
        (querion_lsp::Severity::Other(9), Severity::Info),
        (querion_lsp::Severity::Hint, Severity::Hint),
    ] {
        let item = querion_lsp::Diagnostic {
            severity: Some(severity),
            ..item.clone()
        };
        assert_eq!(diagnostic(text, &item, Encoding::Utf16).severity, expected);
    }
}

#[test]
fn editor_changes_become_lsp_ranges() {
    let change = TextChange {
        start: querion_core::position::LineCol::new(1, 2),
        end: querion_core::position::LineCol::new(3, usize::MAX),
        text: "x".to_owned(),
    };
    assert_eq!(
        lsp_change(change),
        querion_lsp::TextChange {
            range: Some(querion_lsp::Range {
                start: Position::new(1, 2),
                end: Position::new(3, u32::MAX),
            }),
            text: "x".to_owned(),
        }
    );
}

/// Needs `rust-analyzer` and `rust-src` in the toolchain, as the dev
/// image has. The error comes from `cargo check` too, which
/// rust-analyzer runs again only on save, so the fix is saved.
#[test]
fn rust_analyzer_reports_and_clears_a_type_error() {
    let dir = TestDir::new("lsp-ra");
    fs::create_dir_all(dir.path().join("src")).unwrap_or_else(|e| panic!("{e}"));
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let text = "fn main() {\n    let _x: u32 = \"a\";\n}\n";
    fs::write(dir.path().join("src/main.rs"), text).unwrap_or_else(|e| panic!("{e}"));
    let (loader, recorder) = Recorder::new();
    let mut fixture = Fixture::rust_analyzer(dir);
    fixture.lsp.set_loader(loader);
    let doc = fixture.open("src/main.rs", text);
    let has_error = |f: &Fixture| {
        f.editor.document(doc).is_ok_and(|d| {
            d.diagnostics()
                .iter()
                .any(|item| item.severity == Severity::Error)
        })
    };
    fixture.until_within(Duration::from_secs(120), "an error", has_error);
    let quote = text.find('"').unwrap_or_default();
    let errors: Vec<(usize, usize)> = fixture.editor.document(doc).map_or_default(|d| {
        d.diagnostics()
            .iter()
            .filter(|item| item.severity == Severity::Error)
            .map(|item| (item.start, item.end))
            .collect()
    });
    assert!(errors.contains(&(quote, quote + 3)), "{errors:?}");
    let view = fixture.editor.focused();
    let fix = querion_core::Transaction::new(
        querion_core::ChangeSet::from_edits(
            text.chars().count(),
            [querion_core::Edit::replace(quote, quote + 3, "1")],
        )
        .unwrap_or_else(|e| panic!("{e}")),
    );
    fixture
        .editor
        .apply(view, &fix, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    let fixed = text.replace("\"a\"", "1");
    fs::write(fixture.dir.path().join("src/main.rs"), fixed).unwrap_or_else(|e| panic!("{e}"));
    let revision = fixture
        .editor
        .document(doc)
        .map_or_else(|e| panic!("{e}"), |d| d.history().current());
    fixture
        .editor
        .mark_saved(doc, revision)
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    fixture.until_within(
        Duration::from_secs(120),
        "the error to clear after a save",
        |f| !has_error(f),
    );
    let begun = recorder.clone();
    fixture.until_within(Duration::from_secs(60), "the indexing", move |_| {
        begun.said().iter().any(|said| said.starts_with("Indexing"))
    });
    let started = Instant::now();
    fixture.lsp.shutdown();
    fixture.until("the exit", |f| !f.lsp.running());
    assert!(
        started.elapsed() < Duration::from_millis(1100),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(recorder.running(), Vec::<String>::new());
}

const FEATURED: &str = r#"{"positionEncoding":"utf-16","textDocumentSync":2,"hoverProvider":true,"completionProvider":{"triggerCharacters":["."],"resolveProvider":true},"signatureHelpProvider":{"triggerCharacters":["("]}}"#;

/// Reads the request id of `$body` into `$id`.
const ID: &str = r#"
id_of() { id=$(printf '%s' "$body" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9]*\),.*/\1/p'); }
answer() { send '{"jsonrpc":"2.0","id":'"$id"',"result":'"$1"'}'; }
"#;

impl Fixture {
    /// As `new`, the server offering hover, completion with resolve and
    /// signature help.
    fn featured(name: &str, rest: &str) -> Self {
        let caps = r#"{"positionEncoding":"utf-16","textDocumentSync":2}"#;
        let prelude = PRELUDE.replace(caps, FEATURED);
        let dir = TestDir::new(name);
        let script = dir.path().join("server.sh");
        fs::write(&script, format!("{prelude}{ID}{rest}")).unwrap_or_else(|e| panic!("{e}"));
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|e| panic!("{e}"));
        Self::with_command(dir, &script.display().to_string())
    }

    fn run(&mut self, command: &str) {
        self.editor
            .run(command, querion_editor::Invocation::new(Instant::now()))
            .unwrap_or_else(|e| panic!("{command}: {e}"));
        self.requests();
    }

    fn at(&mut self, pos: usize) {
        let view = self.editor.focused();
        self.editor
            .set_selection(view, querion_core::Selection::point(pos))
            .unwrap_or_else(|e| panic!("{e}"));
    }

    fn typed(&mut self, text: &str) {
        self.editor
            .insert_text(text, Instant::now())
            .unwrap_or_else(|e| panic!("{e}"));
        self.requests();
    }

    fn served(&self, doc: DocumentId) -> bool {
        self.editor.document(doc).is_ok_and(|d| d.version() == 0) && self.ready() && {
            let features = &self.server().features;
            features.hover && features.completion.is_some()
        }
    }

    fn text(&self) -> String {
        self.editor.focused_document().text().to_string()
    }

    fn menu_labels(&self) -> Vec<String> {
        self.editor.popups().menu().map_or_else(Vec::new, |menu| {
            (0..menu.len())
                .filter_map(|n| menu.item(n).map(|item| item.label.clone()))
                .collect()
        })
    }
}

#[test]
fn hover_completion_and_signature_answers_land_on_the_right_chars() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  id_of
  case "$body" in
    *'"textDocument/hover"'*) answer '{"contents":{"kind":"markdown","value":"**hi** there"}}' ;;
    *'"textDocument/completion"'*) answer '{"isIncomplete":false,"items":[{"label":"abc","kind":2,"textEdit":{"range":{"start":{"line":0,"character":2},"end":{"line":0,"character":4}},"newText":"abc"},"additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"x"}],"data":{"b":[1, 2],"a":"x"}}]}' ;;
    *'"completionItem/resolve"'*) answer '{"label":"abc","documentation":"Resolved docs."}' ;;
    *'"textDocument/signatureHelp"'*) answer '{"signatures":[{"label":"f(é, b)","parameters":[{"label":[2,3]},{"label":[5,6]}]}],"activeParameter":1}' ;;
  esac
done
"#;
    let mut fixture = Fixture::featured("lsp-popups", rest);
    let doc = fixture.open("a.rs", "é.ab\n");
    fixture.until("the server", |f| f.served(doc));
    fixture.at(0);
    fixture.run("hover");
    fixture.until("hover", |f| f.editor.popups().hover().is_some());
    let shown = fixture
        .editor
        .popups()
        .hover()
        .map(|hover| hover.markup().rows(40)[0].text.clone());
    assert_eq!(shown.as_deref(), Some("hi there"));
    fixture.editor.set_mode(querion_editor::Mode::Insert);
    fixture.at(4);
    fixture.run("completion");
    fixture.until("the menu", |f| f.editor.popups().menu().is_some());
    assert_eq!(fixture.menu_labels(), ["abc"]);
    let received = fixture.file("received");
    assert!(
        received.contains(r#""position":{"line":0,"character":4}"#),
        "{received}"
    );
    fixture.editor.tick(Instant::now() + Duration::from_secs(1));
    fixture.requests();
    fixture.until("the resolve", |f| {
        f.file("received").contains("completionItem/resolve")
    });
    let received = fixture.file("received");
    assert!(
        received.contains(r#""data":{"b":[1, 2],"a":"x"}"#),
        "{received}"
    );
    fixture.until("the documentation", |f| {
        f.editor
            .popups()
            .menu()
            .is_some_and(|menu| menu.doc().is_some())
    });
    let tab = querion_editor::KeyPress::new(querion_config::Key::new(
        querion_config::KeyCode::Tab,
        querion_config::Modifiers::NONE,
    ));
    fixture
        .editor
        .key(&tab, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(fixture.text(), "xé.abc\n");
    fixture.requests();
    fixture.at(7);
    fixture.typed("(");
    fixture.until("the signature", |f| f.editor.popups().signature().is_some());
    let row = fixture
        .editor
        .popups()
        .signature()
        .map_or_default(|signature| signature.markup().rows(40)[0].clone());
    assert_eq!(row.text, "f(é, b)");
    let active: Vec<&str> = row
        .spans
        .iter()
        .filter(|span| span.role == querion_editor::Role::Active)
        .map(|span| &row.text[span.bytes.clone()])
        .collect();
    assert_eq!(active, ["b"]);
}

#[test]
fn a_late_completion_lands_mapped_and_a_late_hover_is_dropped() {
    let rest = r#"
dir=$(dirname "$0")
changes=0
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  case "$body" in
    *'"textDocument/completion"'*) id_of; completion=$id ;;
    *'"textDocument/hover"'*) id_of; hover=$id ;;
    *didChange*)
      changes=$((changes + 1))
      if [ "$changes" -eq 2 ] && [ -n "$completion" ]; then
        id=$completion
        answer '{"isIncomplete":false,"items":[{"label":"foobar","textEdit":{"range":{"start":{"line":0,"character":4},"end":{"line":0,"character":6}},"newText":"foobar"}}]}'
      fi
      if [ -n "$hover" ]; then
        id=$hover
        answer '{"contents":"late"}'
        hover=
      fi ;;
  esac
done
"#;
    let mut fixture = Fixture::featured("lsp-late", rest);
    let doc = fixture.open("a.rs", "x = fo\n");
    fixture.until("the server", |f| f.served(doc));
    fixture.editor.set_mode(querion_editor::Mode::Insert);
    fixture.at(6);
    fixture.run("completion");
    fixture.typed("o");
    fixture.typed("b");
    fixture.until("the menu", |f| f.editor.popups().menu().is_some());
    assert_eq!(fixture.menu_labels(), ["foobar"]);
    let tab = querion_editor::KeyPress::new(querion_config::Key::new(
        querion_config::KeyCode::Tab,
        querion_config::Modifiers::NONE,
    ));
    fixture
        .editor
        .key(&tab, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(fixture.text(), "x = foobar\n");
    fixture.editor.set_mode(querion_editor::Mode::Normal);
    fixture.at(0);
    fixture.run("hover");
    let view = fixture.editor.focused();
    let tx = querion_core::Transaction::new(
        querion_core::ChangeSet::from_edits(11, [querion_core::Edit::insert(0, "y")])
            .unwrap_or_else(|e| panic!("{e}")),
    );
    fixture
        .editor
        .apply(view, &tx, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    fixture.until("the late hover", |f| {
        f.file("received").matches("didChange").count() >= 4
    });
    thread::sleep(Duration::from_millis(200));
    for result in fixture.workers.take() {
        fixture
            .lsp
            .finished(&mut fixture.editor, &fixture.workers, result);
    }
    assert!(fixture.editor.popups().hover().is_none());
    assert_eq!(fixture.editor.message(), None);
}

#[test]
fn a_superseded_completion_is_cancelled_on_the_wire() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
done
"#;
    let mut fixture = Fixture::featured("lsp-cancel", rest);
    let doc = fixture.open("a.rs", "ab\n");
    fixture.until("the server", |f| f.served(doc));
    fixture.editor.set_mode(querion_editor::Mode::Insert);
    fixture.at(2);
    fixture.run("completion");
    fixture.run("completion");
    fixture.until("the cancel", |f| {
        f.file("received").contains("$/cancelRequest")
    });
    let received = fixture.file("received");
    let first = received
        .lines()
        .find(|line| line.contains("textDocument/completion"))
        .and_then(|line| {
            line.split(r#""id":"#)
                .nth(1)
                .and_then(|rest| rest.split(',').next())
        })
        .unwrap_or_else(|| panic!("{received}"));
    assert!(
        received.contains(&format!(
            r#""method":"$/cancelRequest","params":{{"id":{first}}}"#
        )),
        "{received}"
    );
}

/// rust-analyzer answers hover with a ` ```rust ` fence and completes a
/// method once its workspace is loaded, so both are asked again until
/// they come.
#[test]
fn rust_analyzer_hovers_and_completes() {
    let dir = TestDir::new("lsp-ra-popups");
    fs::create_dir_all(dir.path().join("src")).unwrap_or_else(|e| panic!("{e}"));
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let text = "fn helper() -> u32 {\n    1\n}\n\nfn main() {\n    let s = String::new();\n    s.le\n    helper();\n}\n";
    fs::write(dir.path().join("src/main.rs"), text).unwrap_or_else(|e| panic!("{e}"));
    let mut fixture = Fixture::rust_analyzer(dir);
    let doc = fixture.open("src/main.rs", text);
    fixture.until_within(Duration::from_secs(60), "the server", |f| f.served(doc));
    let call = text.find("helper();").unwrap_or_default();
    let hovered = |f: &Fixture| {
        f.editor.popups().hover().is_some_and(|hover| {
            hover
                .markup()
                .rows(80)
                .iter()
                .any(|row| row.text.contains("fn helper() -> u32"))
        })
    };
    fixture.retry("hover", hovered, |f| {
        f.at(call);
        f.run("hover");
    });
    let rows = fixture
        .editor
        .popups()
        .hover()
        .map_or_default(|hover| hover.markup().rows(80).to_vec());
    let fence = rows
        .iter()
        .find(|row| row.text.contains("fn helper() -> u32"))
        .unwrap_or_else(|| panic!("{rows:?}"));
    assert!(
        fence
            .spans
            .iter()
            .any(|span| matches!(span.role, querion_editor::Role::Syntax(_))),
        "{fence:?}"
    );
    fixture.editor.close_popups();
    fixture.editor.set_mode(querion_editor::Mode::Insert);
    let after = text.find("s.le").unwrap_or_default() + 4;
    fixture.retry(
        "completion",
        |f| f.menu_labels().iter().any(|label| label.starts_with("len")),
        |f| {
            f.at(after);
            f.run("completion");
            f.requests();
        },
    );
}

const NAVIGATING: &str = r#"{"positionEncoding":"utf-16","textDocumentSync":2,"definitionProvider":true,"referencesProvider":true,"renameProvider":true,"codeActionProvider":{"resolveProvider":true},"executeCommandProvider":{"commands":["x.apply"]},"documentFormattingProvider":true,"documentRangeFormattingProvider":true}"#;

impl Fixture {
    /// As `new`, the server offering navigation, rename, code actions
    /// with resolve, the command `x.apply` and formatting.
    fn navigating(name: &str, rest: &str) -> Self {
        let caps = r#"{"positionEncoding":"utf-16","textDocumentSync":2}"#;
        let prelude = PRELUDE.replace(caps, NAVIGATING);
        let dir = TestDir::new(name);
        let script = dir.path().join("server.sh");
        fs::write(&script, format!("{prelude}{ID}{rest}")).unwrap_or_else(|e| panic!("{e}"));
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|e| panic!("{e}"));
        Self::with_command(dir, &script.display().to_string())
    }

    fn navigable(&self, doc: DocumentId) -> bool {
        self.ready()
            && self.editor.document(doc).is_ok()
            && self.server().features.definition
            && self.lsp.documents.get(&doc).is_some_and(Doc::open)
    }

    fn uri(&self, name: &str) -> String {
        querion_lsp::uri_from_path(&self.dir.path().join(name)).unwrap_or_default()
    }

    /// Writes the URI of `name` to the file `key` the script reads.
    fn tell(&self, key: &str, name: &str) {
        fs::write(self.dir.path().join(key), self.uri(name)).unwrap_or_else(|e| panic!("{e}"));
    }

    fn text_of(&self, path: &str) -> Option<String> {
        let id = self.editor.document_at(&self.dir.path().join(path))?;
        self.editor
            .document(id)
            .ok()
            .map(|doc| doc.text().to_string())
    }

    fn picker_labels(&self) -> Vec<String> {
        let Some(picker) = self.editor.picker() else {
            return Vec::new();
        };
        (0..)
            .map_while(|n| picker.row(n).map(|(item, _)| item.label()))
            .collect()
    }
}

#[test]
fn definitions_land_on_utf16_ranges_and_references_read_closed_files() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  id_of
  a=$(cat "$dir/uri_a"); c=$(cat "$dir/uri_c")
  case "$body" in
    *'"textDocument/definition"'*) answer '[{"targetUri":"'"$a"'","targetRange":{"start":{"line":0,"character":0},"end":{"line":0,"character":9}},"targetSelectionRange":{"start":{"line":0,"character":5},"end":{"line":0,"character":6}}}]' ;;
    *'"textDocument/references"'*) answer '[{"uri":"'"$a"'","range":{"start":{"line":1,"character":0},"end":{"line":1,"character":1}}},{"uri":"'"$c"'","range":{"start":{"line":1,"character":3},"end":{"line":1,"character":4}}},{"uri":"'"$c"'","range":{"start":{"line":1,"character":3},"end":{"line":1,"character":4}}}]' ;;
  esac
done
"#;
    let mut fixture = Fixture::navigating("lsp-goto", rest);
    fixture.tell("uri_a", "a.rs");
    fixture.tell("uri_c", "c.rs");
    fs::write(fixture.dir.path().join("c.rs"), "//\n😀 b();\n").unwrap_or_else(|e| panic!("{e}"));
    let doc = fixture.open("a.rs", "fn 😀b() {}\nb();\n");
    fixture.until("the server", |f| f.navigable(doc));
    fixture.at(13);
    fixture.run("goto_definition");
    fixture.until("the jump", |f| {
        f.editor.focused_view().selection().primary().from() == 4
    });
    fixture.run("goto_references");
    fixture.until("the picker", |f| f.editor.picker().is_some());
    assert_eq!(
        fixture.picker_labels(),
        ["a.rs:2:1  b();", "c.rs:2:3  😀 b();"]
    );
}

#[test]
fn a_rename_edits_an_open_document_and_a_closed_file() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  id_of
  a=$(cat "$dir/uri_a"); c=$(cat "$dir/uri_c"); v=$(cat "$dir/version" 2>/dev/null || echo 1)
  case "$body" in
    *'"textDocument/rename"'*) answer '{"documentChanges":[{"textDocument":{"uri":"'"$a"'","version":'"$v"'},"edits":[{"range":{"start":{"line":0,"character":5},"end":{"line":0,"character":6}},"newText":"z"}]},{"textDocument":{"uri":"'"$c"'","version":null},"edits":[{"range":{"start":{"line":1,"character":3},"end":{"line":1,"character":4}},"newText":"z"}]}]}' ;;
  esac
done
"#;
    let mut fixture = Fixture::navigating("lsp-rename", rest);
    fixture.tell("uri_a", "a.rs");
    fixture.tell("uri_c", "c.rs");
    fs::write(fixture.dir.path().join("c.rs"), "//\n😀 b();\n").unwrap_or_else(|e| panic!("{e}"));
    let doc = fixture.open("a.rs", "fn 😀b() {}\nb();\n");
    fixture.until("the server", |f| f.navigable(doc));
    fixture.at(4);
    fixture.run("rename_symbol");
    for key in ["backspace", "z", "ret"] {
        let press = querion_editor::KeyPress {
            key: querion_config::Key::parse(key).unwrap_or_else(|e| panic!("{e}")),
            fallback: None,
            text: (key == "z").then(|| "z".to_owned()),
        };
        fixture
            .editor
            .key(&press, Instant::now())
            .unwrap_or_else(|e| panic!("{e}"));
    }
    fixture.requests();
    fixture.until("the rename", |f| {
        f.text_of("c.rs").is_some_and(|t| t.contains('z'))
    });
    assert_eq!(
        fixture.text_of("a.rs").as_deref(),
        Some("fn 😀z() {}\nb();\n")
    );
    assert_eq!(fixture.text_of("c.rs").as_deref(), Some("//\n😀 z();\n"));
    assert_eq!(fixture.editor.message(), Some("changed 2 files, 2 unsaved"));
    assert_eq!(fixture.file("c.rs"), "//\n😀 b();\n");
    fs::write(fixture.dir.path().join("version"), "99").unwrap_or_else(|e| panic!("{e}"));
    fixture.at(4);
    fixture.run("rename_symbol");
    let typed_q = querion_editor::KeyPress {
        text: Some("q".to_owned()),
        ..querion_editor::KeyPress::new(querion_config::Key::new(
            querion_config::KeyCode::Char('q'),
            querion_config::Modifiers::NONE,
        ))
    };
    fixture
        .editor
        .key(&typed_q, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    let enter = querion_editor::KeyPress::new(querion_config::Key::new(
        querion_config::KeyCode::Enter,
        querion_config::Modifiers::NONE,
    ));
    fixture
        .editor
        .key(&enter, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    fixture.until("the refusal", |f| {
        f.editor
            .message()
            .is_some_and(|m| m.contains("changed since the server made this edit"))
    });
    assert_eq!(
        fixture.editor.message(),
        Some("a.rs changed since the server made this edit")
    );
    assert_eq!(
        fixture.text_of("a.rs").as_deref(),
        Some("fn 😀z() {}\nb();\n")
    );
}

#[test]
fn a_code_action_resolves_runs_its_command_and_the_server_edit_is_answered() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  id_of
  a=$(cat "$dir/uri_a")
  case "$body" in
    *'"textDocument/codeAction"'*) answer '[{"title":"Run","command":"x.run"},{"title":"Fix","isPreferred":true,"data":{"n":[1, 2]}}]' ;;
    *'"codeAction/resolve"'*) answer '{"title":"Fix","edit":{"changes":{"'"$a"'":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"// fixed\n"}]}},"command":{"title":"Apply","command":"x.apply","arguments":[7]}}' ;;
    *'"workspace/executeCommand"'*)
      answer 'null'
      send '{"jsonrpc":"2.0","id":"ae1","method":"workspace/applyEdit","params":{"edit":{"changes":{"'"$a"'":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"// applied\n"}]}}}}' ;;
  esac
done
"#;
    let mut fixture = Fixture::navigating("lsp-actions", rest);
    fixture.tell("uri_a", "a.rs");
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the server", |f| f.navigable(doc));
    fixture.at(3);
    fixture.run("code_action");
    fixture.until("the actions", |f| f.editor.picker().is_some());
    assert_eq!(fixture.picker_labels(), ["Fix", "Run"]);
    let enter = querion_editor::KeyPress::new(querion_config::Key::new(
        querion_config::KeyCode::Enter,
        querion_config::Modifiers::NONE,
    ));
    fixture
        .editor
        .key(&enter, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    fixture.until("the answer to applyEdit", |f| {
        f.file("received").contains(r#""id":"ae1""#)
    });
    assert_eq!(
        fixture.text_of("a.rs").as_deref(),
        Some("// applied\n// fixed\nfn a() {}\n")
    );
    let received = fixture.file("received");
    assert!(
        received.contains(r#""params":{"title":"Fix","isPreferred":true,"data":{"n":[1, 2]}}"#),
        "{received}"
    );
    assert!(
        received.contains(r#""params":{"command":"x.apply","arguments":[7]}"#),
        "{received}"
    );
    assert!(
        received.contains(r#""id":"ae1","result":{"applied":true}"#),
        "{received}"
    );
    fixture.run("code_action");
    fixture.until("the actions", |f| f.editor.picker().is_some());
    let down = querion_editor::KeyPress::new(querion_config::Key::new(
        querion_config::KeyCode::Down,
        querion_config::Modifiers::NONE,
    ));
    for press in [&down, &enter] {
        fixture
            .editor
            .key(press, Instant::now())
            .unwrap_or_else(|e| panic!("{e}"));
    }
    fixture.requests();
    fixture.until("the message", |f| f.editor.message().is_some());
    assert_eq!(fixture.editor.message(), Some("x.run is not supported"));
}

#[test]
fn formatting_answers_are_diffed_and_ranges_gathered() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  id_of
  case "$body" in
    *'"textDocument/formatting"'*) answer '[{"range":{"start":{"line":0,"character":0},"end":{"line":2,"character":0}},"newText":"fn a() {\n    1\n}\n"}]' ;;
    *'"textDocument/rangeFormatting"'*'"line":0'*) answer '[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"A"}]' ;;
    *'"textDocument/rangeFormatting"'*) answer '[{"range":{"start":{"line":2,"character":0},"end":{"line":2,"character":0}},"newText":"C"}]' ;;
  esac
done
"#;
    let mut fixture = Fixture::navigating("lsp-format", rest);
    let doc = fixture.open("a.rs", "fn a() {\n1}\n");
    fixture.until("the server", |f| f.navigable(doc));
    fixture
        .editor
        .run_typed("format", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    fixture.until("the format", |f| f.text().contains("    1"));
    assert_eq!(fixture.text(), "fn a() {\n    1\n}\n");
    let view = fixture.editor.focused();
    let ranges = querion_core::Selection::new(
        vec![
            querion_core::Range::new(0, 2),
            querion_core::Range::new(15, 16),
        ],
        0,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    fixture
        .editor
        .set_selection(view, ranges)
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.run("format_selections");
    fixture.until("the ranges", |f| f.text().contains('C'));
    assert_eq!(fixture.text(), "Afn a() {\n    1\nC}\n");
}

#[test]
fn format_on_save_saves_unformatted_when_the_server_never_answers() {
    let rest = "
while recv; do :; done
";
    let mut fixture = Fixture::navigating("lsp-format-wait", rest);
    fixture.editor.set_auto_format(true);
    let doc = fixture.open("a.rs", "fn a(){}\n");
    fixture.until("the server", |f| f.navigable(doc));
    let now = Instant::now();
    fixture
        .editor
        .run_typed("write", now)
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    assert_eq!(fixture.others, []);
    fixture.editor.tick(now + querion_editor::FORMAT_SAVE_WAIT);
    fixture.requests();
    assert!(matches!(
        fixture.others.as_slice(),
        [Request::Save { document, text, .. }] if *document == doc && *text == "fn a(){}\n"
    ));
}

#[test]
fn an_external_formatter_formats_with_the_path() {
    let dir = TestDir::new("lsp-external-format");
    let script = dir.path().join("fmt.sh");
    fs::write(&script, "#!/bin/sh\ntr a-z A-Z; printf '%s\\n' \"$1\"\n")
        .unwrap_or_else(|e| panic!("{e}"));
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    let source = format!(
        "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\nformatter = {{ command = {:?}, args = [\"%{{path}}\"] }}\n",
        script.display().to_string()
    );
    let user = Languages::parse(&source, Path::new("languages.toml"), &["rust"])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut fixture = Fixture::with_command(dir, "querion-no-server");
    fixture
        .editor
        .set_languages(Languages::builtin().merged(&user));
    fixture.open("a.rs", "ab\n");
    fixture
        .editor
        .run_typed("format", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    let path = fixture.dir.path().join("a.rs").display().to_string();
    fixture.until("the formatter", |f| f.text().starts_with("AB"));
    assert_eq!(fixture.text(), format!("AB\n{path}\n"));
}

#[test]
fn rust_analyzer_goes_to_a_definition_renames_and_formats() {
    let dir = TestDir::new("lsp-ra-navigate");
    fs::create_dir_all(dir.path().join("src")).unwrap_or_else(|e| panic!("{e}"));
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    fs::write(
        dir.path().join("src/lib.rs"),
        "pub fn helper() -> u32 {\n    1\n}\n",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let text = "fn main() {\n    let _ = probe::helper();\n}\n";
    fs::write(dir.path().join("src/main.rs"), text).unwrap_or_else(|e| panic!("{e}"));
    let mut fixture = Fixture::rust_analyzer(dir);
    let doc = fixture.open("src/main.rs", text);
    fixture.until_within(Duration::from_secs(60), "the server", |f| {
        f.ready()
            && f.server().features.definition
            && f.lsp.documents.get(&doc).is_some_and(Doc::open)
    });
    let call = text.find("helper").unwrap_or_default() + 1;
    let lib = fixture.dir.path().join("src/lib.rs");
    fixture.retry(
        "definition",
        |f| f.editor.focused_document().path() == Some(lib.as_path()),
        |f| {
            f.at(call);
            f.run("goto_definition");
        },
    );
    assert_eq!(
        fixture.editor.focused_view().selection().primary().from(),
        7
    );
    let lib_doc = fixture.editor.focused_view().document();
    fixture.until_within(Duration::from_secs(30), "lib.rs synced", |f| {
        f.lsp.documents.get(&lib_doc).is_some_and(Doc::open)
    });
    fixture.retry(
        "rename",
        |f| {
            f.text_of("src/main.rs")
                .is_some_and(|t| t.contains("helper2"))
        },
        |f| {
            f.retry(
                "rename prompt",
                |f| f.editor.prompt().is_some(),
                |f| f.run("rename_symbol"),
            );
            assert_eq!(
                f.editor.prompt().map(|p| p.input().to_owned()),
                Some("helper".to_owned())
            );
            f.editor
                .insert_text("2", Instant::now())
                .unwrap_or_else(|e| panic!("{e}"));
            let enter = querion_editor::KeyPress::new(querion_config::Key::new(
                querion_config::KeyCode::Enter,
                querion_config::Modifiers::NONE,
            ));
            f.editor
                .key(&enter, Instant::now())
                .unwrap_or_else(|e| panic!("{e}"));
            f.requests();
        },
    );
    assert!(
        fixture
            .text_of("src/lib.rs")
            .is_some_and(|t| t.contains("pub fn helper2"))
    );
    let view = fixture.editor.focused();
    let len = fixture.editor.focused_document().text().len_chars();
    let other = querion_core::Edit::insert(len, "pub fn   other( )->u32{2}\n");
    let squash = querion_core::Transaction::new(
        querion_core::ChangeSet::from_edits(len, [other]).unwrap_or_else(|e| panic!("{e}")),
    );
    fixture
        .editor
        .apply(view, &squash, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    let formatted = "pub fn helper2() -> u32 {\n    1\n}\npub fn other() -> u32 {\n    2\n}\n";
    fixture.retry(
        "format",
        |f| f.text_of("src/lib.rs").as_deref() == Some(formatted),
        |f| {
            f.editor
                .run_typed("format", Instant::now())
                .unwrap_or_else(|e| panic!("{e}"));
            f.requests();
        },
    );
}

const FILE_OPERATIONS: &str = r#"{"positionEncoding":"utf-16","textDocumentSync":2,"workspace":{"fileOperations":{"willRename":{"filters":[{"scheme":"file","pattern":{"glob":"**/*.rs","matches":"file"}}]},"didRename":{"filters":[{"pattern":{"glob":"**/*.rs"}}]},"didCreate":{"filters":[{"pattern":{"glob":"**/*.rs"}}]}}}}"#;

impl Fixture {
    /// As `new`, the server registering for renames and creations of
    /// Rust files.
    fn file_operations(name: &str, rest: &str) -> Self {
        let caps = r#"{"positionEncoding":"utf-16","textDocumentSync":2}"#;
        let prelude = PRELUDE.replace(caps, FILE_OPERATIONS);
        let dir = TestDir::new(name);
        let script = dir.path().join("server.sh");
        fs::write(&script, format!("{prelude}{ID}{rest}")).unwrap_or_else(|e| panic!("{e}"));
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|e| panic!("{e}"));
        Self::with_command(dir, &script.display().to_string())
    }

    fn batch(&self) -> Option<(u64, Vec<FileOp>)> {
        self.others.iter().find_map(|request| match request {
            Request::FileOp { op, ops } => Some((*op, ops.clone())),
            _ => None,
        })
    }

    fn received(&self) -> String {
        self.file("received")
    }
}

#[test]
fn a_rename_edit_lands_before_the_move_and_did_messages_follow_the_filters() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  id_of
  lib=$(cat "$dir/uri_lib")
  case "$body" in
    *'"workspace/willRenameFiles"'*) answer '{"changes":{"'"$lib"'":[{"range":{"start":{"line":0,"character":4},"end":{"line":0,"character":5}},"newText":"b"}]}}' ;;
  esac
done
"#;
    let mut fixture = Fixture::file_operations("lsp-file-ops", rest);
    fixture.tell("uri_lib", "lib.rs");
    let lib = fixture.open("lib.rs", "mod a;\n");
    fs::write(fixture.dir.path().join("a.rs"), "").unwrap_or_else(|e| panic!("{e}"));
    fixture.open("a.rs", "");
    fixture.until("the server", |f| {
        f.ready() && f.lsp.documents.get(&lib).is_some_and(Doc::open)
    });
    fixture
        .editor
        .run_typed("explorer-move b.rs", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    fixture.until("the move", |f| f.batch().is_some());
    assert_eq!(fixture.text_of("lib.rs").as_deref(), Some("mod b;\n"));
    let (op, ops) = fixture.batch().unwrap_or_else(|| panic!("no batch"));
    let from = fixture.dir.path().join("a.rs");
    let to = fixture.dir.path().join("b.rs");
    assert_eq!(
        ops,
        [FileOp::Move {
            from: from.clone(),
            to: to.clone()
        }]
    );
    let received = fixture.received();
    let asked = format!(
        r#""files":[{{"oldUri":"{}","newUri":"{}"}}]"#,
        fixture.uri("a.rs"),
        fixture.uri("b.rs")
    );
    assert!(
        received.contains("workspace/willRenameFiles") && received.contains(&asked),
        "{received}"
    );
    let done = vec![
        FileOp::Move { from, to },
        FileOp::Create {
            path: fixture.dir.path().join("notes.md"),
            dir: false,
        },
        FileOp::Create {
            path: fixture.dir.path().join("x.rs"),
            dir: false,
        },
    ];
    fixture.editor.file_ops_done(
        op,
        querion_editor::FileOpsOutcome {
            done: done[..1].to_vec(),
            ..querion_editor::FileOpsOutcome::default()
        },
    );
    assert_eq!(
        fixture.editor.message(),
        Some("moved a.rs to b.rs, 1 file updated")
    );
    fixture.lsp.did_file_ops(&done);
    fixture.until("the notifications", |f| {
        let received = f.received();
        received.contains("workspace/didCreateFiles")
            && received.contains("workspace/didRenameFiles")
    });
    let received = fixture.received();
    assert!(received.contains("workspace/didRenameFiles"), "{received}");
    assert!(received.contains(&fixture.uri("x.rs")), "{received}");
    assert!(!received.contains(&fixture.uri("notes.md")), "{received}");
}

#[test]
fn a_server_that_does_not_answer_a_rename_in_time_is_left_behind() {
    let rest = r"
while recv; do :; done
";
    let mut fixture = Fixture::file_operations("lsp-file-ops-late", rest);
    let doc = fixture.open("a.rs", "");
    fixture.until("the server", |f| {
        f.ready() && f.lsp.documents.get(&doc).is_some_and(Doc::open)
    });
    fixture
        .editor
        .run_typed("explorer-move b.rs", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    let started = Instant::now();
    while fixture.batch().is_none() {
        assert!(started.elapsed() < LIMIT, "no batch");
        if fixture
            .lsp
            .tick(&mut fixture.editor, &fixture.workers, Instant::now())
        {
            fixture.requests();
        }
        for result in fixture.workers.take() {
            fixture
                .lsp
                .finished(&mut fixture.editor, &fixture.workers, result);
        }
        fixture.requests();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(started.elapsed() >= WILL_RENAME_WAIT.saturating_sub(Duration::from_millis(50)));
}

fn rust_languages(server: Option<(&str, &str)>) -> Languages {
    let table = "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\nroots = [\"Cargo.toml\"]\n";
    let source = match server {
        Some((command, args)) => {
            format!("{table}[language.language-server]\ncommand = {command:?}\nargs = [{args}]\n")
        }
        None => table.to_owned(),
    };
    let user = Languages::parse(&source, Path::new("languages.toml"), &["rust"])
        .unwrap_or_else(|e| panic!("{e:?}"));
    Languages::builtin().merged(&user)
}

#[test]
fn changed_server_settings_restart_it_and_a_removed_server_stops() {
    let rest = r#"
echo "$2" >> "$(dirname "$0")/args"
while recv; do
  printf '%s\n' "$body" >> "$(dirname "$0")/received"
  case "$body" in
    *'"method":"shutdown"'*)
      id=$(printf '%s' "$body" | sed 's/.*"id":\([0-9]*\).*/\1/')
      send '{"jsonrpc":"2.0","id":'"$id"',"result":null}' ;;
    *'"method":"exit"'*) exit 0 ;;
  esac
done
"#;
    let dir = TestDir::new("lsp-reconfigure");
    let script = dir.path().join("server.sh");
    fs::write(&script, format!("{PRELUDE}{rest}")).unwrap_or_else(|e| panic!("{e}"));
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    let command = script.display().to_string();
    let starts = dir.path().join("starts").display().to_string();
    let args = |arg: &str| format!("{starts:?}, {arg:?}");
    let mut fixture = Fixture::with_args(dir, &command, &args("one"));
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the first open", |f| {
        f.file("received").matches("didOpen").count() == 1
    });

    let same = rust_languages(Some((&command, &args("one"))));
    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &same);
    assert_eq!(restarted, Vec::<String>::new());
    assert_eq!(fixture.starts(), 1);

    let two = rust_languages(Some((&command, &args("two"))));
    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &two);
    fixture.editor.set_languages(two);
    assert_eq!(restarted, std::slice::from_ref(&command));
    fixture.until("the second open", |f| {
        f.file("received").matches("didOpen").count() == 2
    });
    assert_eq!(fixture.file("args"), "one\ntwo\n");
    assert_eq!(fixture.lsp.servers.len(), 1);
    assert!(fixture.lsp.documents.contains_key(&doc));

    let none = rust_languages(None);
    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &none);
    fixture.editor.set_languages(none);
    fixture.requests();
    assert_eq!(restarted, Vec::<String>::new());
    assert!(fixture.lsp.servers.is_empty());
    assert!(fixture.lsp.documents.is_empty());
    assert!(
        fixture
            .editor
            .document(doc)
            .is_ok_and(|d| d.diagnostics().is_empty() && !d.has_language_server())
    );
    let exited = fixture.wait(LIMIT, |f| f.lsp.groups.pids().is_empty());
    assert!(exited, "{}", fixture.file("received"));
}

fn script_languages(command: &str, js_args: &str, ts_args: &str) -> Languages {
    let entry = |name: &str, grammar: &str, extension: &str, args: &str| {
        format!(
            "[[language]]\nname = {name:?}\ngrammar = {grammar:?}\nfile-types = [{extension:?}]\nroots = [\"package.json\"]\n[language.language-server]\ncommand = {command:?}\nargs = [{args}]\n"
        )
    };
    let source = format!(
        "{}\n{}",
        entry("javascript", "javascript", "js", js_args),
        entry("typescript", "typescript", "ts", ts_args)
    );
    let user = Languages::parse(
        &source,
        Path::new("languages.toml"),
        &["javascript", "typescript"],
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    Languages::builtin().merged(&user)
}

#[test]
fn languages_with_equal_settings_share_a_server_and_split_when_they_differ() {
    let rest = r#"
echo "$2" >> "$(dirname "$0")/args"
while recv; do
  printf '%s\n' "$body" >> "$(dirname "$0")/received-$2"
  case "$body" in
    *'"method":"shutdown"'*)
      id=$(printf '%s' "$body" | sed 's/.*"id":\([0-9]*\).*/\1/')
      send '{"jsonrpc":"2.0","id":'"$id"',"result":null}' ;;
    *'"method":"exit"'*) exit 0 ;;
  esac
done
"#;
    let dir = TestDir::new("lsp-shared");
    let script = dir.path().join("server.sh");
    fs::write(&script, format!("{PRELUDE}{rest}")).unwrap_or_else(|e| panic!("{e}"));
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    fs::write(dir.path().join("package.json"), "{}").unwrap_or_else(|e| panic!("{e}"));
    let command = script.display().to_string();
    let starts = dir.path().join("starts").display().to_string();
    let args = |arg: &str| format!("{starts:?}, {arg:?}");
    let mut fixture = Fixture::with_args(dir, &command, &args("rust"));
    let shared = script_languages(&command, &args("one"), &args("one"));
    fixture.editor.set_languages(shared.clone());
    let js = fixture.open("a.js", "let a = 1;\n");
    let ts = fixture.open("b.ts", "let b: number = 1;\n");
    fixture.until("both opens", |f| {
        f.file("received-one").matches("didOpen").count() == 2
    });
    let received = fixture.file("received-one");
    assert!(
        received.contains(r#""languageId":"javascript""#),
        "{received}"
    );
    assert!(
        received.contains(r#""languageId":"typescript""#),
        "{received}"
    );
    assert_eq!(fixture.starts(), 1);
    assert_eq!(fixture.lsp.servers.len(), 1);

    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &shared);
    assert_eq!(restarted, Vec::<String>::new());

    let split = script_languages(&command, &args("one"), &args("two"));
    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &split);
    fixture.editor.set_languages(split);
    assert_eq!(restarted, std::slice::from_ref(&command));
    fixture.until("the moved open", |f| {
        f.file("received-two").matches("didOpen").count() == 1
    });
    assert_eq!(fixture.starts(), 2);
    assert_eq!(fixture.lsp.servers.len(), 2);
    assert!(
        fixture
            .file("received-two")
            .contains(r#""languageId":"typescript""#)
    );
    let one = fixture.file("received-one");
    assert_eq!(one.matches("didOpen").count(), 2, "{one}");
    assert_eq!(one.matches("didClose").count(), 1, "{one}");
    assert!(fixture.lsp.documents.get(&js).is_some_and(Doc::open));
    assert!(fixture.lsp.documents.get(&ts).is_some_and(Doc::open));

    let joined = script_languages(&command, &args("two"), &args("two"));
    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &joined);
    fixture.editor.set_languages(joined);
    assert_eq!(restarted, Vec::<String>::new());
    fixture.until("the joined open", |f| {
        f.file("received-two").matches("didOpen").count() == 2
    });
    assert_eq!(fixture.lsp.servers.len(), 1);
    assert_eq!(fixture.file("args"), "one\ntwo\n");
}

#[test]
fn a_server_key_ignores_the_order_of_option_keys() {
    let config = |options: &str| LanguageServer {
        initialization_options: Some(
            serde_json::from_str(options).unwrap_or_else(|e| panic!("{e}")),
        ),
        ..LanguageServer::new("s".to_owned(), vec!["--stdio".to_owned()])
    };
    let key = |options: &str| ServerKey::new(&config(options), PathBuf::from("/p"), false);
    assert_eq!(
        key(r#"{"b": 1, "a": {"y": [1, {"d": 2, "c": 3}], "x": 0}}"#),
        key(r#"{"a": {"x": 0, "y": [1, {"c": 3, "d": 2}]}, "b": 1}"#)
    );
    assert_ne!(key(r#"{"a": 1}"#), key(r#"{"a": 2}"#));
    assert_ne!(
        key("{}"),
        ServerKey::new(&config("{}"), PathBuf::from("/q"), false)
    );
    assert_ne!(
        key("{}"),
        ServerKey::new(&config("{}"), PathBuf::from("/p"), true)
    );
}

#[test]
fn snippet_items_start_a_session_and_the_experiment_restarts_the_server() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  id_of
  case "$body" in
    *'"textDocument/completion"'*) answer '{"isIncomplete":false,"items":[{"label":"foo","insertText":"foo(${1:a}, ${2:b})$0","insertTextFormat":2}]}' ;;
    *'"method":"shutdown"'*) answer 'null' ;;
    *'"method":"exit"'*) exit 0 ;;
  esac
done
"#;
    let mut fixture = Fixture::featured("lsp-snippets", rest);
    let mut experiments = querion_config::Experiments::default();
    experiments.set(querion_editor::snippet::EXPERIMENT, true);
    fixture.editor.set_experiments(experiments.clone());
    fixture.lsp.set_snippets(true);
    let doc = fixture.open("a.rs", "\n");
    fixture.until("the server", |f| f.served(doc));
    fixture.until("the initialize", |f| {
        f.file("received").contains(r#""snippetSupport":true"#)
    });
    fixture.editor.set_mode(querion_editor::Mode::Insert);
    fixture.at(0);
    fixture.run("completion");
    fixture.until("the menu", |f| f.editor.popups().menu().is_some());
    let tab = querion_editor::KeyPress::new(querion_config::Key::new(
        querion_config::KeyCode::Tab,
        querion_config::Modifiers::NONE,
    ));
    fixture
        .editor
        .key(&tab, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(fixture.text(), "foo(a, b)\n");
    assert!(fixture.editor.in_snippet());
    fixture.requests();

    let languages = fixture.editor.languages().clone();
    fixture.lsp.set_snippets(false);
    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &languages);
    assert_eq!(restarted.len(), 1);
    fixture.until("the second start", |f| {
        f.file("received").contains(r#""snippetSupport":false"#)
    });
    assert_eq!(fixture.starts(), 2);
    assert_eq!(fixture.lsp.servers.len(), 1);
}

#[test]
fn colors_are_asked_after_open_and_edits_the_older_cancelled_and_utf16_mapped() {
    let rest = r#"
dir=$(dirname "$0")
n=0
while recv; do
  printf '%s\n' "$body" >> "$dir/received"
  case "$body" in
    *'"textDocument/documentColor"'*)
      n=$((n + 1))
      id_of
      if [ "$n" -eq 2 ]; then
        answer '[{"range":{"start":{"line":0,"character":4},"end":{"line":0,"character":6}},"color":{"red":0,"green":0,"blue":1,"alpha":1}}]'
      fi ;;
  esac
done
"#;
    let caps = r#"{"positionEncoding":"utf-16","textDocumentSync":2}"#;
    let colored = r#"{"positionEncoding":"utf-16","textDocumentSync":2,"colorProvider":true}"#;
    let dir = TestDir::new("lsp-colors");
    let script = dir.path().join("server.sh");
    let source = format!("{}{ID}{rest}", PRELUDE.replace(caps, colored));
    fs::write(&script, source).unwrap_or_else(|e| panic!("{e}"));
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    let mut fixture = Fixture::with_command(dir, &script.display().to_string());
    let doc = fixture.open("a.rs", "\u{1f3a8} ab\n");
    fixture.until("the first color request", |f| {
        f.file("received").contains("textDocument/documentColor")
    });
    assert!(fixture.server().features.document_colors);
    let received = fixture.file("received");
    assert!(received.contains(r#""colorProvider":{}"#), "{received}");
    fixture.editor.set_mode(querion_editor::Mode::Insert);
    fixture.at(0);
    fixture.typed("y");
    assert_eq!(fixture.text(), "y\u{1f3a8} ab\n");
    fixture.editor.set_mode(querion_editor::Mode::Normal);
    assert_eq!(
        fixture.file("received").matches("documentColor").count(),
        1,
        "the edit waits"
    );
    fixture
        .editor
        .tick(Instant::now() + Duration::from_millis(400));
    fixture.requests();
    let view = fixture.editor.focused();
    fixture.until("the swatch", |f| !f.editor.inlays(view, 0..1).is_empty());
    let inlays = fixture.editor.inlays(view, 0..1);
    assert_eq!(
        inlays
            .iter()
            .map(|inlay| (inlay.pos, inlay.content.clone()))
            .collect::<Vec<_>>(),
        [(
            3,
            querion_editor::InlayContent::Swatch {
                color: Color::rgb(0, 0, 0xff)
            }
        )]
    );
    let received = fixture.file("received");
    let first = received
        .lines()
        .find(|line| line.contains("textDocument/documentColor"))
        .and_then(|line| {
            line.split(r#""id":"#)
                .nth(1)
                .and_then(|rest| rest.split(',').next())
        })
        .unwrap_or_else(|| panic!("{received}"));
    assert!(
        received.contains(&format!(
            r#""method":"$/cancelRequest","params":{{"id":{first}}}"#
        )),
        "{received}"
    );
    assert!(fixture.editor.document(doc).is_ok());
}

/// A script server in `dir` answering `initialize` with `capabilities`,
/// then running `rest` with `id_of` and `answer`; its command.
fn script_server(dir: &Path, name: &str, capabilities: &str, rest: &str) -> String {
    let caps = r#"{"positionEncoding":"utf-16","textDocumentSync":2}"#;
    let prelude = PRELUDE.replace(caps, capabilities);
    let script = dir.join(name);
    fs::write(&script, format!("{prelude}{ID}{rest}")).unwrap_or_else(|e| panic!("{e}"));
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    script.display().to_string()
}

impl Fixture {
    /// An editor whose `rust` language runs one server per entry of
    /// `servers`, a command and the rest of its table; each gets the
    /// starts file and its name as arguments.
    fn with_servers(dir: TestDir, servers: &[(&str, &str, &str)]) -> Self {
        let starts = dir.path().join("starts").display().to_string();
        let mut source = "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\nroots = [\"Cargo.toml\"]\n".to_owned();
        for (command, name, more) in servers {
            let _ = writeln!(
                source,
                "[[language.language-server]]\ncommand = {command:?}\nargs = [{starts:?}, {name:?}]\n{more}"
            );
        }
        let user = Languages::parse(&source, Path::new("languages.toml"), &["rust"])
            .unwrap_or_else(|e| panic!("{e:?}"));
        let mut editor = Editor::with_builtin_commands();
        editor.set_languages(Languages::builtin().merged(&user));
        editor.set_directories(dir.path().to_path_buf(), dir.path().to_path_buf());
        let workers = Workers::new(2, Arc::new(|| {})).unwrap_or_else(|e| panic!("{e}"));
        Self {
            dir,
            editor,
            workers,
            lsp: Lsp::new(Groups::default()),
            others: Vec::new(),
        }
    }

    fn all_ready(&self, count: usize) -> bool {
        self.lsp.servers.len() == count
            && self
                .lsp
                .servers
                .values()
                .all(|server| matches!(server.state, State::Running { ready: Some(_), .. }))
    }

    fn messages(&self, doc: DocumentId) -> Vec<String> {
        self.editor.document(doc).map_or_default(|d| {
            d.diagnostics()
                .iter()
                .map(|item| item.message.clone())
                .collect()
        })
    }
}

/// Publishes one diagnostic saying `$1`-less text for the opened URI.
const PUBLISH: &str = r#"
publish() {
  uri=$(printf '%s' "$body" | sed 's/.*"uri":"\([^"]*\)".*/\1/')
  send '{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"'"$uri"'","diagnostics":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"'"$1"'"}]}}'
}
"#;

#[test]
fn several_servers_merge_lists_take_the_first_answer_and_survive_a_crash() {
    let dir = TestDir::new("lsp-several");
    let first = script_server(
        dir.path(),
        "a.sh",
        r#"{"textDocumentSync":2,"hoverProvider":true,"completionProvider":{"resolveProvider":true}}"#,
        &format!(
            "{PUBLISH}{}",
            r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received-$2"
  id_of
  case "$body" in
    *didOpen*) [ "$(wc -l < "$1")" -le 2 ] && publish "a says" ;;
    *'"textDocument/completion"'*) answer '{"isIncomplete":false,"items":[{"label":"zeta"}]}' ;;
    *'"textDocument/hover"'*) exit 1 ;;
  esac
done
"#
        ),
    );
    let second = script_server(
        dir.path(),
        "b.sh",
        r#"{"textDocumentSync":2,"hoverProvider":true,"completionProvider":{"resolveProvider":true}}"#,
        &format!(
            "{PUBLISH}{}",
            r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received-$2"
  id_of
  case "$body" in
    *didOpen*) publish "b says" ;;
    *'"textDocument/completion"'*) answer '{"isIncomplete":true,"items":[{"label":"beta","data":1}]}' ;;
    *'"completionItem/resolve"'*) answer '{"label":"beta","documentation":"from b"}' ;;
    *'"textDocument/hover"'*) answer '{"contents":"b hovers"}' ;;
  esac
done
"#
        ),
    );
    let mut fixture = Fixture::with_servers(dir, &[(&first, "a", ""), (&second, "b", "")]);
    let doc = fixture.open("a.rs", "ab \n");
    fixture.until("both diagnostics", |f| f.messages(doc).len() == 2);
    let mut messages = fixture.messages(doc);
    messages.sort();
    assert_eq!(messages, ["a says", "b says"]);
    let servers: Vec<usize> = fixture
        .editor
        .document(doc)
        .map_or_default(|d| d.diagnostics().iter().map(|item| item.server).collect());
    assert!(servers.contains(&0) && servers.contains(&1), "{servers:?}");
    assert_eq!(fixture.starts(), 2);

    fixture.editor.set_mode(querion_editor::Mode::Insert);
    fixture.at(3);
    fixture.run("completion");
    fixture.until("the menu", |f| f.menu_labels().len() == 2);
    assert_eq!(fixture.menu_labels(), ["beta", "zeta"]);
    fixture.editor.tick(Instant::now() + Duration::from_secs(1));
    fixture.requests();
    fixture.until("the documentation", |f| {
        f.editor
            .popups()
            .menu()
            .is_some_and(|menu| menu.doc().is_some())
    });
    assert!(
        fixture
            .file("received-b")
            .contains("completionItem/resolve")
    );
    assert!(
        !fixture
            .file("received-a")
            .contains("completionItem/resolve")
    );
    fixture.editor.set_mode(querion_editor::Mode::Normal);

    fixture.at(1);
    fixture.run("hover");
    fixture.until("the hover", |f| f.editor.popups().hover().is_some());
    let shown = fixture
        .editor
        .popups()
        .hover()
        .map(|hover| hover.markup().rows(40)[0].text.clone());
    assert_eq!(shown.as_deref(), Some("b hovers"));
    fixture.until("a's diagnostics gone", |f| f.messages(doc) == ["b says"]);
    fixture.until("a's crash", Fixture::waiting);
    let due = fixture
        .lsp
        .deadline()
        .unwrap_or_else(|| panic!("no deadline"));
    fixture.lsp.tick(&mut fixture.editor, &fixture.workers, due);
    fixture.until("a again", |f| {
        f.all_ready(2) && f.file("received-a").matches("didOpen").count() == 2
    });
    assert_eq!(fixture.starts(), 3);
    assert_eq!(fixture.messages(doc), ["b says"]);
}

#[test]
fn an_entry_limited_to_some_features_is_not_asked_the_others() {
    let dir = TestDir::new("lsp-limits");
    let rest = &format!(
        "{PUBLISH}{}",
        r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received-$2"
  id_of
  case "$body" in
    *didOpen*) publish "$2 says" ;;
    *'"textDocument/hover"'*) answer '{"contents":"'"$2"' hovers"}' ;;
  esac
done
"#
    );
    let caps = r#"{"textDocumentSync":2,"hoverProvider":true}"#;
    let first = script_server(dir.path(), "a.sh", caps, rest);
    let second = script_server(dir.path(), "b.sh", caps, rest);
    let mut fixture = Fixture::with_servers(
        dir,
        &[
            (&first, "a", "except-features = [\"hover\"]"),
            (&second, "b", "features = [\"hover\"]"),
        ],
    );
    let doc = fixture.open("a.rs", "ab \n");
    fixture.until("both open", |f| {
        f.all_ready(2) && f.file("received-b").contains("didOpen")
    });
    fixture.until("a's diagnostics", |f| f.messages(doc) == ["a says"]);
    fixture.at(1);
    fixture.run("hover");
    fixture.until("the hover", |f| f.editor.popups().hover().is_some());
    let shown = fixture
        .editor
        .popups()
        .hover()
        .map(|hover| hover.markup().rows(40)[0].text.clone());
    assert_eq!(shown.as_deref(), Some("b hovers"));
    assert!(!fixture.file("received-a").contains("textDocument/hover"));
    assert_eq!(fixture.messages(doc), ["a says"]);

    fixture.editor.set_mode(querion_editor::Mode::Insert);
    fixture.typed("x");
    fixture.until("both changes", |f| {
        f.file("received-a").contains("didChange") && f.file("received-b").contains("didChange")
    });
    let change = |name: &str| {
        fixture
            .file(name)
            .lines()
            .find(|line| line.contains("didChange"))
            .unwrap_or_default()
            .to_owned()
    };
    let ranged = [change("received-a"), change("received-b")]
        .iter()
        .filter(|line| line.contains(r#""range""#))
        .count();
    assert_eq!(
        ranged,
        1,
        "{} {}",
        change("received-a"),
        change("received-b")
    );
    assert!(
        change("received-a").contains(r#""text":"axb \n""#)
            || change("received-b").contains(r#""text":"axb \n""#)
    );
}

/// Volar 3: on open it asks for the project of the file, and writes the
/// answers it gets.
const VOLAR: &str = r#"
dir=$(dirname "$0")
while recv; do
  printf '%s\n' "$body" >> "$dir/received-$2"
  case "$body" in
    *didOpen*) send '{"jsonrpc":"2.0","method":"tsserver/request","params":[[1,"_vue:projectInfo",{"file":"/w/App.vue","needFileNameList":false}]]}' ;;
  esac
done
"#;

#[test]
fn volar_requests_go_to_the_typescript_server_and_answers_come_back() {
    let dir = TestDir::new("lsp-hybrid");
    let volar = script_server(dir.path(), "volar.sh", r#"{"textDocumentSync":2}"#, VOLAR);
    let ts = script_server(
        dir.path(),
        "ts.sh",
        r#"{"textDocumentSync":2,"executeCommandProvider":{"commands":["typescript.tsserverRequest"]}}"#,
        r#"
dir=$(dirname "$0")
sleep 0.3
while recv; do
  printf '%s\n' "$body" >> "$dir/received-$2"
  id_of
  case "$body" in
    *'"workspace/executeCommand"'*) answer '{"seq":0,"type":"response","command":"_vue:projectInfo","request_seq":4,"success":true,"body":{"configFileName":"/w/tsconfig.json"}}' ;;
  esac
done
"#,
    );
    let mut fixture = Fixture::with_servers(dir, &[(&volar, "volar", ""), (&ts, "ts", "")]);
    fixture.open("App.rs", "<template/>\n");
    fixture.until("the answer", |f| {
        f.file("received-volar").contains("tsserver/response")
    });
    let ts = fixture.file("received-ts");
    assert!(
        ts.contains(r#""arguments":["_vue:projectInfo",{"file":"/w/App.vue","needFileNameList":false},{"isAsync":true,"lowPriority":true}]"#),
        "{ts}"
    );
    let volar = fixture.file("received-volar");
    assert!(
        volar.contains(r#""params":[[1,{"configFileName":"/w/tsconfig.json"}]]"#),
        "{volar}"
    );
}

#[test]
fn volar_without_a_typescript_server_gets_null_at_once() {
    let dir = TestDir::new("lsp-hybrid-alone");
    let volar = script_server(dir.path(), "volar.sh", r#"{"textDocumentSync":2}"#, VOLAR);
    let mut fixture = Fixture::with_servers(dir, &[(&volar, "volar", "")]);
    fixture.open("App.rs", "<template/>\n");
    fixture.until("the answer", |f| {
        f.file("received-volar").contains("tsserver/response")
    });
    assert!(
        fixture
            .file("received-volar")
            .contains(r#""params":[[1,null]]"#)
    );
}

const ROOTED: &str = r#"
dir=$(dirname "$0")
echo "$2 $PWD" >> "$dir/cwd"
while recv; do
  printf '%s\n' "$body" >> "$dir/received-$2"
  id_of
  case "$body" in
    *'"method":"shutdown"'*) answer null ;;
    *'"method":"exit"'*) exit 0 ;;
  esac
done
"#;

fn rooted_languages(first: &str, second: &str, second_roots: &str) -> Languages {
    let starts_of = |command: &str| {
        Path::new(command)
            .with_file_name("starts")
            .display()
            .to_string()
    };
    let source = format!(
        "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\nroots = [\"Cargo.toml\"]\n[[language.language-server]]\ncommand = {first:?}\nargs = [{:?}, \"a\"]\nroots = [\"jsconfig.json\"]\n[[language.language-server]]\ncommand = {second:?}\nargs = [{:?}, \"b\"]\n{second_roots}\n",
        starts_of(first),
        starts_of(second)
    );
    let user = Languages::parse(&source, Path::new("languages.toml"), &["rust"])
        .unwrap_or_else(|e| panic!("{e:?}"));
    Languages::builtin().merged(&user)
}

impl Fixture {
    /// Each server's name argument and root, sorted.
    fn server_roots(&self) -> Vec<(String, PathBuf)> {
        let mut roots: Vec<(String, PathBuf)> = self
            .lsp
            .servers
            .keys()
            .map(|key| (key.args[1].clone(), key.root.clone()))
            .collect();
        roots.sort();
        roots
    }
}

#[test]
fn a_server_with_markers_starts_in_the_nested_app_and_moves_on_reload() {
    let dir = TestDir::new("lsp-server-roots");
    for sub in ["repo/.git", "repo/app/src"] {
        fs::create_dir_all(dir.path().join(sub)).unwrap_or_else(|e| panic!("{e}"));
    }
    for file in [
        "jsconfig.json",
        "repo/Cargo.toml",
        "repo/app/jsconfig.json",
        "repo/app/b.marker",
    ] {
        fs::write(dir.path().join(file), "").unwrap_or_else(|e| panic!("{e}"));
    }
    let caps = r#"{"textDocumentSync":2}"#;
    let first = script_server(dir.path(), "a.sh", caps, ROOTED);
    let second = script_server(dir.path(), "b.sh", caps, ROOTED);
    let repo = dir.path().join("repo");
    let app = repo.join("app");
    let mut fixture = Fixture::with_servers(
        dir,
        &[
            (&first, "a", "roots = [\"jsconfig.json\"]"),
            (&second, "b", ""),
        ],
    );
    let a = fixture.open("repo/app/src/a.rs", "fn a() {}\n");
    let b = fixture.open("repo/app/src/b.rs", "fn b() {}\n");
    let c = fixture.open("repo/c.rs", "fn c() {}\n");
    fixture.until("every open", |f| {
        f.all_ready(3)
            && f.file("received-a").matches("didOpen").count() == 3
            && f.file("received-b").matches("didOpen").count() == 3
    });
    let named = |name: &str, root: &Path| (name.to_owned(), root.to_path_buf());
    assert_eq!(
        fixture.server_roots(),
        [named("a", &repo), named("a", &app), named("b", &repo)]
    );
    let mut cwd: Vec<String> = fixture.file("cwd").lines().map(str::to_owned).collect();
    cwd.sort();
    assert_eq!(
        cwd,
        [
            format!("a {}", repo.display()),
            format!("a {}", app.display()),
            format!("b {}", repo.display())
        ]
    );
    assert_eq!(fixture.starts(), 3);

    let known = rooted_languages(&first, &second, "roots = [\"jsconfig.json\"]");
    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &known);
    fixture.editor.set_languages(known);
    assert_eq!(restarted, std::slice::from_ref(&second));
    fixture.until("b in the app", |f| {
        f.all_ready(4) && f.file("received-b").matches("didOpen").count() == 6
    });
    assert_eq!(
        fixture.server_roots(),
        [
            named("a", &repo),
            named("a", &app),
            named("b", &repo),
            named("b", &app)
        ]
    );
    assert_eq!(fixture.starts(), 4);

    let unknown = rooted_languages(&first, &second, "roots = [\"b.marker\"]");
    let restarted = fixture
        .lsp
        .reconfigure(&mut fixture.editor, &fixture.workers, &unknown);
    fixture.editor.set_languages(unknown);
    assert_eq!(restarted, Vec::<String>::new());
    fixture.until("the documents found again", |f| {
        f.all_ready(4)
            && [a, b, c]
                .iter()
                .all(|doc| f.lsp.documents.get(doc).is_some_and(Doc::open))
    });
    assert_eq!(
        fixture.server_roots(),
        [
            named("a", &repo),
            named("a", &app),
            named("b", &repo),
            named("b", &app)
        ]
    );
}

#[test]
fn places_in_missing_files_are_dropped() {
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  id_of
  a=$(cat "$dir/uri_a")
  case "$body" in
    *'"textDocument/definition"'*) answer '[{"uri":"file:///nonexistent/x.ts","range":{"start":{"line":3,"character":0},"end":{"line":3,"character":1}}}]' ;;
    *'"textDocument/references"'*) answer '[{"uri":"file:///nonexistent/x.ts","range":{"start":{"line":3,"character":0},"end":{"line":3,"character":1}}},{"uri":"'"$a"'","range":{"start":{"line":1,"character":0},"end":{"line":1,"character":1}}}]' ;;
  esac
done
"#;
    let mut fixture = Fixture::navigating("lsp-goto-missing", rest);
    fixture.tell("uri_a", "a.rs");
    let doc = fixture.open("a.rs", "fn b() {}\nb();\n");
    fixture.until("the server", |f| f.navigable(doc));
    fixture.at(10);
    fixture.run("goto_definition");
    fixture.until("the message", |f| f.editor.message().is_some());
    assert_eq!(fixture.editor.message(), Some("no definition found"));
    fixture.run("goto_references");
    fixture.until("the picker", |f| f.editor.picker().is_some());
    assert_eq!(fixture.picker_labels(), ["a.rs:2:1  b();"]);
}

const BALANCE: &str = "<template>
  <div>
    <UserBalance />
    <Divider />
  </div>
</template>

<script>
import UserBalance from '../user-balance';
import { Divider } from '@/shared/ui/divider';

export default {
  components: { UserBalance, Divider },
};
</script>
";

/// A Vue project laid out like the probed Vue 2 one, its `vue` language
/// served by a stand-in that answers every definition with the reply in
/// the file `reply`, `"result":…` or `"error":…`, the document's URI
/// written for `$doc`.
fn vue_fixture(name: &str, reply: &str) -> Fixture {
    let dir = TestDir::new(name);
    let root = dir.path();
    let rest = r#"
dir=$(dirname "$0")
while recv; do
  id_of
  case "$body" in
    *'"textDocument/definition"'*)
      doc=$(cat "$dir/uri_doc")
      reply=$(sed "s|\$doc|$doc|g" "$dir/reply")
      send '{"jsonrpc":"2.0","id":'"$id"','"$reply"'}' ;;
  esac
done
"#;
    let script = script_server(root, "vls.sh", NAVIGATING, rest);
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|e| panic!("{e}"));
        }
        fs::write(path, text).unwrap_or_else(|e| panic!("{e}"));
    };
    write("package.json", "{}\n");
    write(
        "jsconfig.json",
        "{\n  // aliases\n  \"compilerOptions\": { \"paths\": { \"@/*\": [\"src/*\"] } }\n}\n",
    );
    write("src/features/ui/user-balance/index.vue", "<template />\n");
    write(
        "src/shared/ui/divider/index.js",
        "export { default as Divider } from './divider';\n",
    );
    write("src/shared/ui/divider/divider/index.vue", "<template />\n");
    write("src/other.js", "export const other = 1;\n");
    write("reply", reply);
    let starts = root.join("starts").display().to_string();
    let source = format!(
        "[[language]]\nname = \"vue\"\ngrammar = \"vue\"\nfile-types = [\"vue\"]\nroots = [\"package.json\"]\n[language.language-server]\ncommand = {script:?}\nargs = [{starts:?}]\n"
    );
    let user = Languages::parse(&source, Path::new("languages.toml"), &["vue"])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut fixture = Fixture::with_command(dir, &script);
    fixture
        .editor
        .set_languages(Languages::builtin().merged(&user));
    fixture.tell("uri_doc", "src/features/ui/balance/index.vue");
    fixture
}

/// The file go to definition lands in, asked at the `nth` `needle` of
/// `BALANCE` with the server replying `reply`.
fn vue_definition(name: &str, reply: &str, needle: &str, nth: usize) -> PathBuf {
    let mut fixture = vue_fixture(name, reply);
    let doc = fixture.open("src/features/ui/balance/index.vue", BALANCE);
    fixture.until("the server", |f| f.navigable(doc));
    let at = BALANCE
        .match_indices(needle)
        .nth(nth)
        .map_or_else(|| panic!("no {needle:?}"), |(at, _)| at + 1);
    fixture.at(at);
    fixture.run("goto_definition");
    fixture.until("the jump", |f| {
        f.editor.focused_view().document() != doc || f.editor.message().is_some()
    });
    assert_eq!(fixture.editor.message(), None);
    let landed = fixture.editor.focused_view().document();
    let path = fixture
        .editor
        .document(landed)
        .ok()
        .and_then(|d| d.path().map(Path::to_path_buf))
        .unwrap_or_default();
    path.strip_prefix(fixture.dir.path())
        .map(Path::to_path_buf)
        .unwrap_or(path)
}

#[test]
fn a_vue_tag_answered_with_a_virtual_file_reaches_its_component() {
    let reply = r#""result":[{"uri":"file:///vue-temp/vue-editor-bridge.ts","range":{"start":{"line":10,"character":0},"end":{"line":10,"character":5}}}]"#;
    assert_eq!(
        vue_definition("lsp-vue-tag", reply, "UserBalance", 0),
        Path::new("src/features/ui/user-balance/index.vue")
    );
}

#[test]
fn a_vue_name_answered_with_its_import_reaches_the_component_through_a_barrel() {
    let reply = r#""result":[{"uri":"$doc","range":{"start":{"line":9,"character":9},"end":{"line":9,"character":16}}}]"#;
    assert_eq!(
        vue_definition("lsp-vue-binding", reply, "Divider", 2),
        Path::new("src/shared/ui/divider/divider/index.vue")
    );
}

#[test]
fn a_vue_import_path_the_server_fails_on_reaches_its_folder() {
    let reply = r#""error":{"code":-32603,"message":"Cannot read properties of undefined"}"#;
    assert_eq!(
        vue_definition("lsp-vue-path", reply, "../user-balance", 0),
        Path::new("src/features/ui/user-balance/index.vue")
    );
}

#[test]
fn a_vue_definition_the_server_answers_elsewhere_is_kept() {
    let reply = r#""result":[{"uri":"$other","range":{"start":{"line":0,"character":13},"end":{"line":0,"character":18}}}]"#;
    let mut fixture = vue_fixture("lsp-vue-kept", "");
    let other = fixture.uri("src/other.js");
    fs::write(
        fixture.dir.path().join("reply"),
        reply.replace("$other", &other),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let doc = fixture.open("src/features/ui/balance/index.vue", BALANCE);
    fixture.until("the server", |f| f.navigable(doc));
    fixture.at(BALANCE.find("UserBalance").unwrap_or_default() + 1);
    fixture.run("goto_definition");
    fixture.until("the jump", |f| f.editor.focused_view().document() != doc);
    let landed = fixture.editor.focused_view().document();
    assert_eq!(
        fixture
            .editor
            .document(landed)
            .ok()
            .and_then(|d| d.path().map(Path::to_path_buf)),
        Some(fixture.dir.path().join("src/other.js"))
    );
    assert_eq!(
        fixture.editor.focused_view().selection().primary().from(),
        13
    );
}

/// A server whose definitions wait for the file `go`, and one that
/// crashes on them while the file `crash` is there.
const HELD: &str = r#"
dir=$(dirname "$0")
while recv; do
  id_of
  case "$body" in
    *'"textDocument/definition"'*)
      [ -e "$dir/crash" ] && exit 1
      [ -e "$dir/go" ] && answer '[]' ;;
  esac
done
"#;

/// A fixture over `HELD` with `a.rs` open, and what its loader says once
/// the server started.
fn held(name: &str) -> (Fixture, Recorder) {
    let (loader, recorder) = Recorder::new();
    let mut fixture = Fixture::navigating(name, HELD);
    fixture.lsp.set_loader(loader);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the server", |f| f.navigable(doc));
    assert_eq!(recorder.said(), ["starting server.sh"]);
    assert_eq!(recorder.running(), Vec::<String>::new());
    (fixture, recorder)
}

const DEFINITION: &str = "server.sh: definition";

#[test]
fn a_definition_shows_until_its_answer_and_a_newer_one_replaces_it() {
    let (mut fixture, recorder) = held("lsp-shown");
    fixture.at(3);
    fixture.run("goto_definition");
    assert_eq!(recorder.running(), [DEFINITION]);
    fixture.run("goto_definition");
    assert_eq!(recorder.running(), [DEFINITION], "the older one ended");
    assert_eq!(recorder.started(), 3);
    fs::write(fixture.dir.path().join("go"), "").unwrap_or_else(|e| panic!("{e}"));
    fixture.run("goto_definition");
    let ended = recorder.clone();
    fixture.until("the answer", move |_| ended.running().is_empty());
}

#[test]
fn a_crash_ends_what_a_server_was_asked() {
    let (mut fixture, recorder) = held("lsp-shown-crash");
    fs::write(fixture.dir.path().join("crash"), "").unwrap_or_else(|e| panic!("{e}"));
    fixture.at(3);
    fixture.run("goto_definition");
    fixture.until("the crash", Fixture::waiting);
    let ended = recorder.clone();
    fixture.until("the end", move |_| ended.running().is_empty());
}

#[test]
fn a_restart_ends_what_the_old_server_was_asked() {
    let (mut fixture, recorder) = held("lsp-shown-restart");
    fixture.at(3);
    fixture.run("goto_definition");
    assert_eq!(recorder.running(), [DEFINITION]);
    fixture
        .editor
        .run_typed("lsp-restart", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    let ended = recorder.clone();
    fixture.until("the end", move |_| ended.running().is_empty());
    assert_eq!(
        recorder.said().last().map(String::as_str),
        Some("starting server.sh")
    );
}

#[test]
fn two_servers_asked_show_as_one_naming_the_one_still_out() {
    let (loader, recorder) = Recorder::new();
    let dir = TestDir::new("lsp-shown-two");
    let caps = r#"{"textDocumentSync":2,"definitionProvider":true}"#;
    let answering = |answer: &str| {
        format!(
            r#"
dir=$(dirname "$0")
while recv; do
  id_of
  case "$body" in
    *'"textDocument/definition"'*) {answer} ;;
  esac
done
"#
        )
    };
    let first = script_server(dir.path(), "a.sh", caps, &answering("answer '[]'"));
    let wait = "while [ ! -e \"$dir/go\" ]; do sleep 0.02; done; answer '[]'";
    let second = script_server(dir.path(), "b.sh", caps, &answering(wait));
    let mut fixture = Fixture::with_servers(dir, &[(&first, "a", ""), (&second, "b", "")]);
    fixture.lsp.set_loader(loader);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("both servers", |f| {
        f.all_ready(2)
            && f.lsp
                .documents
                .get(&doc)
                .is_some_and(|doc| doc.servers.iter().all(|attached| attached.open))
    });
    assert!(
        recorder.said().contains(&"starting a.sh, b.sh".to_owned()),
        "{:?}",
        recorder.said()
    );
    assert_eq!(recorder.started(), 1, "one entry for both");
    assert_eq!(recorder.running(), Vec::<String>::new());

    fixture.at(3);
    fixture.run("goto_definition");
    assert_eq!(recorder.running(), ["a.sh: definition"]);
    let named = recorder.clone();
    fixture.until("the second named", move |_| {
        named.running() == ["b.sh: definition"]
    });
    fs::write(fixture.dir.path().join("go"), "").unwrap_or_else(|e| panic!("{e}"));
    let ended = recorder.clone();
    fixture.until("the end", move |_| ended.running().is_empty());
    assert_eq!(recorder.started(), 2, "one question, one loader");
}

/// A server that begins `Loading` once it is told of a document, ends it
/// as the document is saved, or crashes then while the file `crash` is
/// there, and answers no definition.
const LOADING: &str = r#"
dir=$(dirname "$0")
say() { send '{"jsonrpc":"2.0","method":"$/progress","params":{"token":"t","value":'"$1"'}}'; }
while recv; do
  case "$body" in
    *'"textDocument/didOpen"'*)
      say '{"kind":"begin","title":"dropped"}'
      send '{"jsonrpc":"2.0","id":90,"method":"window/workDoneProgress/create","params":{"token":"t"}}'
      say '{"kind":"begin","title":"Loading"}'
      say '{"kind":"report","percentage":45}' ;;
    *'"textDocument/didSave"'*)
      [ -e "$dir/crash" ] && exit 1
      say '{"kind":"end"}' ;;
  esac
done
"#;

/// A fixture over `LOADING` showing its work.
fn loading(name: &str) -> (Fixture, Recorder, DocumentId) {
    let (loader, recorder) = Recorder::new();
    let mut fixture = Fixture::navigating(name, LOADING);
    fixture.lsp.set_loader(loader);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    let shown = recorder.clone();
    fixture.until("the work", move |_| shown.running() == ["Loading  45%"]);
    (fixture, recorder, doc)
}

fn saved(fixture: &mut Fixture, document: DocumentId) {
    let request = Request::DidSave { document };
    fixture
        .lsp
        .request(&mut fixture.editor, &fixture.workers, request);
}

fn until_nothing(fixture: &mut Fixture, recorder: &Recorder) {
    let ended = recorder.clone();
    fixture.until("the end", move |_| ended.running().is_empty());
}

#[test]
fn work_of_a_server_shows_until_its_end() {
    let (mut fixture, recorder, doc) = loading("lsp-progress");
    assert!(!recorder.said().contains(&"dropped".to_owned()));
    saved(&mut fixture, doc);
    until_nothing(&mut fixture, &recorder);
    assert!(fixture.ready(), "the server still runs");
}

#[test]
fn a_crash_ends_the_work_of_a_server() {
    let (mut fixture, recorder, doc) = loading("lsp-progress-crash");
    fs::write(fixture.dir.path().join("crash"), "").unwrap_or_else(|e| panic!("{e}"));
    saved(&mut fixture, doc);
    until_nothing(&mut fixture, &recorder);
    fixture.until("the crash", Fixture::waiting);
}

#[test]
fn a_restart_ends_the_work_of_the_old_server() {
    let (mut fixture, recorder, _) = loading("lsp-progress-restart");
    fixture
        .editor
        .run_typed("lsp-restart", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    let again = recorder.clone();
    fixture.until("the new server's work", move |_| {
        let begun = again
            .said()
            .iter()
            .filter(|said| *said == "Loading")
            .count();
        begun == 2 && again.running() == ["Loading  45%"]
    });
}

#[test]
fn stopping_every_server_ends_their_work() {
    let (mut fixture, recorder, _) = loading("lsp-progress-stop");
    fixture.lsp.stop_all(&mut fixture.editor);
    until_nothing(&mut fixture, &recorder);
}

#[test]
fn a_request_is_shown_with_the_work_of_its_documents_other_server() {
    let (loader, recorder) = Recorder::new();
    let dir = TestDir::new("lsp-progress-other");
    let silent = "while recv; do :; done\n";
    let caps = r#"{"textDocumentSync":2,"definitionProvider":true}"#;
    let asked = script_server(dir.path(), "a.sh", caps, silent);
    let loads = script_server(dir.path(), "b.sh", r#"{"textDocumentSync":2}"#, LOADING);
    let mut fixture = Fixture::with_servers(dir, &[(&asked, "a", ""), (&loads, "b", "")]);
    fixture.lsp.set_loader(loader);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the first server", |f| f.navigable(doc));
    let shown = recorder.clone();
    fixture.until("the work", move |_| shown.running() == ["Loading  45%"]);
    fixture.at(3);
    fixture.run("goto_definition");
    assert_eq!(recorder.running(), ["Loading  45%", DEFINITION_A]);

    let label = |recorder: &Recorder| {
        let mut editor = Editor::new();
        recorder.apply(&mut editor);
        editor.tick_activities(Instant::now() + querion_editor::LOADER_DELAY);
        editor
            .loader()
            .map(|loader| (loader.label.clone(), loader.others))
    };
    assert_eq!(
        label(&recorder),
        Some(("definition: Loading  45%".to_owned(), 0))
    );
    saved(&mut fixture, doc);
    let ended = recorder.clone();
    fixture.until("the work's end", move |_| ended.running() == [DEFINITION_A]);
    assert_eq!(label(&recorder), Some((DEFINITION_A.to_owned(), 0)));
}

const DEFINITION_A: &str = "a.sh: definition";

const LARAVEL: &str = r#"
dir=$(dirname "$0")
echo "$2 $PWD" >> "$dir/cwd"
while recv; do
  printf '%s\n' "$body" >> "$dir/received-$2"
  id_of
  case "$body" in
    *'"method":"laravel/data"'*) answer '[{"uri":"/"}]' ;;
    *'"method":"shutdown"'*) answer null ;;
    *'"method":"exit"'*) exit 0 ;;
  esac
done
"#;

/// Gives the server named `b` a `phpCommand` naming how often its root
/// was asked, kept until forgotten.
#[derive(Default)]
struct Counted {
    asked: Mutex<BTreeMap<PathBuf, usize>>,
    kept: Mutex<BTreeMap<PathBuf, usize>>,
}

impl RootOptions for Counted {
    fn wants(&self, server: &LanguageServer) -> bool {
        server.args.get(1).is_some_and(|name| name == "b")
    }

    fn options(
        &self,
        _: &LanguageServer,
        root: &Path,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        let mut kept = self
            .kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let times = *kept.entry(root.to_path_buf()).or_insert_with(|| {
            let mut asked = self
                .asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let times = asked.entry(root.to_path_buf()).or_default();
            *times += 1;
            *times
        });
        let mut options = serde_json::Map::new();
        options.insert("phpCommand".to_owned(), serde_json::json!(["php", times]));
        Some(options)
    }

    fn forget(&self, root: &Path) {
        self.kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(root);
    }
}

impl Fixture {
    /// Each server's name argument, root and options, sorted.
    fn server_options(&self) -> Vec<(String, PathBuf, Option<String>)> {
        let mut servers: Vec<(String, PathBuf, Option<String>)> = self
            .lsp
            .servers
            .keys()
            .map(|key| (key.args[1].clone(), key.root.clone(), key.options.clone()))
            .collect();
        servers.sort();
        servers
    }
}

fn laravel_dirs(dir: &TestDir) -> (PathBuf, PathBuf) {
    for sub in ["shop/.git", "plain/.git"] {
        fs::create_dir_all(dir.path().join(sub)).unwrap_or_else(|e| panic!("{e}"));
    }
    fs::write(dir.path().join("shop/artisan"), "").unwrap_or_else(|e| panic!("{e}"));
    (dir.path().join("shop"), dir.path().join("plain"))
}

#[test]
fn a_server_whose_roots_are_required_runs_only_where_its_marker_is() {
    let dir = TestDir::new("lsp-roots-required");
    let (shop, plain) = laravel_dirs(&dir);
    let caps = r#"{"textDocumentSync":2}"#;
    let first = script_server(dir.path(), "a.sh", caps, ROOTED);
    let second = script_server(dir.path(), "b.sh", caps, ROOTED);
    let mut fixture = Fixture::with_servers(
        dir,
        &[
            (&first, "a", ""),
            (&second, "b", "roots = [\"artisan\"]\nroots-required = true"),
        ],
    );
    fixture.open("shop/a.rs", "fn a() {}\n");
    fixture.open("plain/b.rs", "fn b() {}\n");
    fixture.until("every open", |f| {
        f.all_ready(3)
            && f.file("received-a").matches("didOpen").count() == 2
            && f.file("received-b").matches("didOpen").count() == 1
    });
    let named = |name: &str, root: &Path| (name.to_owned(), root.to_path_buf());
    assert_eq!(
        fixture.server_roots(),
        [named("a", &plain), named("a", &shop), named("b", &shop)]
    );
}

#[test]
fn root_options_reach_the_server_and_are_asked_again_on_restart() {
    let dir = TestDir::new("lsp-root-options");
    let (shop, _) = laravel_dirs(&dir);
    let caps = r#"{"textDocumentSync":2}"#;
    let first = script_server(dir.path(), "a.sh", caps, ROOTED);
    let second = script_server(dir.path(), "b.sh", caps, ROOTED);
    let mut fixture = Fixture::with_servers(
        dir,
        &[
            (&first, "a", ""),
            (&second, "b", "roots = [\"artisan\"]\nroots-required = true"),
        ],
    );
    let counted = Arc::new(Counted::default());
    fixture
        .lsp
        .set_root_options(Some(Arc::clone(&counted) as Arc<dyn RootOptions>));
    let a = fixture.open("shop/a.rs", "fn a() {}\n");
    fixture.open("shop/b.rs", "fn b() {}\n");
    fixture.until("every open", |f| {
        f.all_ready(2) && f.file("received-b").matches("didOpen").count() == 2
    });
    let options = |times: usize| Some(format!(r#"{{"phpCommand":["php",{times}]}}"#));
    assert_eq!(
        fixture.server_options(),
        [
            ("a".to_owned(), shop.clone(), None),
            ("b".to_owned(), shop.clone(), options(1))
        ]
    );
    let restart = Request::RestartLanguageServer { document: a };
    fixture
        .lsp
        .request(&mut fixture.editor, &fixture.workers, restart);
    fixture.until("both found again", |f| {
        f.all_ready(2)
            && f.file("received-b").matches("didOpen").count() == 4
            && f.server_options().get(1).is_some_and(|b| b.2 == options(2))
    });
    assert_eq!(
        fixture.server_options(),
        [
            ("a".to_owned(), shop.clone(), None),
            ("b".to_owned(), shop.clone(), options(2))
        ]
    );
    assert_eq!(fixture.starts(), 4);
    assert_eq!(
        fixture.editor.message(),
        Some(format!("restarting {second}, {first}").as_str())
    );
}

type RawAnswer = (PathBuf, Result<RawJson, String>);

#[test]
fn a_raw_request_goes_to_the_wanted_server_and_hands_on_its_answer() {
    let dir = TestDir::new("lsp-raw-request");
    let (_, _) = laravel_dirs(&dir);
    let caps = r#"{"textDocumentSync":2}"#;
    let first = script_server(dir.path(), "a.sh", caps, LARAVEL);
    let second = script_server(dir.path(), "b.sh", caps, LARAVEL);
    let mut fixture = Fixture::with_servers(dir, &[(&first, "a", ""), (&second, "b", "")]);
    let doc = fixture.open("shop/a.rs", "fn a() {}\n");
    fixture.until("both ready", |f| f.all_ready(2));
    let answer: Arc<Mutex<Option<RawAnswer>>> = Arc::default();
    let kept = Arc::clone(&answer);
    let sent = fixture.lsp.request_raw(
        doc,
        |server| server.args.get(1).is_some_and(|name| name == "b"),
        "laravel/data",
        serde_json::json!({"name": "routes"}),
        Box::new(move |_, root, result| {
            *kept
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some((root.to_path_buf(), result));
        }),
    );
    assert_eq!(sent, Ok(()));
    fixture.until("the answer", |_| {
        answer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    });
    let got = answer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    assert_eq!(
        got.map(|(_, result)| result),
        Some(Ok(RawJson(r#"[{"uri":"/"}]"#.to_owned())))
    );
    assert!(
        fixture
            .file("received-b")
            .contains(r#""method":"laravel/data","params":{"name":"routes"}"#)
    );
    assert!(!fixture.file("received-a").contains("laravel/data"));
    let none = fixture.lsp.request_raw(
        doc,
        |server| server.args.get(1).is_some_and(|name| name == "c"),
        "laravel/data",
        serde_json::Value::Null,
        Box::new(|_, _, _| {}),
    );
    assert_eq!(none, Err(NO_SUCH_SERVER));
}

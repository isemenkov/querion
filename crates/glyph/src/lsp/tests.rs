use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::thread;

use glyph_config::Languages;
use glyph_editor::FileText;

use super::*;
use crate::test_dir::TestDir;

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
        let source = format!(
            "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\nroots = [\"Cargo.toml\"]\n[language.language-server]\ncommand = {command:?}\nargs = [{args}]\n"
        );
        let user = Languages::parse(&source, Path::new("languages.toml"), &["rust"])
            .unwrap_or_else(|e| panic!("{e:?}"));
        let mut editor = Editor::with_builtin_commands();
        editor.set_languages(Languages::builtin().merged(&user));
        let workers = Workers::new(2, Arc::new(|| {})).unwrap_or_else(|e| panic!("{e}"));
        Self {
            dir,
            editor,
            workers,
            lsp: Lsp::new(Groups::default()),
        }
    }

    fn open(&mut self, name: &str, text: &str) -> DocumentId {
        let path = self.dir.path().join(name);
        let doc = self
            .editor
            .open_file(path, FileText::new(Rope::from_str(text)));
        self.requests();
        doc
    }

    fn requests(&mut self) {
        for request in self.editor.take_requests() {
            self.lsp.request(&mut self.editor, &self.workers, request);
        }
    }

    /// Takes results until `done` holds.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        self.until_within(LIMIT, what, done);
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
            .map(|text| text.lines().count())
            .unwrap_or_default()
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
    let uri = glyph_lsp::uri_from_path(&path).unwrap_or_default();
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
        .map(|d| d.diagnostics().to_vec())
        .unwrap_or_default();
    assert_eq!(
        diagnostics,
        [Diagnostic {
            start: 11,
            end: 12,
            severity: Severity::Warning,
            message: "wide".to_owned(),
            source: Some("fake".to_owned()),
            code: None,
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
    let tx = glyph_core::Transaction::new(
        glyph_core::ChangeSet::from_edits(13, [glyph_core::Edit::insert(10, "x")])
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
    let command = fixture.server().config.command.clone();
    assert_eq!(
        fixture.editor.message().map(str::to_owned),
        Some(format!("{command} stopped after 5 crashes"))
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
    let item = glyph_lsp::Diagnostic {
        range: glyph_lsp::Range {
            start: Position::new(1, 0),
            end: Position::new(1, 2),
        },
        severity: None,
        code: Some(glyph_lsp::Code::Number(7)),
        source: None,
        message: "m".to_owned(),
    };
    let converted = diagnostic(text, &item, Encoding::Utf16);
    assert_eq!(
        (
            converted.start,
            converted.end,
            converted.severity,
            converted.code
        ),
        (5, 7, Severity::Error, Some("7".to_owned()))
    );
    for (severity, expected) in [
        (glyph_lsp::Severity::Information, Severity::Info),
        (glyph_lsp::Severity::Other(9), Severity::Info),
        (glyph_lsp::Severity::Hint, Severity::Hint),
    ] {
        let item = glyph_lsp::Diagnostic {
            severity: Some(severity),
            ..item.clone()
        };
        assert_eq!(diagnostic(text, &item, Encoding::Utf16).severity, expected);
    }
}

#[test]
fn editor_changes_become_lsp_ranges() {
    let change = TextChange {
        start: glyph_core::position::LineCol::new(1, 2),
        end: glyph_core::position::LineCol::new(3, usize::MAX),
        text: "x".to_owned(),
    };
    assert_eq!(
        lsp_change(change),
        glyph_lsp::TextChange {
            range: Some(glyph_lsp::Range {
                start: Position::new(1, 2),
                end: Position::new(3, u32::MAX),
            }),
            text: "x".to_owned(),
        }
    );
}

/// Run by hand with `cargo nextest run -p glyph --run-ignored only
/// rust_analyzer`; needs `rust-analyzer` and `rust-src` in the toolchain.
/// The error comes from `cargo check` too, which rust-analyzer runs
/// again only on save, so the fix is saved.
#[test]
#[ignore = "needs rust-analyzer"]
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
    let mut fixture = Fixture::with_args(dir, "rust-analyzer", "");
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
    let errors: Vec<(usize, usize)> = fixture
        .editor
        .document(doc)
        .map(|d| {
            d.diagnostics()
                .iter()
                .filter(|item| item.severity == Severity::Error)
                .map(|item| (item.start, item.end))
                .collect()
        })
        .unwrap_or_default();
    assert!(errors.contains(&(quote, quote + 3)), "{errors:?}");
    let view = fixture.editor.focused();
    let fix = glyph_core::Transaction::new(
        glyph_core::ChangeSet::from_edits(
            text.chars().count(),
            [glyph_core::Edit::replace(quote, quote + 3, "1")],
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
        Duration::from_secs(60),
        "the error to clear after a save",
        |f| !has_error(f),
    );
    let started = Instant::now();
    fixture.lsp.shutdown();
    fixture.until("the exit", |f| !f.lsp.running());
    assert!(
        started.elapsed() < Duration::from_millis(1100),
        "{:?}",
        started.elapsed()
    );
}

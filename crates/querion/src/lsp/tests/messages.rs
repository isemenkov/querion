//! What the servers' failures, messages and states show.

use querion_editor::{Invocation, KeyPress, Mode};

use super::*;

fn press(fixture: &mut Fixture, key: &str) {
    let press = KeyPress {
        key: querion_config::Key::parse(key).unwrap_or_else(|e| panic!("{e}")),
        fallback: None,
        text: (key.chars().count() == 1).then(|| key.to_owned()),
    };
    fixture
        .editor
        .key(&press, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
}

/// Runs `command` and gives what it says once something is said.
fn said(fixture: &mut Fixture, command: &str) -> String {
    press(fixture, "esc");
    fixture.run(command);
    fixture.until(command, |f| f.editor.message().is_some());
    fixture.editor.message().unwrap_or_default().to_owned()
}

/// The kept messages, newest first: server, level, text.
fn kept(fixture: &Fixture) -> Vec<(String, MessageLevel, String)> {
    fixture
        .editor
        .server_messages()
        .newest_first()
        .map(|(server, _, message)| (server.to_owned(), message.level, message.text.clone()))
        .collect()
}

fn write(fixture: &Fixture, name: &str, text: &str) {
    fs::write(fixture.dir.path().join(name), text).unwrap_or_else(|e| panic!("{e}"));
}

/// A server of its own script in `dir`, without the prelude's answer to
/// `initialize`.
fn bare_server(dir: &TestDir, rest: &str) -> String {
    let start = PRELUDE.split("\nsend '").next().unwrap_or_default();
    let script = dir.path().join("server.sh");
    fs::write(&script, format!("{start}\n{rest}")).unwrap_or_else(|e| panic!("{e}"));
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    script.display().to_string()
}

/// Answers each definition with the file `reply-<name>`: `"result":…`,
/// `"error":…`, or `exit`.
const REPLYING: &str = r#"
dir=$(dirname "$0")
while recv; do
  id_of
  case "$body" in
    *'"textDocument/definition"'*)
      reply=$(cat "$dir/reply-$2")
      [ "$reply" = exit ] && exit 1
      send '{"jsonrpc":"2.0","id":'"$id"','"$reply"'}' ;;
  esac
done
"#;

const EMPTY: &str = r#""result":[]"#;

fn error(code: i64, message: &str) -> String {
    format!(r#""error":{{"code":{code},"message":"{message}"}}"#)
}

/// Two servers over `REPLYING`, `a.sh` first.
fn replying(name: &str) -> (Fixture, DocumentId) {
    let dir = TestDir::new(name);
    let caps = r#"{"textDocumentSync":2,"definitionProvider":true}"#;
    let first = script_server(dir.path(), "a.sh", caps, REPLYING);
    let second = script_server(dir.path(), "b.sh", caps, REPLYING);
    let mut fixture = Fixture::with_servers(dir, &[(&first, "a", ""), (&second, "b", "")]);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("both servers", |f| {
        f.all_ready(2)
            && f.lsp
                .documents
                .get(&doc)
                .is_some_and(|doc| doc.servers.iter().all(|attached| attached.open))
    });
    (fixture, doc)
}

#[test]
fn among_two_servers_a_result_wins_then_the_first_error_then_empty() {
    let (mut fixture, doc) = replying("lsp-settle");
    let broken = error(-32603, "broken\\nat x");
    let changed = error(-32801, "changed");
    let cancelled = error(-32800, "cancelled");
    fixture.at(3);
    for (a, b, expected) in [
        (EMPTY, EMPTY, "no definition found"),
        (EMPTY, &*broken, "b.sh: definition failed: broken"),
        (&*broken, EMPTY, "a.sh: definition failed: broken"),
        (&*broken, &*changed, "a.sh: definition failed: broken"),
        (
            &*changed,
            EMPTY,
            "a.sh dropped the request, the text changed",
        ),
        (EMPTY, &*cancelled, "b.sh cancelled the request"),
    ] {
        write(&fixture, "reply-a", a);
        write(&fixture, "reply-b", b);
        assert_eq!(said(&mut fixture, "goto_definition"), expected, "{a} {b}");
    }
    assert!(fixture.editor.server_trouble(doc));
    press(&mut fixture, "esc");
    fixture
        .editor
        .run("lsp_messages", Invocation::new(Instant::now()))
        .unwrap_or_else(|e| panic!("{e}"));
    press(&mut fixture, "esc");
    assert!(!fixture.editor.server_trouble(doc));

    let uri = fixture.uri("a.rs");
    let place = format!(
        r#""result":[{{"uri":"{uri}","range":{{"start":{{"line":0,"character":5}},"end":{{"line":0,"character":6}}}}}}]"#
    );
    write(&fixture, "reply-a", &broken);
    write(&fixture, "reply-b", &place);
    let before = kept(&fixture).len();
    fixture.run("goto_definition");
    fixture.until("the jump", |f| {
        f.editor.focused_view().selection().primary().from() == 5
    });
    assert_eq!(fixture.editor.message(), None, "the user got an answer");
    assert!(!fixture.editor.server_trouble(doc));
    assert_eq!(
        kept(&fixture).first(),
        Some(&(
            "a.sh".to_owned(),
            MessageLevel::Error,
            "definition failed: broken\nat x".to_owned()
        ))
    );
    assert!(kept(&fixture).len() > before);

    write(&fixture, "reply-a", "exit");
    write(&fixture, "reply-b", EMPTY);
    fixture.at(3);
    press(&mut fixture, "esc");
    fixture.run("goto_definition");
    fixture.until("the ended server", |f| {
        f.editor.message() == Some("a.sh ended before answering")
    });
}

/// A server that ends when it is asked anything.
const ENDING: &str = r#"
while recv; do
  id_of
  case "$body" in
    *'"method":"initialize"'*) ;;
    *'"id"'*) exit 1 ;;
  esac
done
"#;

#[test]
fn every_request_of_a_server_that_ends_is_answered_once() {
    for command in [
        "goto_definition",
        "goto_references",
        "code_action",
        "format",
        "rename_symbol",
        "hover",
    ] {
        let mut fixture = if command == "hover" {
            Fixture::featured("lsp-ends", ENDING)
        } else {
            Fixture::navigating("lsp-ends", ENDING)
        };
        let doc = fixture.open("a.rs", "fn a() {}\n");
        fixture.until("the server", |f| {
            f.lsp.documents.get(&doc).is_some_and(Doc::open)
        });
        fixture.at(3);
        fixture.run(command);
        if command == "rename_symbol" {
            press(&mut fixture, "z");
            press(&mut fixture, "ret");
        }
        fixture.until(command, |f| f.editor.message().is_some());
        assert_eq!(
            fixture.editor.message(),
            Some("server.sh ended before answering"),
            "{command}"
        );
        press(&mut fixture, "esc");
        fixture.until("the crash", Fixture::waiting);
        assert_ne!(
            fixture.editor.message(),
            Some("server.sh ended before answering"),
            "{command} is answered once"
        );
        assert!(fixture.editor.server_trouble(doc));
        let again = said(&mut fixture, "goto_definition");
        assert_eq!(again, "server.sh crashed, starting again in 1 s");
    }
}

#[test]
fn a_request_that_cannot_be_sent_is_answered_at_once() {
    let (mut fixture, _) = held("lsp-unsent");
    let (commands, received) = channel::unbounded();
    drop(received);
    for server in fixture.lsp.servers.values_mut() {
        server.state = State::Running {
            commands: commands.clone(),
            ready: Some((Encoding::Utf16, Sync::Incremental)),
        };
    }
    fixture.at(3);
    for command in ["goto_definition", "format", "code_action"] {
        press(&mut fixture, "esc");
        fixture.run(command);
        assert_eq!(
            fixture.editor.message(),
            Some("server.sh ended before answering"),
            "{command}"
        );
    }
}

#[test]
fn a_restart_answers_what_the_old_server_was_asked() {
    let (mut fixture, _) = held("lsp-restart-answers");
    fixture.at(3);
    fixture.run("goto_definition");
    fixture
        .editor
        .run_typed("lsp-restart", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    fixture.requests();
    assert_eq!(
        fixture
            .editor
            .message()
            .map(|text| text.starts_with("restarting ")),
        Some(true)
    );
    fixture.until("the answer", |f| {
        f.editor.message() == Some("server.sh ended before answering")
    });
}

#[test]
fn leaving_a_project_answers_nothing() {
    let (mut fixture, _) = held("lsp-left");
    fixture.at(3);
    fixture.run("goto_definition");
    fixture.editor.leave_project();
    fixture.requests();
    let before = kept(&fixture);
    fixture.lsp.stop_all(&mut fixture.editor);
    fixture.wait(Duration::from_millis(300), |f| f.editor.message().is_some());
    assert_eq!(fixture.editor.message(), None);
    assert_eq!(kept(&fixture), before);
    assert!(fixture.editor.picker().is_none());
}

#[test]
fn a_crash_is_kept_with_what_the_server_wrote_and_its_restart_clears_the_mark() {
    let rest = r#"
dir=$(dirname "$0")
if [ ! -e "$dir/well" ]; then
  printf 'first\nno \033[31mmodule\377\n' >&2
  exit 3
fi
while recv; do :; done
"#;
    let mut fixture = Fixture::new("lsp-stderr", rest);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the crash", Fixture::waiting);
    assert_eq!(
        fixture.editor.message(),
        Some("server.sh crashed (exit status: 3), starting again in 1 s")
    );
    assert_eq!(
        kept(&fixture),
        [(
            "server.sh".to_owned(),
            MessageLevel::Error,
            "crashed (exit status: 3), starting again in 1 s\n\nfirst\nno module\u{fffd}"
                .to_owned()
        )]
    );
    assert!(fixture.editor.server_trouble(doc));
    write(&fixture, "well", "");
    let due = fixture.lsp.deadline().unwrap_or_else(Instant::now);
    fixture.lsp.tick(&mut fixture.editor, &fixture.workers, due);
    assert!(fixture.editor.server_trouble(doc), "until it runs again");
    fixture.until("the restart", Fixture::ready);
    assert!(!fixture.editor.server_trouble(doc));
}

#[test]
fn a_refused_start_says_why_with_what_the_server_wrote() {
    let dir = TestDir::new("lsp-refused");
    let script = bare_server(
        &dir,
        r#"
printf 'cannot find typescript\n' >&2
recv
sleep 0.1
send '{"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":"no typescript\nat x"}}'
while recv; do :; done
"#,
    );
    let mut fixture = Fixture::with_command(dir, &script);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the refusal", |f| f.editor.message().is_some());
    let expected = "server.sh failed to start: no typescript";
    assert_eq!(fixture.editor.message(), Some(expected));
    assert_eq!(
        kept(&fixture),
        [(
            "server.sh".to_owned(),
            MessageLevel::Error,
            "failed to start: no typescript\nat x\n\ncannot find typescript".to_owned()
        )]
    );
    assert!(fixture.editor.server_trouble(doc));
    assert_eq!(said(&mut fixture, "goto_definition"), expected);
}

#[test]
fn a_missing_server_is_named_by_go_to() {
    let dir = TestDir::new("lsp-missing-said");
    let command = dir.path().join("no-such-server").display().to_string();
    let mut fixture = Fixture::with_command(dir, &command);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the missing command", |f| f.editor.message().is_some());
    assert!(fixture.editor.server_trouble(doc));
    let expected = format!("{command} not found");
    assert_eq!(said(&mut fixture, "goto_definition"), expected);
    assert_eq!(said(&mut fixture, "hover"), expected);
}

#[test]
fn a_starting_server_is_named_by_go_to() {
    let dir = TestDir::new("lsp-starting-said");
    let script = bare_server(&dir, "while recv; do :; done\n");
    let mut fixture = Fixture::with_command(dir, &script);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    fixture.until("the server", |f| !f.lsp.servers.is_empty());
    assert!(!fixture.editor.server_trouble(doc));
    assert_eq!(
        said(&mut fixture, "goto_definition"),
        "server.sh is starting"
    );
}

/// On open, says the file `say`, one message a line.
const SAYING: &str = r#"
dir=$(dirname "$0")
while recv; do
  case "$body" in
    *didOpen*) while IFS= read -r line; do send "$line"; done < "$dir/say" ;;
    *'"result":null'*) printf '%s\n' "$body" >> "$dir/received" ;;
  esac
done
"#;

fn saying(name: &str, say: &str) -> (Fixture, DocumentId) {
    let mut fixture = Fixture::new(name, SAYING);
    write(&fixture, "say", say);
    let doc = fixture.open("a.rs", "fn a() {}\n");
    (fixture, doc)
}

fn message(method: &str, kind: u32, text: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"{method}","params":{{"type":{kind},"message":"{text}"}}}}"#
    ) + "\n"
}

#[test]
fn what_a_server_shows_is_shown_and_what_it_logs_is_kept() {
    let log = [
        message("window/logMessage", 1, "a type error"),
        message("window/logMessage", 2, "old"),
        message("window/logMessage", 4, "chatter"),
        message("window/showMessage", 4, "detail"),
        message("textDocument/publishDiagnostics", 1, "undecodable"),
    ]
    .concat();
    let (mut fixture, doc) = saying("lsp-logs", &log);
    fixture.until("the messages", |f| kept(f).len() == 4);
    assert_eq!(fixture.editor.message(), None);
    assert!(!fixture.editor.server_trouble(doc));
    let texts: Vec<(MessageLevel, String)> = kept(&fixture)
        .into_iter()
        .rev()
        .map(|(_, level, text)| (level, text))
        .collect();
    assert_eq!(
        texts[..3],
        [
            (MessageLevel::Error, "a type error".to_owned()),
            (MessageLevel::Warning, "old".to_owned()),
            (MessageLevel::Log, "detail".to_owned()),
        ]
    );
    assert_eq!(texts[3].0, MessageLevel::Warning);
    assert!(
        texts[3]
            .1
            .starts_with("skipped textDocument/publishDiagnostics"),
        "{texts:?}"
    );

    for (kind, level, marks) in [
        (1, MessageLevel::Error, true),
        (2, MessageLevel::Warning, false),
        (3, MessageLevel::Info, false),
    ] {
        let say = message("window/showMessage", kind, "licence\\nmore");
        let (mut fixture, doc) = saying("lsp-shows", &say);
        fixture.until("the message", |f| f.editor.message().is_some());
        assert_eq!(fixture.editor.message(), Some("server.sh: licence"));
        assert_eq!(
            kept(&fixture),
            [("server.sh".to_owned(), level, "licence\nmore".to_owned())]
        );
        assert_eq!(fixture.editor.server_trouble(doc), marks, "{kind}");
    }
}

#[test]
fn a_message_request_is_shown_and_answered() {
    let request = r#"{"jsonrpc":"2.0","id":77,"method":"window/showMessageRequest","params":{"type":2,"message":"reload?","actions":[{"title":"Yes"}]}}"#;
    let (mut fixture, _) = saying("lsp-asks", &format!("{request}\n"));
    fixture.until("the message", |f| f.editor.message().is_some());
    assert_eq!(fixture.editor.message(), Some("server.sh: reload?"));
    fixture.until("the answer", |f| f.file("received").contains(r#""id":77"#));
}

#[test]
fn a_hover_and_an_asked_completion_say_why_they_failed() {
    let rest = r#"
while recv; do
  id_of
  case "$body" in
    *'"textDocument/completion"'*|*'"textDocument/hover"'*)
      send '{"jsonrpc":"2.0","id":'"$id"',"error":{"code":-32603,"message":"not now"}}' ;;
  esac
done
"#;
    let mut fixture = Fixture::featured("lsp-popups-fail", rest);
    let doc = fixture.open("a.rs", "ab \n");
    fixture.until("the server", |f| f.served(doc));
    fixture.until("the document", |f| {
        f.lsp.documents.get(&doc).is_some_and(Doc::open)
    });
    fixture.at(1);
    assert_eq!(
        said(&mut fixture, "hover"),
        "server.sh: hover failed: not now"
    );
    press(&mut fixture, "esc");
    fixture.editor.set_mode(Mode::Insert);
    fixture.typed(".");
    fixture.until("the automatic failure", |f| {
        kept(f)
            .iter()
            .any(|(_, _, text)| text == "completion failed: not now")
    });
    assert_eq!(fixture.editor.message(), None);
    fixture.run("completion");
    fixture.until("the asked failure", |f| f.editor.message().is_some());
    assert_eq!(
        fixture.editor.message(),
        Some("server.sh: completion failed: not now")
    );
}

#[test]
fn volar_without_a_typescript_server_says_so_once() {
    let dir = TestDir::new("lsp-no-bridge");
    let volar = script_server(dir.path(), "volar.sh", r#"{"textDocumentSync":2}"#, VOLAR);
    let mut fixture = Fixture::with_servers(dir, &[(&volar, "volar", "")]);
    let doc = fixture.open("App.rs", "<template/>\n");
    fixture.until("the message", |f| f.editor.message().is_some());
    assert_eq!(
        fixture.editor.message(),
        Some("volar.sh has no TypeScript server, script features are off")
    );
    assert!(fixture.editor.server_trouble(doc));
    press(&mut fixture, "esc");
    fixture.open("Other.rs", "<template/>\n");
    fixture.until("the second answer", |f| {
        f.file("received-volar")
            .matches("tsserver/response")
            .count()
            == 2
    });
    assert_eq!(fixture.editor.message(), None);
    assert_eq!(kept(&fixture).len(), 1);
}

#[test]
fn a_failing_bridge_says_so_once_and_volar_still_gets_null() {
    let dir = TestDir::new("lsp-bridge-fails");
    let volar = script_server(dir.path(), "volar.sh", r#"{"textDocumentSync":2}"#, VOLAR);
    let ts = script_server(
        dir.path(),
        "ts.sh",
        r#"{"textDocumentSync":2,"executeCommandProvider":{"commands":["typescript.tsserverRequest"]}}"#,
        r#"
while recv; do
  id_of
  case "$body" in
    *'"workspace/executeCommand"'*) send '{"jsonrpc":"2.0","id":'"$id"',"error":{"code":-32603,"message":"<semantic> TypeScript Server Error (6.0.3)\nundefined\nundefined"}}' ;;
  esac
done
"#,
    );
    let mut fixture = Fixture::with_servers(dir, &[(&volar, "volar", ""), (&ts, "ts", "")]);
    let doc = fixture.open("App.rs", "<template/>\n");
    fixture.until("the message", |f| f.editor.message().is_some());
    assert_eq!(
        fixture.editor.message(),
        Some("ts.sh cannot answer volar.sh: <semantic> TypeScript Server Error (6.0.3)")
    );
    assert!(fixture.editor.server_trouble(doc));
    fixture.until("the answer", |f| {
        f.file("received-volar").contains(r#""params":[[1,null]]"#)
    });
    press(&mut fixture, "esc");
    fixture.open("Other.rs", "<template/>\n");
    fixture.until("the second answer", |f| {
        f.file("received-volar")
            .matches("tsserver/response")
            .count()
            == 2
    });
    assert_eq!(fixture.editor.message(), None);
    let counts: Vec<usize> = fixture
        .editor
        .server_messages()
        .newest_first()
        .map(|(_, _, message)| message.count)
        .collect();
    assert_eq!(counts, [2]);
}

#[test]
fn a_vue_definition_neither_side_finds_says_the_error() {
    let reply = r#""error":{"code":-32603,"message":"Cannot read properties"}"#;
    let mut fixture = vue_fixture("lsp-vue-error", reply);
    let doc = fixture.open("src/features/ui/balance/index.vue", BALANCE);
    fixture.until("the server", |f| f.navigable(doc));
    fixture.at(BALANCE.find("<div>").unwrap_or_default() + 1);
    assert_eq!(
        said(&mut fixture, "goto_definition"),
        "vls.sh: definition failed: Cannot read properties"
    );
}

/// Volar asked for a definition: asks the TypeScript server, then
/// answers nothing once it got its answer.
const ASKING: &str = r#"
dir=$(dirname "$0")
while recv; do
  case "$body" in
    *'"textDocument/definition"'*)
      id_of
      printf '%s' "$id" > "$dir/asked"
      send '{"jsonrpc":"2.0","method":"tsserver/request","params":[[1,"_vue:projectInfo",{}]]}' ;;
    *'tsserver/response'*)
      id=$(cat "$dir/asked")
      answer '[]' ;;
  esac
done
"#;

#[test]
fn nothing_found_without_the_typescript_servers_help_says_why() {
    for (reply, expected) in [
        ("exit 1", "ts.sh ended before answering"),
        (
            r#"send '{"jsonrpc":"2.0","id":'"$id"',"error":{"code":-32603,"message":"no project"}}'"#,
            "ts.sh cannot answer volar.sh: no project",
        ),
        (r#"answer '{"body":{}}'"#, "no definition found"),
    ] {
        let dir = TestDir::new("lsp-unhelped");
        let caps = r#"{"textDocumentSync":2,"definitionProvider":true,"executeCommandProvider":{"commands":["typescript.tsserverRequest"]}}"#;
        let ts = format!(
            r#"
while recv; do
  id_of
  case "$body" in
    *'"textDocument/definition"'*) answer '[]' ;;
    *'"workspace/executeCommand"'*) {reply} ;;
  esac
done
"#
        );
        let volar = r#"{"textDocumentSync":2,"definitionProvider":true}"#;
        let volar = script_server(dir.path(), "volar.sh", volar, ASKING);
        let ts = script_server(dir.path(), "ts.sh", caps, &ts);
        let mut fixture = Fixture::with_servers(dir, &[(&volar, "volar", ""), (&ts, "ts", "")]);
        let doc = fixture.open("App.rs", "<template/>\n");
        fixture.until("both servers", |f| {
            f.all_ready(2)
                && f.lsp
                    .documents
                    .get(&doc)
                    .is_some_and(|doc| doc.servers.iter().all(|attached| attached.open))
        });
        fixture.run("goto_definition");
        fixture.until(expected, |f| f.editor.message() == Some(expected));
    }
}

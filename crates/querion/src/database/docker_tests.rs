use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver};

use querion_config::docker::Docker as Configured;
use querion_config::{CommitMode, Server as Configured_};
use querion_db_protocol::{Access, RunId, Server, Sql};

use super::*;
use crate::test_dir::TestDir;

const LIMIT: Duration = Duration::from_secs(20);
const ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const CONTEXT: &str = r#"{"Name":"default","Host":"unix:///var/run/docker.sock","Tls":false}"#;

fn ok<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|err| panic!("{err}"))
}

fn inspected(status: &str, project: &str) -> String {
    format!(
        concat!(
            r#"{{"Id":"{id}","Name":"/shop-db-1","Status":"{status}","Pid":1,"Health":"","#,
            r#""NetworkMode":"shop_default","#,
            r#""Networks":{{"shop_default":{{"IPAddress":"172.18.0.2","GlobalIPv6Address":"","NetworkID":"n1"}}}},"#,
            r#""Ports":{{"5432/tcp":[{{"HostIp":"0.0.0.0","HostPort":"55432"}}]}},"#,
            r#""Labels":{{"com.docker.compose.project":"{project}"}},"Image":"postgres:16"}}"#
        ),
        id = ID,
        status = status,
        project = project,
    )
}

/// A `docker` that answers from files of its directory, logs each call
/// but `exec`'s script, and runs `exec` here with `PATH` set to `path`.
struct Fake {
    dir: TestDir,
}

impl Fake {
    fn new(path: &str) -> Self {
        let dir = TestDir::new("docker");
        let root = dir.path().display().to_string();
        let script = format!(
            r#"#!/bin/sh
d='{root}'
if [ "$1" = --context ]; then printf '%s\n' "$2" >> "$d/contexts"; shift 2; fi
if [ "$1" = exec ]; then
    shift
    [ "$1" = -i ] && shift
    printf 'exec %s\n' "$1" >> "$d/calls"
    shift
    PATH='{path}' exec "$@"
fi
printf '%s\n' "$*" >> "$d/calls"
case "$1 $*" in
    context*) f=context ;;
    ps*) f=ps ;;
    inspect*NetworkMode*) f=inspect ;;
    inspect*println*) f=variables ;;
    inspect*) f=variable ;;
    info*) f=info ;;
    network*) f=network ;;
    *) exit 64 ;;
esac
[ -f "$d/$f.fail" ] && {{ cat "$d/$f.fail" >&2; exit 1; }}
cat "$d/$f" 2>/dev/null
"#
        );
        let program = dir.path().join("docker");
        ok(fs::write(&program, script));
        ok(fs::set_permissions(
            &program,
            fs::Permissions::from_mode(0o755),
        ));
        let fake = Self { dir };
        fake.answer("context", CONTEXT);
        fake
    }

    fn answer(&self, what: &str, text: &str) {
        ok(fs::write(self.dir.path().join(what), text));
    }

    fn refuse(&self, what: &str, text: &str) {
        ok(fs::write(
            self.dir.path().join(format!("{what}.fail")),
            text,
        ));
    }

    fn program(&self) -> OsString {
        self.dir.path().join("docker").into_os_string()
    }

    fn runner(&self) -> Runner {
        Runner {
            program: self.program(),
            context: None,
            remote: None,
            asker: None,
        }
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
    }
}

fn lookup(container: Container) -> Lookup {
    Lookup {
        container,
        port: 5432,
    }
}

fn name() -> Container {
    Container::Name("shop-db-1".to_owned())
}

#[test]
fn quoted_words_come_back_whole_from_a_shell() {
    for word in ["plain", "a b", "it's", "'", "$HOME `id` \\ \"q\"", ""] {
        let output = ok(Command::new("sh")
            .args(["-c", &format!("printf %s {}", quote(word))])
            .output());
        assert_eq!(String::from_utf8_lossy(&output.stdout), word);
    }
}

#[test]
fn through_ssh_docker_runs_as_one_quoted_line_on_the_master() {
    let runner = Runner {
        program: "docker".into(),
        context: Some("prod".to_owned()),
        remote: Some(Remote {
            ssh: "ssh".into(),
            ctl: PathBuf::from("/r/c.ctl"),
            host: "db.example".to_owned(),
        }),
        asker: None,
    };
    let command = runner.command(&["inspect", "--format", "{{json .Id}}", "--", "it's"]);
    assert_eq!(command.get_program(), "ssh");
    let args: Vec<&str> = command.get_args().filter_map(|arg| arg.to_str()).collect();
    assert_eq!(
        args,
        [
            "-F",
            "none",
            "-S",
            "/r/c.ctl",
            "-T",
            "-o",
            "BatchMode=yes",
            "--",
            "db.example",
            "'docker' '--context' 'prod' 'inspect' '--format' '{{json .Id}}' '--' 'it'\\''s'"
        ]
    );
}

#[test]
fn a_container_not_proven_here_is_reached_by_the_relay_alone() {
    let fake = Fake::new("/usr/bin:/bin");
    fake.answer("inspect", &inspected("running", "shop"));
    let found = ok(look_up(&fake.runner(), &lookup(name()), &Groups::default()));
    assert_eq!(found.id, ID);
    assert_eq!(found.ways, [parse::Way::Relay(5432)]);
    assert!(!found.network);
    let calls = fake.calls();
    assert!(calls.contains("-- shop-db-1"), "{calls}");
    assert!(!calls.contains("Config.Env"), "{calls}");
}

#[test]
fn a_compose_service_is_found_by_its_labels_and_running_container() {
    let fake = Fake::new("/usr/bin:/bin");
    let other = "f".repeat(64);
    fake.answer(
        "ps",
        &format!(
            "{{\"Id\":\"{other}\",\"State\":\"exited\",\"Oneoff\":\"\"}}\n{{\"Id\":\"{ID}\",\"State\":\"running\",\"Oneoff\":\"\"}}\n"
        ),
    );
    fake.answer("inspect", &inspected("running", "shop"));
    let container = Container::Compose {
        project: "shop".to_owned(),
        service: "db".to_owned(),
    };
    let found = ok(look_up(
        &fake.runner(),
        &lookup(container),
        &Groups::default(),
    ));
    assert_eq!(found.id, ID);
    let calls = fake.calls();
    assert!(
        calls.contains("label=com.docker.compose.project=shop"),
        "{calls}"
    );
    assert!(
        calls.contains("label=com.docker.compose.service=db"),
        "{calls}"
    );
    assert!(calls.contains(&format!("-- {ID}")), "{calls}");
}

#[test]
fn a_lookup_says_why_no_container_can_be_used() {
    let fake = Fake::new("/usr/bin:/bin");
    fake.answer("inspect", &inspected("exited", "shop"));
    let runner = fake.runner();
    let groups = Groups::default();
    assert_eq!(
        look_up(&runner, &lookup(name()), &groups).err().as_deref(),
        Some("container shop-db-1 is not running")
    );
    fake.refuse("inspect", "Error: No such container: shop-db-1\n");
    assert_eq!(
        look_up(&runner, &lookup(name()), &groups).err().as_deref(),
        Some("no container shop-db-1")
    );
    let compose = Container::Compose {
        project: "shop".to_owned(),
        service: "db".to_owned(),
    };
    fake.answer("ps", "");
    assert_eq!(
        look_up(&runner, &lookup(compose), &groups).err().as_deref(),
        Some("no container shop/db")
    );
    let missing = Runner {
        program: fake.dir.path().join("none").into_os_string(),
        ..runner
    };
    assert_eq!(
        look_up(&missing, &lookup(name()), &groups).err().as_deref(),
        Some("docker is not installed")
    );
}

#[test]
fn a_pinned_context_is_given_to_every_call_and_must_exist() {
    let fake = Fake::new("/usr/bin:/bin");
    fake.answer("inspect", &inspected("running", "shop"));
    let runner = Runner {
        context: Some("prod".to_owned()),
        ..fake.runner()
    };
    ok(look_up(&runner, &lookup(name()), &Groups::default()));
    let contexts = ok(fs::read_to_string(fake.dir.path().join("contexts")));
    assert!(contexts.lines().all(|line| line == "prod"), "{contexts}");
    assert!(fake.calls().starts_with("context inspect --format"));
    fake.refuse("context", "context \"prod\" does not exist\n");
    assert_eq!(
        look_up(&runner, &lookup(name()), &Groups::default())
            .err()
            .as_deref(),
        Some("context \"prod\" does not exist")
    );
}

#[test]
fn the_password_is_read_from_the_one_variable_it_is_in() {
    let fake = Fake::new("/usr/bin:/bin");
    fake.answer(
        "variables",
        "\"POSTGRES_USER=shop\"\n\"POSTGRES_PASSWORD\"\n",
    );
    fake.answer("variable", "POSTGRES_PASSWORD=s3cret: x\n");
    let groups = Groups::default();
    let answer = ok(container_password(
        &fake.runner(),
        ID,
        Engine::Postgres,
        "shop",
        &groups,
    ));
    assert_eq!(
        answer.map(|answer| answer.into_bytes().to_vec()),
        Some(b"s3cret: x".to_vec())
    );
    let calls = fake.calls();
    let first = calls.lines().next().unwrap_or_default();
    assert!(
        !first.contains(
            "{{json .}}{{println}}{{else if (eq (index (split . \"=\") 0) \"POSTGRES_USER\")"
        ),
        "{first}"
    );
    assert!(calls.contains("\"POSTGRES_PASSWORD\"}}{{.}}"), "{calls}");
    let other = ok(container_password(
        &fake.runner(),
        ID,
        Engine::Postgres,
        "someone",
        &groups,
    ));
    assert!(other.is_none());
}

#[test]
fn a_password_file_is_read_inside_the_container() {
    let dir = TestDir::new("docker-secret");
    let secret = dir.path().join("pw");
    ok(fs::write(&secret, "from-file\n"));
    let fake = Fake::new("/usr/bin:/bin");
    fake.answer("variables", "\"POSTGRES_PASSWORD_FILE\"\n");
    fake.answer(
        "variable",
        &format!("POSTGRES_PASSWORD_FILE={}\n", secret.display()),
    );
    let answer = ok(container_password(
        &fake.runner(),
        ID,
        Engine::Postgres,
        "postgres",
        &Groups::default(),
    ));
    assert_eq!(
        answer.map(|answer| answer.into_bytes().to_vec()),
        Some(b"from-file".to_vec())
    );
    assert!(fake.calls().contains(&format!("exec {ID}")));
}

#[test]
fn listing_keeps_the_databases_and_names_a_context_elsewhere() {
    let fake = Fake::new("/usr/bin:/bin");
    fake.answer(
        "ps",
        concat!(
            r#"{"Id":"a","Names":"shop-db-1","Image":"postgres:16","Ports":"5432/tcp","Status":"Up 2 minutes (healthy)","Project":"shop","Service":"db","WorkingDir":"/srv/shop"}"#,
            "\n",
            r#"{"Id":"b","Names":"web","Image":"nginx","Ports":"80/tcp","Status":"Up","Project":"","Service":"","WorkingDir":""}"#,
            "\n",
            r#"{"Id":"c","Names":"custom","Image":"me/thing","Ports":"3306/tcp","Status":"Up","Project":"","Service":"","WorkingDir":""}"#,
            "\n"
        ),
    );
    let (running, context) = ok(list(&fake.runner(), &Groups::default()));
    let names: Vec<&str> = running.iter().map(Running::name).collect();
    assert_eq!(names, ["shop-db-1", "custom"]);
    assert_eq!(context, None);
    fake.answer(
        "context",
        r#"{"Name":"prod","Host":"ssh://deploy@db","Tls":false}"#,
    );
    let (_, context) = ok(list(&fake.runner(), &Groups::default()));
    assert_eq!(context.as_deref(), Some("prod"));
    assert!(!fake.calls().contains("Config.Env"));
}

#[test]
fn the_account_comes_from_the_images_variables() {
    let fake = Fake::new("/usr/bin:/bin");
    fake.answer(
        "variables",
        "\"MYSQL_USER=shop\"\n\"MYSQL_DATABASE=orders\"\n",
    );
    let account = ok(account(
        &fake.runner(),
        ID,
        Engine::Mysql,
        &Groups::default(),
    ));
    assert_eq!(
        account,
        (Some("shop".to_owned()), Some("orders".to_owned()))
    );
    assert!(!fake.calls().contains("PASSWORD"));
}

/// A server on the loopback that sends `greeting`, then echoes.
fn echo_server(greeting: &'static [u8]) -> u16 {
    let listener = ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)));
    let port = ok(listener.local_addr()).port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            thread::spawn(move || {
                stream.write_all(greeting).ok();
                let mut reader = stream.try_clone().ok();
                if let Some(reader) = &mut reader {
                    io::copy(reader, &mut stream).ok();
                }
            });
        }
    });
    port
}

/// A directory of links to `tools`, the relay's `PATH`.
fn tools(names: &[&str]) -> TestDir {
    let dir = TestDir::new("docker-tools");
    for name in names {
        let found = ["/usr/bin", "/bin"]
            .iter()
            .map(|bin| Path::new(bin).join(name))
            .find(|path| path.exists());
        if let Some(path) = found {
            ok(std::os::unix::fs::symlink(path, dir.path().join(name)));
        }
    }
    dir
}

fn relayed(path: &str) -> (Relay, TestDir, Fake) {
    let fake = Fake::new(path);
    let dir = TestDir::new("docker-relay");
    let port = echo_server(b"hi\n");
    let relay = ok(Relay::start(
        dir.path().join("relay.sock"),
        fake.runner(),
        ID.to_owned(),
        port,
        "shop-db-1".to_owned(),
        Groups::default(),
    ));
    (relay, dir, fake)
}

fn talk(relay: &Relay) -> String {
    let mut stream = ok(UnixStream::connect(relay.path()));
    ok(stream.set_read_timeout(Some(LIMIT)));
    let mut greeting = [0; 3];
    ok(stream.read_exact(&mut greeting));
    ok(stream.write_all(b"ping\n"));
    let mut echoed = [0; 5];
    ok(stream.read_exact(&mut echoed));
    ok(stream.shutdown(std::net::Shutdown::Write));
    let mut rest = Vec::new();
    ok(stream.read_to_end(&mut rest));
    format!(
        "{}{}{}",
        String::from_utf8_lossy(&greeting),
        String::from_utf8_lossy(&echoed),
        String::from_utf8_lossy(&rest)
    )
}

fn relays_with(names: &[&str]) {
    let tools = tools(names);
    for name in names {
        assert!(tools.path().join(name).exists(), "no {name} to test with");
    }
    let (relay, dir, _fake) = relayed(&tools.path().display().to_string());
    assert_eq!(talk(&relay), "hi\nping\n");
    assert_eq!(talk(&relay), "hi\nping\n");
    assert_eq!(relay.failure(), None);
    let socket = relay.path().to_owned();
    drop(relay);
    assert!(!socket.exists());
    drop(dir);
}

#[test]
fn a_relay_whose_socket_is_gone_still_stops() {
    let (relay, dir, _fake) = relayed("/usr/bin:/bin");
    drop(dir);
    drop(relay);
}

#[test]
fn the_relay_joins_a_connection_to_the_port_with_bash() {
    relays_with(&["sh", "bash", "cat"]);
}

#[test]
fn the_relay_joins_a_connection_to_the_port_with_socat() {
    relays_with(&["sh", "socat"]);
}

#[test]
fn the_relay_joins_a_connection_to_the_port_with_nc() {
    relays_with(&["sh", "grep", "nc"]);
}

#[test]
fn the_relay_says_when_the_image_has_no_tool() {
    let tools = tools(&["sh"]);
    let (relay, _dir, _fake) = relayed(&tools.path().display().to_string());
    let mut stream = ok(UnixStream::connect(relay.path()));
    ok(stream.set_read_timeout(Some(LIMIT)));
    let mut rest = Vec::new();
    ok(stream.read_to_end(&mut rest));
    assert_eq!(rest, b"");
    let deadline = Instant::now() + LIMIT;
    while relay.failure().is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        relay.failure().as_deref(),
        Some("no bash, nc or socat in shop-db-1; publish its port")
    );
}

/// Dockers and tunnels driven by hand, with what threads delivered.
struct Machine {
    dockers: Dockers,
    tunnels: Tunnels,
    events: Receiver<DockerDone>,
    _run: TestDir,
    fake: Fake,
}

impl Machine {
    fn new() -> Self {
        let fake = Fake::new("/usr/bin:/bin");
        fake.answer("inspect", &inspected("running", "shop"));
        let groups = Groups::default();
        let run = TestDir::new("docker-run");
        let tunnels = Tunnels::with(
            groups.clone(),
            super::super::tunnel::Ssh::default(),
            run.path().to_owned(),
            Duration::from_secs(60),
        );
        let mut dockers = Dockers::with_program(groups, fake.program());
        let (sender, events) = mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        dockers.deliver_with(|| {
            Arc::new(move |done| {
                if let Ok(sender) = sender.lock() {
                    sender.send(done).ok();
                }
            })
        });
        Self {
            dockers,
            tunnels,
            events,
            _run: run,
            fake,
        }
    }

    fn next(&mut self) -> Vec<Effect> {
        let done = ok(self.events.recv_timeout(LIMIT));
        self.dockers.done(done, &mut self.tunnels)
    }
}

fn connection() -> Connection {
    Connection {
        name: "shop".to_owned(),
        place: Place::Server(Configured_ {
            engine: Engine::Postgres,
            host: "shop-db-1".to_owned(),
            port: 5432,
            user: "shop".to_owned(),
            database: None,
            tls: None,
            ca: None,
            client: None,
            keyring: false,
            ssh: None,
            docker: Some(Box::new(Configured {
                container: name(),
                context: None,
                password: true,
            })),
        }),
        read_only: false,
        commit: CommitMode::Manual,
        projects: None,
    }
}

fn open_message(session: u64) -> ToHelper {
    ToHelper::Open {
        session: SessionId(session),
        target: Target::Postgres(Server {
            name: "shop".to_owned(),
            host: "shop-db-1".to_owned(),
            port: 5432,
            user: "shop".to_owned(),
            database: None,
            tls: None,
            ca: None,
            client: None,
            keyring: false,
            tunnel: None,
            docker: Some(querion_db_protocol::Docker {
                container: "shop-db-1".to_owned(),
                context: None,
                ways: Vec::new(),
                password: true,
                network: false,
            }),
        }),
        access: Access::default(),
    }
}

fn execute(session: u64, run: u64) -> ToHelper {
    ToHelper::Execute {
        session: SessionId(session),
        run: RunId(run),
        sql: Sql("select 1".to_owned()),
    }
}

fn sent(effects: Vec<Effect>) -> Vec<ToHelper> {
    effects
        .into_iter()
        .map(|effect| match effect {
            Effect::Send(message) => message,
            Effect::Say(message) => panic!("said {message:?}"),
        })
        .collect()
}

#[test]
fn an_open_waits_for_the_lookup_and_carries_its_ways() {
    let mut machine = Machine::new();
    let effects = machine.dockers.open(
        SessionId(1),
        &connection(),
        open_message(1),
        &mut machine.tunnels,
    );
    assert!(effects.is_empty());
    assert_eq!(
        sent(
            machine
                .dockers
                .pass(SessionId(1), execute(1, 1), &mut machine.tunnels)
        )
        .len(),
        0
    );
    let sent = sent(machine.next());
    let [
        ToHelper::Open {
            target: Target::Postgres(server),
            ..
        },
        ToHelper::Execute { .. },
    ] = sent.as_slice()
    else {
        panic!("{sent:?}");
    };
    let docker = server.docker.as_ref().map(|docker| docker.ways.clone());
    let Some([way]) = docker.as_deref() else {
        panic!("{docker:?}");
    };
    assert_eq!(way.label, "docker exec relay to port 5432");
    assert!(matches!(&way.address, Address::Unix(path) if path.exists()));
}

#[test]
fn a_lost_session_is_looked_up_again_before_its_next_statement() {
    let mut machine = Machine::new();
    machine.dockers.open(
        SessionId(1),
        &connection(),
        open_message(1),
        &mut machine.tunnels,
    );
    sent(machine.next());
    let lost = FromHelper::Lost {
        session: SessionId(1),
        reason: "closed".to_owned(),
    };
    assert!(machine.dockers.seen(lost).is_some());
    assert_eq!(
        sent(
            machine
                .dockers
                .pass(SessionId(1), execute(1, 2), &mut machine.tunnels)
        )
        .len(),
        0
    );
    let sent = sent(machine.next());
    assert!(
        matches!(sent.as_slice(), [ToHelper::Ways { ways, .. }, ToHelper::Execute { .. }] if ways.len() == 1),
        "{sent:?}"
    );
}

#[test]
fn a_failed_lookup_ends_the_open_and_its_held_runs() {
    let mut machine = Machine::new();
    machine.fake.answer("inspect", &inspected("exited", "shop"));
    machine.dockers.open(
        SessionId(1),
        &connection(),
        open_message(1),
        &mut machine.tunnels,
    );
    machine
        .dockers
        .pass(SessionId(1), execute(1, 3), &mut machine.tunnels);
    let effects = machine.next();
    let said: Vec<String> = effects
        .into_iter()
        .map(|effect| match effect {
            Effect::Say(FromHelper::Failed { error, .. }) => error.message,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        said,
        [
            "shop: container shop-db-1 is not running",
            "shop: container shop-db-1 is not running"
        ]
    );
    assert!(!machine.dockers.has(SessionId(1)));
}

#[test]
fn the_helper_asks_the_container_for_the_password_here() {
    let mut machine = Machine::new();
    machine.dockers.open(
        SessionId(1),
        &connection(),
        open_message(1),
        &mut machine.tunnels,
    );
    sent(machine.next());
    machine.fake.answer(
        "variables",
        "\"POSTGRES_USER=shop\"\n\"POSTGRES_PASSWORD\"\n",
    );
    machine.fake.answer("variable", "POSTGRES_PASSWORD=pw\n");
    let ask = FromHelper::ContainerPassword {
        ask: AskId(7),
        session: SessionId(1),
        user: "shop".to_owned(),
    };
    assert!(machine.dockers.seen(ask).is_none());
    let sent = sent(machine.next());
    let [
        ToHelper::Answer {
            ask,
            answer: Some(answer),
        },
    ] = sent.as_slice()
    else {
        panic!("{sent:?}");
    };
    assert_eq!(*ask, AskId(7));
    assert_eq!(answer.clone().into_bytes().as_slice(), b"pw");
}

#[test]
fn a_released_session_leaves_no_relay() {
    let mut machine = Machine::new();
    let effects = machine.dockers.open(
        SessionId(1),
        &connection(),
        open_message(1),
        &mut machine.tunnels,
    );
    assert!(effects.is_empty());
    let sent = sent(machine.next());
    let Some(ToHelper::Open {
        target: Target::Postgres(server),
        ..
    }) = sent.first()
    else {
        panic!("{sent:?}");
    };
    let socket = match server
        .docker
        .as_ref()
        .and_then(|docker| docker.ways.first())
    {
        Some(Way {
            address: Address::Unix(path),
            ..
        }) => path.clone(),
        other => panic!("{other:?}"),
    };
    machine.dockers.release(SessionId(1), &mut machine.tunnels);
    assert!(!socket.exists());
}

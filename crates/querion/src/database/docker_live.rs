//! Real containers of a `docker:dind` daemon, run by `make test-docker`
//! only: the test container shares its network and process namespace,
//! and its socket. Each test connects through the whole of Querion: the
//! picker's lookup, the ways in, the helper of `QUERION_TEST_HELPER`.

use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use querion_editor::{Editor, Invocation, KeyPress};

use super::super::{Database, DatabaseDone};
use crate::groups::Groups;
use crate::test_dir::TestDir;
use crate::workers::Workers;

const LIMIT: Duration = Duration::from_secs(120);
const PASSWORD: &str = "querion-live";

fn docker(args: &[&str]) -> String {
    let output = Command::new("docker")
        .args(args)
        .output()
        .unwrap_or_else(|err| panic!("docker: {err}"));
    assert!(
        output.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A container removed when dropped.
struct Container(String);

impl Container {
    fn run(name: &str, args: &[&str]) -> Self {
        Command::new("docker")
            .args(["rm", "-f", name])
            .output()
            .ok();
        let mut all = vec!["run", "-d", "--name", name];
        all.extend_from_slice(args);
        docker(&all);
        Self(name.to_owned())
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        Command::new("docker")
            .args(["rm", "-f", "-v", &self.0])
            .output()
            .ok();
    }
}

struct Network(String);

impl Network {
    fn new(name: &str, internal: bool) -> Self {
        Command::new("docker")
            .args(["network", "rm", name])
            .output()
            .ok();
        let mut args = vec!["network", "create"];
        if internal {
            args.push("--internal");
        }
        args.push(name);
        docker(&args);
        Self(name.to_owned())
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        Command::new("docker")
            .args(["network", "rm", &self.0])
            .output()
            .ok();
    }
}

struct Live {
    _dir: TestDir,
    editor: Editor,
    workers: Workers<DatabaseDone>,
    database: Database,
    said: Vec<String>,
}

impl Live {
    fn new(config: &str) -> Self {
        let dir = TestDir::new("docker-live");
        let mut editor = Editor::with_builtin_commands();
        editor.set_directories(dir.path().to_path_buf(), dir.path().to_path_buf());
        let databases = querion_config::Databases::parse(config, std::path::Path::new("/c"))
            .unwrap_or_else(|err| panic!("{err:?}"));
        editor.set_databases(databases);
        editor.take_requests();
        let mut database = Database::new(Groups::default());
        let helper = std::env::var_os("QUERION_TEST_HELPER")
            .unwrap_or_else(|| panic!("QUERION_TEST_HELPER names no helper"));
        database.program = Some(helper.into());
        Self {
            _dir: dir,
            editor,
            workers: Workers::new(2, std::sync::Arc::new(|| {}))
                .unwrap_or_else(|err| panic!("{err}")),
            database,
            said: Vec::new(),
        }
    }

    fn requests(&mut self) {
        for request in self.editor.take_requests() {
            self.database
                .request(&mut self.editor, &self.workers, request, None);
        }
    }

    fn run(&mut self, command: &str) {
        self.editor
            .run(command, Invocation::new(Instant::now()))
            .unwrap_or_else(|err| panic!("{command}: {err}"));
        self.requests();
    }

    fn key(&mut self, text: &str) {
        let key = querion_config::Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
        self.editor
            .key(&KeyPress::new(key), Instant::now())
            .unwrap_or_else(|err| panic!("{err}"));
        self.requests();
    }

    fn type_line(&mut self, line: &str) {
        for c in line.chars() {
            let key = querion_config::Key::new(
                querion_config::KeyCode::Char(c),
                querion_config::Modifiers::NONE,
            );
            self.editor
                .key(
                    &KeyPress {
                        key,
                        fallback: None,
                        text: Some(c.to_string()),
                    },
                    Instant::now(),
                )
                .unwrap_or_else(|err| panic!("{err}"));
        }
        self.key("ret");
    }

    fn take(&mut self) {
        for done in self.workers.take() {
            self.editor.set_message("");
            self.database
                .finished(&mut self.editor, done, Instant::now());
            if let Some(said) = self.editor.message().filter(|said| !said.is_empty()) {
                self.said.push(said.to_owned());
            }
        }
        self.requests();
    }

    fn until_said(&mut self, what: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + LIMIT;
        loop {
            if let Some(said) = self.said.iter().find(|said| what(said)) {
                return said.clone();
            }
            assert!(Instant::now() < deadline, "said {:?}", self.said);
            self.take();
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Connects to `name` of `databases.toml`; what was said of it.
    fn connect(&mut self, name: &str) -> String {
        self.run("database_connect");
        let rows: Vec<String> = self.editor.picker().map_or_else(Vec::new, |picker| {
            picker
                .items()
                .iter()
                .map(querion_editor::Item::label)
                .collect()
        });
        let at = rows
            .iter()
            .position(|row| row.starts_with(&format!("{name} ")))
            .unwrap_or_else(|| panic!("no {name} in {rows:?}"));
        for _ in 0..at {
            self.key("down");
        }
        self.key("ret");
        self.until_said(|said| said.starts_with("opened ") || said.contains(name))
    }

    /// Runs `sql` in the session opened last; what was said.
    fn statement(&mut self, sql: &str) -> String {
        self.said.clear();
        self.run("database_statement");
        self.type_line(sql);
        self.until_said(|said| !said.is_empty())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.database.shutdown();
        self.database.groups.kill_all();
    }
}

fn postgres_config(name: &str, container: &str) -> String {
    format!(
        "[connections.{name}]\nengine = \"postgres\"\ndocker = \"{container}\"\nuser = \"postgres\"\n"
    )
}

fn mysql_config(name: &str, container: &str) -> String {
    format!("[connections.{name}]\nengine = \"mysql\"\ndocker = \"{container}\"\nuser = \"root\"\n")
}

fn postgres_env() -> String {
    format!("POSTGRES_PASSWORD={PASSWORD}")
}

fn mysql_env() -> String {
    format!("MYSQL_ROOT_PASSWORD={PASSWORD}")
}

/// Connects once the server accepts logins: images start their server
/// twice on a first run.
fn connect_when_up(config: &str, name: &str) -> Live {
    let deadline = Instant::now() + LIMIT;
    loop {
        let mut live = Live::new(config);
        let said = live.connect(name);
        if said.starts_with("opened ") {
            return live;
        }
        assert!(Instant::now() < deadline, "{said}");
        thread::sleep(Duration::from_secs(2));
    }
}

fn reaches(image: &str, args: &[&str], mysql: bool) {
    let name = format!("querion-live-{}", args.len());
    let env = if mysql { mysql_env() } else { postgres_env() };
    let mut all = vec!["-e", &env];
    all.extend_from_slice(args);
    all.push(image);
    let _container = Container::run(&name, &all);
    let config = if mysql {
        mysql_config("live", &name)
    } else {
        postgres_config("live", &name)
    };
    let mut live = connect_when_up(&config, "live");
    let said = live.statement("select 1");
    assert!(!said.contains("failed"), "{said}");
}

#[test]
#[ignore = "make test-docker"]
fn postgres_unpublished_is_reached() {
    reaches("postgres:17", &[], false);
}

#[test]
#[ignore = "make test-docker"]
fn postgres_alpine_published_is_reached() {
    reaches("postgres:17-alpine", &["-p", "127.0.0.1:55432:5432"], false);
}

#[test]
#[ignore = "make test-docker"]
fn postgres_on_its_loopback_alone_is_reached_by_the_relay() {
    let name = "querion-live-loopback";
    let env = postgres_env();
    let _container = Container::run(
        name,
        &[
            "-e",
            &env,
            "postgres:17",
            "-c",
            "listen_addresses=127.0.0.1",
        ],
    );
    connect_when_up(&postgres_config("live", name), "live");
}

#[test]
#[ignore = "make test-docker"]
fn postgres_on_an_internal_network_and_on_none_are_reached() {
    let network = Network::new("querion-live-internal", true);
    let env = postgres_env();
    let internal = Container::run(
        "querion-live-internal",
        &["-e", &env, "--network", &network.0, "postgres:17"],
    );
    connect_when_up(&postgres_config("live", &internal.0), "live");
    let none = Container::run(
        "querion-live-none",
        &["-e", &env, "--network", "none", "postgres:17"],
    );
    connect_when_up(&postgres_config("live", &none.0), "live");
}

#[test]
#[ignore = "make test-docker"]
fn mysql_and_mariadb_are_reached() {
    reaches("mysql:8.4", &[], true);
    reaches("mariadb:11", &["-p", "127.0.0.1:53306:3306"], true);
}

#[test]
#[ignore = "make test-docker"]
fn mariadb_on_the_host_network_is_reached() {
    let env = mysql_env();
    let container = Container::run(
        "querion-live-host",
        &[
            "-e",
            &env,
            "--network",
            "host",
            "mariadb:11",
            "--port=53307",
        ],
    );
    let config = format!(
        "[connections.live]\nengine = \"mysql\"\ndocker = \"{}\"\nport = 53307\nuser = \"root\"\n",
        container.0
    );
    connect_when_up(&config, "live");
}

#[test]
#[ignore = "make test-docker"]
fn a_compose_service_with_a_password_file_is_reached_and_found_again_when_recreated() {
    let script = format!("printf %s {PASSWORD} > /tmp/pw && exec docker-entrypoint.sh postgres");
    let args = [
        "--label",
        "com.docker.compose.project=shop",
        "--label",
        "com.docker.compose.service=db",
        "-e",
        "POSTGRES_PASSWORD_FILE=/tmp/pw",
        "--entrypoint",
        "sh",
        "postgres:17",
        "-c",
        &script,
    ];
    let container = Container::run("shop-db-1", &args);
    let config =
        "[connections.shop]\nengine = \"postgres\"\ncompose = \"shop/db\"\nuser = \"postgres\"\n";
    let mut live = connect_when_up(config, "shop");
    drop(container);
    let _again = Container::run("shop-db-1", &args);
    let deadline = Instant::now() + LIMIT;
    loop {
        let said = live.statement("select 1");
        if !said.contains("failed") && !said.contains("disconnected") && !said.contains("not") {
            break;
        }
        assert!(Instant::now() < deadline, "{said}");
        thread::sleep(Duration::from_secs(2));
    }
}

#[test]
#[ignore = "make test-docker"]
fn a_tcp_context_goes_through_the_relay() {
    Command::new("docker")
        .args(["context", "rm", "-f", "querion-live-tcp"])
        .output()
        .ok();
    docker(&[
        "context",
        "create",
        "querion-live-tcp",
        "--docker",
        "host=tcp://127.0.0.1:2375",
    ]);
    let env = postgres_env();
    let container = Container::run("querion-live-tcp", &["-e", &env, "postgres:17"]);
    let config = format!(
        "[connections.live]\nengine = \"postgres\"\ndocker = \"{}\"\ndocker-context = \"querion-live-tcp\"\ntls = \"prefer\"\nuser = \"postgres\"\n",
        container.0
    );
    connect_when_up(&config, "live");
    Command::new("docker")
        .args(["context", "rm", "-f", "querion-live-tcp"])
        .output()
        .ok();
}

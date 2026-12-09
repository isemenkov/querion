use std::path::Path;

use querion_config::Fill;

use super::*;

const FILE: &str = "[connections.shop]\n\
     engine = \"mysql\"\n\
     socket = \"/run/mysqld.sock\"\n\
     user = \"shop\"\n\
     keyring = true\n\
     commit = \"auto\"\n\
     [connections.file]\n\
     engine = \"sqlite\"\n\
     path = \"/f.db\"\n\
     [connections.api]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     port = 5433\n\
     user = \"me\"\n\
     tls = \"verify\"\n\
     ca = \"/ca.pem\"\n\
     client-cert = \"/me.pem\"\n\
     client-key = \"/me.key\"\n\
     read-only = true\n\
     color = \"#FF0000\"\n";

fn databases() -> Databases {
    Databases::parse(FILE, Path::new("/c")).unwrap_or_else(|err| panic!("{err:?}"))
}

fn form(name: &str) -> Form {
    let databases = databases();
    let connection = databases
        .get(name)
        .unwrap_or_else(|| panic!("no connection {name}"));
    Form::of(connection)
}

fn rows(form: &Form, databases: &Databases) -> Vec<String> {
    let problems = form.check(databases).err().unwrap_or_default();
    form.items(&problems)
        .iter()
        .map(|item| {
            let cells: Vec<String> = item
                .cells
                .iter()
                .map(|cell| cell.text.to_string())
                .collect();
            cells.join("|").trim_end_matches('|').to_owned()
        })
        .collect()
}

#[test]
fn every_connection_reads_back_unchanged() {
    let databases = databases();
    for connection in databases.iter() {
        let form = Form::of(connection);
        assert!(!form.is_changed());
        assert_eq!(
            form.check(&databases).as_ref(),
            Ok(connection),
            "{}",
            connection.name
        );
    }
}

#[test]
fn each_engine_has_its_fields() {
    let databases = databases();
    assert_eq!(
        rows(&form("api"), &databases),
        [
            "name|api",
            "engine|postgres",
            "host|db",
            "port|5433",
            "docker|none",
            "compose|none",
            "ssh|none, this machine",
            "user|me",
            "database|the user's name",
            "tls|verify",
            "ca|/ca.pem",
            "client-cert|/me.pem",
            "client-key|/me.key",
            "password|ask",
            "read-only|yes",
            "commit|manual",
            "color|█ #ff0000",
        ]
    );
    assert_eq!(
        rows(&form("shop"), &databases),
        [
            "name|shop",
            "engine|mysql",
            "host",
            "socket|/run/mysqld.sock",
            "port",
            "docker|none",
            "compose|none",
            "ssh|none, this machine",
            "user|shop",
            "database|the user's name",
            "tls|verify; prefer for this machine",
            "ca|the system's",
            "client-cert|none",
            "client-key|none",
            "password|keep in the keyring",
            "read-only|no",
            "commit|auto",
            "color|none",
        ]
    );
    assert_eq!(
        rows(&form("file"), &databases),
        [
            "name|file",
            "engine|sqlite",
            "path|/f.db",
            "read-only|no",
            "commit|manual",
            "color|none",
        ]
    );
}

#[test]
fn the_color_row_shows_a_swatch_and_checks_the_value() {
    let databases = databases();
    let mut form = form("api");
    let color_row = |form: &Form| {
        let problems = form.check(&databases).err().unwrap_or_default();
        let items: Vec<Item> = form.items(&problems).iter().cloned().collect();
        let cells = &items.last().unwrap_or_else(|| panic!("no rows")).cells;
        (
            cells[0].text.to_string(),
            cells[1].text.to_string(),
            cells[1].style,
            cells[2].text.to_string(),
        )
    };
    assert_eq!(
        color_row(&form),
        (
            "color".to_owned(),
            "█ #ff0000".to_owned(),
            CellStyle::Swatch([0xff, 0, 0]),
            String::new()
        )
    );
    assert_eq!(Form::label(ConnectionField::Color), "color: ");
    assert_eq!(form.input(ConnectionField::Color), "#ff0000");
    assert!(!form.step(ConnectionField::Color));
    form.set(ConnectionField::Color, " #00ff0040 ");
    assert_eq!(color_row(&form).1, "█ #00ff0040");
    let connection = form
        .check(&databases)
        .unwrap_or_else(|problems| panic!("{problems:?}"));
    assert_eq!(
        connection.color,
        querion_config::ConnectionColor::parse("#00ff0040").ok()
    );
    form.set(ConnectionField::Color, "red");
    assert_eq!(
        color_row(&form),
        (
            "color".to_owned(),
            "red".to_owned(),
            CellStyle::Normal,
            "\"red\" is not a color, use #rrggbb or #rrggbbaa".to_owned()
        )
    );
    form.set(ConnectionField::Color, "");
    assert_eq!(
        color_row(&form),
        (
            "color".to_owned(),
            "none".to_owned(),
            CellStyle::Dim,
            String::new()
        )
    );
    let connection = form
        .check(&databases)
        .unwrap_or_else(|problems| panic!("{problems:?}"));
    assert_eq!(connection.color, None);
    let written = Databases::edit(
        Some(FILE),
        Path::new("/c"),
        &querion_config::DatabaseEdit::Change {
            name: "api".to_owned(),
            connection,
        },
    )
    .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(written, FILE.replace("color = \"#FF0000\"\n", ""));
}

#[test]
fn an_ssh_host_lets_the_host_default_to_its_loopback_and_takes_a_socket() {
    let databases = databases();
    let mut form = form("api");
    form.set(ConnectionField::Host, "");
    assert!(form.check(&databases).is_err());
    form.set(ConnectionField::Ssh, " deploy@bastion ");
    let connection = form
        .check(&databases)
        .unwrap_or_else(|problems| panic!("{problems:?}"));
    let Place::Server(server) = &connection.place else {
        panic!("{connection:?}");
    };
    assert_eq!(
        (server.host.as_str(), server.ssh.as_deref()),
        ("127.0.0.1", Some("deploy@bastion"))
    );
    assert_eq!(rows(&form, &databases)[2], "host|127.0.0.1");
    form.set(ConnectionField::Ssh, "ssh://bastion/srv");
    let problems = form.check(&databases).err().unwrap_or_default();
    assert_eq!(problems[0].field, ConnectionField::Ssh);
    let mut socket = self::form("shop");
    socket.set(ConnectionField::Ssh, "bastion");
    let connection = socket
        .check(&databases)
        .unwrap_or_else(|problems| panic!("{problems:?}"));
    let Place::Server(server) = &connection.place else {
        panic!("{connection:?}");
    };
    assert_eq!(
        (server.host.as_str(), server.ssh.as_deref()),
        ("/run/mysqld.sock", Some("bastion"))
    );
}

#[test]
fn defaults_are_dim_and_problems_are_errors() {
    let databases = databases();
    let mut form = form("api");
    form.set(ConnectionField::Port, "70000");
    form.set(ConnectionField::Database, "");
    let problems = form.check(&databases).err().unwrap_or_default();
    let items: Vec<Item> = form.items(&problems).iter().cloned().collect();
    let port = &items[3].cells;
    assert_eq!(
        (port[1].text.as_ref(), port[2].text.as_ref(), port[2].style),
        ("70000", "70000 is not a port", CellStyle::Error)
    );
    assert_eq!(items[6].cells[1].style, CellStyle::Dim);
    form.set(ConnectionField::Port, "x1");
    assert_eq!(
        form.check(&databases).err(),
        Some(vec![Problem {
            field: ConnectionField::Port,
            text: "x1 is not a port".to_owned(),
        }])
    );
}

#[test]
fn switching_the_engine_keeps_the_values_the_new_one_has() {
    let databases = databases();
    let mut form = form("api");
    assert!(form.step(ConnectionField::Engine));
    assert!(form.is_changed());
    let connection = form
        .check(&databases)
        .unwrap_or_else(|err| panic!("{err:?}"));
    assert!(matches!(
        &connection.place,
        Place::Server(server) if server.engine == Engine::Mysql && server.host == "db" && server.port == 5433
    ));
    assert!(form.step(ConnectionField::Engine));
    assert_eq!(
        form.check(&databases).err(),
        Some(vec![Problem {
            field: ConnectionField::Path,
            text: "missing".to_owned(),
        }])
    );
    assert!(form.step(ConnectionField::Engine));
    assert!(!form.is_changed());
}

#[test]
fn choices_step_round() {
    let mut form = form("file");
    let mut tls = Vec::new();
    for _ in 0..5 {
        form.step(ConnectionField::Tls);
        tls.push(form.values.tls);
    }
    assert_eq!(
        tls,
        [
            Some(TlsMode::Off),
            Some(TlsMode::Prefer),
            Some(TlsMode::Require),
            Some(TlsMode::Verify),
            None
        ]
    );
    assert!(!form.step(ConnectionField::Host));
    assert!(form.step(ConnectionField::ReadOnly) && form.values.read_only);
    assert!(form.step(ConnectionField::Commit) && form.values.commit == CommitMode::Auto);
}

#[test]
fn a_name_taken_by_another_connection_is_a_problem() {
    let databases = databases();
    let mut form = form("file");
    form.set(ConnectionField::Name, "api");
    assert_eq!(
        form.check(&databases).err(),
        Some(vec![Problem {
            field: ConnectionField::Name,
            text: "api is taken".to_owned(),
        }])
    );
    form.set(ConnectionField::Name, "file");
    assert!(form.check(&databases).is_ok());
    let fresh = Form::new("api".to_owned());
    assert!(
        fresh
            .check(&databases)
            .err()
            .is_some_and(|problems| problems[0].text == "api is taken")
    );
}

#[test]
fn a_new_connection_asks_for_host_and_user() {
    let form = Form::new("shop".to_owned());
    assert_eq!(form.field, ConnectionField::Host);
    let problems = form.check(&Databases::default()).err().unwrap_or_default();
    let fields: Vec<ConnectionField> = problems.iter().map(|problem| problem.field).collect();
    assert_eq!(fields, [ConnectionField::Host, ConnectionField::User]);
}

#[test]
fn free_names_count_up_and_are_names() {
    let databases = databases();
    assert_eq!(free_name("blog", &databases), "blog");
    assert_eq!(free_name("shop", &databases), "shop-2");
    assert_eq!(free_name(".my shop!", &databases), "my-shop-");
    assert_eq!(free_name("…", &databases), "db");
    assert_eq!(free_name(&"x".repeat(80), &databases).len(), 56);
}

#[test]
fn the_password_row_steps_and_says_what_it_holds() {
    let databases = databases();
    let mut form = form("shop");
    let row = |form: &Form| {
        rows(form, &databases)
            .into_iter()
            .find(|row| row.starts_with("password|"))
            .unwrap_or_default()
    };
    form.kept = Some(true);
    assert_eq!(row(&form), "password|keep in the keyring; one is kept");
    form.kept = Some(false);
    assert_eq!(row(&form), "password|keep in the keyring; none is kept");
    form.give_password(Some(Answer::new("hunter2".to_owned())));
    assert_eq!(row(&form), "password|keep in the keyring; given");
    assert!(form.is_changed());
    assert!(form.step(ConnectionField::Password));
    assert_eq!(row(&form), "password|ask; given");
    let connection = form
        .check(&databases)
        .unwrap_or_else(|err| panic!("{err:?}"));
    assert!(matches!(&connection.place, Place::Server(server) if !server.keyring));
    assert!(!format!("{form:?}").contains("hunter2"));
    let rows = rows(&form, &databases).join("\n");
    assert!(!rows.contains("hunter2"));
}

fn fill(url: &str) -> Fill {
    querion_config::parse_url(url).unwrap_or_else(|err| panic!("{err}"))
}

#[test]
fn a_url_fills_the_place_and_the_password() {
    let databases = databases();
    let mut form = form("api");
    form.fill(
        &fill("mysql://app:pw@db.example.com/shop?ssl-mode=VERIFY_IDENTITY"),
        None,
    );
    let connection = form
        .check(&databases)
        .unwrap_or_else(|err| panic!("{err:?}"));
    let Place::Server(server) = &connection.place else {
        panic!("not a server");
    };
    assert_eq!(server.engine, Engine::Mysql);
    assert_eq!(server.host, "db.example.com");
    assert_eq!(server.port, 3306, "the port not named is the default");
    assert_eq!(server.user, "app");
    assert_eq!(server.database.as_deref(), Some("shop"));
    assert_eq!(server.tls, Some(TlsMode::Verify));
    assert_eq!(form.password().map(Answer::as_str), Some("pw"));
    assert_eq!(connection.name, "api");
    assert!(connection.read_only, "what a URL does not name stays");
}

#[test]
fn a_sqlite_file_not_absolute_is_in_the_env_file_directory() {
    let mut form = form("api");
    form.fill(&fill("sqlite:./db/app.sqlite"), Some("/home/u/shop/"));
    assert_eq!(form.values.path, "/home/u/shop/db/app.sqlite");
    form.fill(&fill("sqlite:///srv/app.db"), Some("/home/u/shop"));
    assert_eq!(form.values.path, "/srv/app.db");
    form.fill(&fill("sqlite:app.db"), None);
    assert_eq!(form.values.path, "app.db");
}

#[test]
fn a_socket_url_fills_mysql_s_socket() {
    let databases = databases();
    let mut form = form("api");
    form.fill(&fill("mysql://root@%2Frun%2Fmysqld.sock/shop"), None);
    let connection = form
        .check(&databases)
        .unwrap_or_else(|err| panic!("{err:?}"));
    assert!(
        matches!(&connection.place, Place::Server(server) if server.host == "/run/mysqld.sock")
    );
    assert_eq!(form.password(), None);
}

#[test]
fn a_socket_url_or_env_keeps_the_ssh_host() {
    let databases = databases();
    let mut form = form("api");
    form.set(ConnectionField::Ssh, "deploy@db1");
    form.fill(&fill("postgres://me@%2Frun%2Fpostgresql:5433/shop"), None);
    let connection = form
        .check(&databases)
        .unwrap_or_else(|err| panic!("{err:?}"));
    let Place::Server(server) = &connection.place else {
        panic!("not a server");
    };
    assert_eq!(
        (server.host.as_str(), server.port, server.ssh.as_deref()),
        ("/run/postgresql", 5433, Some("deploy@db1"))
    );
    let env = querion_config::parse_env(
        "DB_CONNECTION=mysql\nDB_SOCKET=/run/mysqld/mysqld.sock\nDB_USERNAME=me\n",
    )
    .unwrap_or_else(|err| panic!("{err}"));
    form.fill(&env, None);
    let connection = form
        .check(&databases)
        .unwrap_or_else(|err| panic!("{err:?}"));
    let Place::Server(server) = &connection.place else {
        panic!("not a server");
    };
    assert_eq!(
        (server.host.as_str(), server.ssh.as_deref()),
        ("/run/mysqld/mysqld.sock", Some("deploy@db1"))
    );
}

const CONTAINERS: &str = "[connections.box]\n\
     engine = \"mysql\"\n\
     compose = \"shop/db\"\n\
     docker-context = \"prod\"\n\
     docker-password = false\n\
     port = 3307\n\
     user = \"me\"\n\
     [connections.one]\n\
     engine = \"postgres\"\n\
     docker = \"pg-1\"\n\
     user = \"me\"\n";

#[test]
fn a_container_connection_reads_back_with_its_docker_fields() {
    let databases =
        Databases::parse(CONTAINERS, Path::new("/c")).unwrap_or_else(|err| panic!("{err:?}"));
    for connection in databases.iter() {
        let form = Form::of(connection);
        assert_eq!(
            form.check(&databases).as_ref(),
            Ok(connection),
            "{}",
            connection.name
        );
    }
    let one = Form::of(databases.get("one").unwrap_or_else(|| panic!("no one")));
    let shown = rows(&one, &databases);
    for row in [
        "host|the container",
        "port|5432 in the container",
        "docker|pg-1",
        "compose|none",
        "docker-context|docker's own",
        "docker-password|read from the container's variables",
    ] {
        assert!(shown.contains(&row.to_owned()), "{row} in {shown:?}");
    }
    let boxed = Form::of(databases.get("box").unwrap_or_else(|| panic!("no box")));
    let rows = rows(&boxed, &databases);
    for row in [
        "compose|shop/db",
        "docker-context|prod",
        "docker-password|not read",
        "port|3307",
    ] {
        assert!(rows.contains(&row.to_owned()), "{row} in {rows:?}");
    }
}

#[test]
fn compose_takes_the_place_of_the_host() {
    let databases = Databases::default();
    let mut form = Form::new("app".to_owned());
    form.set(ConnectionField::Host, "db");
    form.set(ConnectionField::User, "me");
    form.set(ConnectionField::Compose, "shop/db");
    let problems = form.connection().err().unwrap_or_default();
    assert_eq!(
        problems,
        [Problem {
            field: ConnectionField::Host,
            text: "not used with compose".to_owned()
        }]
    );
    form.set_compose("shop/db");
    assert_eq!(form.host(), "");
    let connection = form
        .check(&databases)
        .unwrap_or_else(|problems| panic!("{problems:?}"));
    let Place::Server(server) = &connection.place else {
        panic!("{connection:?}");
    };
    assert_eq!(server.host, "db");
    assert_eq!(
        server
            .docker
            .as_ref()
            .map(|docker| docker.container.to_string()),
        Some("shop/db".to_owned())
    );
    assert!(!form.fields().contains(&ConnectionField::Socket));
    assert!(form.fields().contains(&ConnectionField::DockerPassword));
    form.step(ConnectionField::DockerPassword);
    let connection = form
        .connection()
        .unwrap_or_else(|problems| panic!("{problems:?}"));
    let Place::Server(server) = &connection.place else {
        panic!("{connection:?}");
    };
    assert_eq!(
        server.docker.as_ref().map(|docker| docker.password),
        Some(false)
    );
}

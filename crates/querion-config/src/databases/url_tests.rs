use std::fmt::Write as _;

use proptest::prelude::*;

use super::*;

fn parsed(url: &str) -> Fill {
    parse_url(url).unwrap_or_else(|err| panic!("{url}: {err}"))
}

fn password(fill: &Fill) -> Option<&str> {
    fill.password.as_ref().map(|password| password.as_str())
}

fn server(engine: FillEngine, host: &str, port: Option<&str>, user: &str, database: &str) -> Fill {
    let some = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    Fill {
        engine: Some(engine),
        host: some(host),
        port: port.map(str::to_owned),
        user: some(user),
        database: some(database),
        ..Fill::default()
    }
}

#[test]
fn framework_urls_fill_their_server() {
    let cases = [
        (
            "postgres://shop:secret@db.example.com:5433/shop",
            server(
                FillEngine::Postgres,
                "db.example.com",
                Some("5433"),
                "shop",
                "shop",
            ),
        ),
        (
            "postgresql://USER:PASSWORD@HOST:5432/DATABASE",
            server(
                FillEngine::Postgres,
                "HOST",
                Some("5432"),
                "USER",
                "DATABASE",
            ),
        ),
        (
            "mysql://app:pw@127.0.0.1:3306/app",
            server(FillEngine::Mysql, "127.0.0.1", Some("3306"), "app", "app"),
        ),
        (
            "mariadb://root@localhost/blog",
            server(FillEngine::Mysql, "localhost", None, "root", "blog"),
        ),
        (
            "postgres://localhost",
            server(FillEngine::Postgres, "localhost", None, "", ""),
        ),
    ];
    for (url, mut want) in cases {
        let mut fill = parsed(url);
        fill.password = None;
        want.notes.clear();
        assert_eq!(fill, want, "{url}");
    }
}

#[test]
fn symfony_and_prisma_parameters_are_named_as_not_taken() {
    let fill =
        parsed("mysql://app:!ChangeMe!@127.0.0.1:3306/app?serverVersion=8.0.32&charset=utf8mb4");
    assert_eq!(password(&fill), Some("!ChangeMe!"));
    assert_eq!(fill.notes, ["not taken: serverVersion, charset"]);
    let fill = parsed("postgresql://johndoe:randompassword@localhost:5432/mydb?schema=public");
    assert_eq!(fill.database.as_deref(), Some("mydb"));
    assert_eq!(fill.notes, ["not taken: schema"]);
}

#[test]
fn a_password_keeps_hashes_slashes_and_ats() {
    for (url, want) in [
        ("postgres://u:a#b/c@h/d", "a#b/c"),
        ("postgres://u:p@ss@h/d", "p@ss"),
        ("postgres://u:%23%2F%40%25@h/d", "#/@%"),
        ("postgres://u:a:b@h", "a:b"),
        ("postgres://u:\"q'@h", "\"q'"),
    ] {
        let fill = parsed(url);
        assert_eq!(password(&fill), Some(want), "{url}");
        assert_eq!(fill.host.as_deref(), Some("h"), "{url}");
        assert_eq!(fill.user.as_deref(), Some("u"), "{url}");
    }
}

#[test]
fn names_are_percent_decoded() {
    let fill = parsed("postgres://us%20er@h/my%2Fdb");
    assert_eq!(fill.user.as_deref(), Some("us er"));
    assert_eq!(fill.database.as_deref(), Some("my/db"));
    assert!(parse_url("postgres://h/%zz").is_err());
    assert!(parse_url("postgres://h/%4").is_err());
}

#[test]
fn ipv6_hosts_and_several_hosts() {
    let fill = parsed("postgres://u@[::1]:6000/d");
    assert_eq!(fill.host.as_deref(), Some("::1"));
    assert_eq!(fill.port.as_deref(), Some("6000"));
    let fill = parsed("postgres://[fe80::1%25eth0]/d");
    assert_eq!(fill.host.as_deref(), Some("fe80::1%25eth0"));
    let fill = parsed("postgresql://h1:5432,h2:5433/d");
    assert_eq!(fill.host.as_deref(), Some("h1"));
    assert_eq!(fill.notes, ["only the first host is taken"]);
    assert!(parse_url("postgres://[::1/d").is_err());
}

#[test]
fn tls_modes_of_libpq_and_mysql() {
    for (query, want) in [
        ("sslmode=disable", TlsMode::Off),
        ("sslmode=allow", TlsMode::Prefer),
        ("sslmode=prefer", TlsMode::Prefer),
        ("sslmode=require", TlsMode::Require),
        ("sslmode=verify-full", TlsMode::Verify),
        ("ssl-mode=DISABLED", TlsMode::Off),
        ("ssl-mode=REQUIRED", TlsMode::Require),
        ("ssl-mode=VERIFY_IDENTITY", TlsMode::Verify),
    ] {
        let fill = parsed(&format!("postgres://h/d?{query}"));
        assert_eq!(fill.tls, Some(want), "{query}");
        assert!(fill.notes.is_empty(), "{query}");
    }
    for query in ["sslmode=verify-ca", "ssl-mode=VERIFY_CA"] {
        let fill = parsed(&format!("mysql://h/d?{query}"));
        assert_eq!(fill.tls, Some(TlsMode::Verify));
        assert_eq!(fill.notes.len(), 1, "{query}");
    }
    assert!(parse_url("postgres://h/d?sslmode=sometimes").is_err());
}

#[test]
fn sockets_by_host_parameter_or_encoded_path() {
    let fill = parsed("postgresql:///shop?host=/var/run/postgresql");
    assert_eq!(fill.host.as_deref(), Some("/var/run/postgresql"));
    assert_eq!(fill.database.as_deref(), Some("shop"));
    let fill = parsed("postgresql://%2Fvar%2Frun%2Fpostgresql/shop");
    assert_eq!(fill.host.as_deref(), Some("/var/run/postgresql"));
    let fill = parsed("mysql://root@%2Ftmp%2Fmysql.sock/shop");
    assert_eq!(fill.socket.as_deref(), Some("/tmp/mysql.sock"));
    assert_eq!(fill.host, None);
    let fill = parsed("mysql://root@localhost/shop?socket=/run/mysqld/mysqld.sock");
    assert_eq!(fill.socket.as_deref(), Some("/run/mysqld/mysqld.sock"));
}

#[test]
fn libpq_parameters_fill_the_server() {
    let fill = parsed("postgresql://?host=h&port=7000&user=u&password=p&dbname=d");
    assert_eq!(fill.host.as_deref(), Some("h"));
    assert_eq!(fill.port.as_deref(), Some("7000"));
    assert_eq!(fill.user.as_deref(), Some("u"));
    assert_eq!(password(&fill), Some("p"));
    assert_eq!(fill.database.as_deref(), Some("d"));
}

#[test]
fn sqlite_urls_name_their_file() {
    for (url, want) in [
        ("sqlite:///home/a/db.sqlite", "/home/a/db.sqlite"),
        ("sqlite://localhost/srv/db.sqlite", "/srv/db.sqlite"),
        ("sqlite:db.sqlite", "db.sqlite"),
        ("sqlite3:///x.db?mode=ro", "/x.db"),
    ] {
        let fill = parsed(url);
        assert_eq!(fill.engine, Some(FillEngine::Sqlite));
        assert_eq!(fill.path.as_deref(), Some(want), "{url}");
    }
    assert!(parse_url("sqlite::memory:").is_err());
    assert!(parse_url("sqlite://").is_err());
}

#[test]
fn a_url_may_have_64_kib() {
    let url = |len: usize| {
        let head = "postgres://h/";
        format!("{head}{}", "d".repeat(len - head.len()))
    };
    assert_eq!(url(65_536).len(), 65_536);
    assert!(parse_url(&url(65_536)).is_ok());
    assert_eq!(
        parse_url(&url(65_537)).err().as_deref(),
        Some("the URL is over 64 KiB")
    );
}

#[test]
fn only_a_port_may_follow_an_ipv6_host() {
    assert_eq!(
        parse_url("postgres://[::1]x/d").err().as_deref(),
        Some("a host is followed by more than its port")
    );
    assert_eq!(parsed("postgres://[::1]/d").port, None);
}

#[test]
fn postgres_takes_no_socket_parameter() {
    let fill = parsed("postgres://h/d?socket=/tmp/s");
    assert_eq!(fill.socket, None);
    assert_eq!(fill.notes, ["not taken: socket"]);
}

#[test]
fn port_zero_is_no_port() {
    for url in ["postgres://h:0/d", "postgres://h/d?port=0"] {
        assert_eq!(
            parse_url(url).err().as_deref(),
            Some("the URL's port is not a port"),
            "{url}"
        );
    }
    assert_eq!(parsed("postgres://h:1/d").port.as_deref(), Some("1"));
}

#[test]
fn errors_never_quote_the_url() {
    for url in [
        "hunter2",
        "hunter2:x",
        "postgres:hunter2",
        "postgres://u:hunter2/d",
        "postgres://h:hunter2",
        "postgres://h/d?sslmode=hunter2",
        "postgres://h/d?port=hunter2",
    ] {
        let err = parse_url(url)
            .err()
            .unwrap_or_else(|| panic!("{url} parsed"));
        assert!(!err.contains("hunter2"), "{url}: {err}");
    }
}

#[test]
fn debug_hides_the_password() {
    let fill = parsed("postgres://u:hunter2@h/d");
    assert!(!format!("{fill:?}").contains("hunter2"));
}

proptest! {
    #[test]
    fn any_text_parses_or_fails_without_panic(text in "\\PC{0,80}") {
        let _ = parse_url(&text);
        let _ = parse_url(&format!("postgres://{text}"));
        let _ = parse_url(&format!("mysql://u:{text}@h/d?{text}"));
    }

    #[test]
    fn an_encoded_password_comes_back(password in "\\PC{1,30}") {
        let mut encoded = String::new();
        for byte in password.bytes() {
            write!(encoded, "%{byte:02X}").ok();
        }
        let fill = parse_url(&format!("postgres://u:{encoded}@h/d"));
        prop_assert_eq!(
            fill.ok().and_then(|fill| fill.password).map(|p| p.as_str().to_owned()),
            Some(password)
        );
    }
}

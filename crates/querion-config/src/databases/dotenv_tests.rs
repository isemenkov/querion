use proptest::prelude::*;

use super::*;

fn parsed(text: &str) -> Fill {
    parse_env(text).unwrap_or_else(|err| panic!("{err}"))
}

fn password(fill: &Fill) -> Option<&str> {
    fill.password.as_ref().map(|password| password.as_str())
}

fn value(text: &str, name: &str) -> Option<String> {
    read(text)
        .unwrap_or_else(|err| panic!("{err}"))
        .get(name)
        .map(str::to_owned)
}

const LARAVEL: &str = "APP_NAME=Laravel
APP_ENV=local

DB_CONNECTION=mysql
DB_HOST=127.0.0.1
DB_PORT=3306
DB_DATABASE=laravel
DB_USERNAME=root
DB_PASSWORD=\"s3cr#t\"
";

#[test]
fn laravel_fills_the_server_from_its_db_values() {
    let fill = parsed(LARAVEL);
    assert_eq!(fill.engine, Some(FillEngine::Mysql));
    assert_eq!(fill.host.as_deref(), Some("127.0.0.1"));
    assert_eq!(fill.port.as_deref(), Some("3306"));
    assert_eq!(fill.database.as_deref(), Some("laravel"));
    assert_eq!(fill.user.as_deref(), Some("root"));
    assert_eq!(password(&fill), Some("s3cr#t"));
}

#[test]
fn laravel_pgsql_and_its_socket() {
    let fill = parsed("DB_CONNECTION=pgsql\nDB_HOST=db\nDB_PASSWORD=\n");
    assert_eq!(fill.engine, Some(FillEngine::Postgres));
    assert_eq!(fill.host.as_deref(), Some("db"));
    assert_eq!(fill.password, None);
    let fill = parsed("DB_CONNECTION=mariadb\nDB_SOCKET=/run/mysqld/mysqld.sock\n");
    assert_eq!(fill.socket.as_deref(), Some("/run/mysqld/mysqld.sock"));
}

#[test]
fn laravel_sqlite_defaults_to_its_file() {
    let fill = parsed("DB_CONNECTION=sqlite\n# DB_DATABASE=x\n");
    assert_eq!(fill.engine, Some(FillEngine::Sqlite));
    assert_eq!(fill.path.as_deref(), Some("database/database.sqlite"));
    let fill = parsed("DB_CONNECTION=sqlite\nDB_DATABASE=/srv/app.db\n");
    assert_eq!(fill.path.as_deref(), Some("/srv/app.db"));
}

#[test]
fn a_url_wins_over_the_db_values() {
    let fill = parsed(&format!(
        "{LARAVEL}DATABASE_URL=\"postgresql://app:!ChangeMe!@127.0.0.1:5432/app?serverVersion=16&charset=utf8\"\n"
    ));
    assert_eq!(fill.engine, Some(FillEngine::Postgres));
    assert_eq!(password(&fill), Some("!ChangeMe!"));
    let fill = parsed("DB_URL=mysql://u@h/d\nDB_CONNECTION=pgsql\n");
    assert_eq!(fill.engine, Some(FillEngine::Mysql));
    let fill = parsed("DATABASE_URL=\nDB_CONNECTION=pgsql\n");
    assert_eq!(fill.engine, Some(FillEngine::Postgres));
}

#[test]
fn rails_and_prisma_urls() {
    let fill = parsed("export DATABASE_URL=postgres://rails:pw@localhost/app_development\n");
    assert_eq!(fill.database.as_deref(), Some("app_development"));
    let fill =
        parsed("# Prisma\nDATABASE_URL=\"mysql://johndoe:randompassword@localhost:3306/mydb\"\n");
    assert_eq!(fill.user.as_deref(), Some("johndoe"));
}

#[test]
fn no_database_or_a_foreign_engine_is_said() {
    assert!(parse_env("APP_ENV=local\n").is_err());
    assert!(parse_env("DB_CONNECTION=sqlsrv\n").is_err());
    assert!(parse_env("DB_CONNECTION=mysql\nDB_PORT=http\n").is_err());
}

#[test]
fn quotes_escapes_and_comments() {
    let text = "A='single # $x \\n'\nB=\"double \\\"q\\\" \\\\ \\n\"\nC=plain # comment\nD=a#b\nE=  spaced  \nF=\"multi\nline\"\nG=after\n";
    assert_eq!(value(text, "A").as_deref(), Some("single # $x \\n"));
    assert_eq!(value(text, "B").as_deref(), Some("double \"q\" \\ \n"));
    assert_eq!(value(text, "C").as_deref(), Some("plain"));
    assert_eq!(value(text, "D").as_deref(), Some("a#b"));
    assert_eq!(value(text, "E").as_deref(), Some("spaced"));
    assert_eq!(value(text, "F").as_deref(), Some("multi\nline"));
    assert_eq!(value(text, "G").as_deref(), Some("after"));
}

#[test]
fn crlf_lines_and_export() {
    let text = "export A=1\r\nB=\"2\"\r\n  export   C = 3\r\n";
    assert_eq!(value(text, "A").as_deref(), Some("1"));
    assert_eq!(value(text, "B").as_deref(), Some("2"));
    assert_eq!(value(text, "C").as_deref(), Some("3"));
}

#[test]
fn names_of_the_same_file_are_followed_and_nothing_else() {
    let text = "USER=app\nPASS=\"p${USER}\"\nURL=postgres://${USER}:${PASS}@h/d\nRAW='${USER}'\nHOME_DIR=${HOME}\nCMD=$(id)\nESC=\"\\${USER}\"\n";
    assert_eq!(value(text, "PASS").as_deref(), Some("papp"));
    assert_eq!(
        value(text, "URL").as_deref(),
        Some("postgres://app:papp@h/d")
    );
    assert_eq!(value(text, "RAW").as_deref(), Some("${USER}"));
    assert_eq!(value(text, "HOME_DIR").as_deref(), Some("${HOME}"));
    assert_eq!(value(text, "CMD").as_deref(), Some("$(id)"));
    assert_eq!(value(text, "ESC").as_deref(), Some("${USER}"));
}

#[test]
fn a_cycle_ends_as_written() {
    let text = "A=${B}\nB=${A}\n";
    assert_eq!(value(text, "A").as_deref(), Some("${B}"));
    assert_eq!(value(text, "B").as_deref(), Some("${B}"));
}

#[test]
fn a_quote_not_closed_is_an_error_without_the_value() {
    let err = parse_env("A=1\nDB_PASSWORD=\"hunter2\n")
        .err()
        .unwrap_or_default();
    assert_eq!(err, ".env line 2: a quote is not closed");
}

#[test]
fn errors_count_the_lines_of_quoted_values() {
    let line_of = |text: &str| parse_env(text).err().unwrap_or_default();
    assert_eq!(
        line_of("A=\"x\"\nB='y'\nC=\"open\n"),
        ".env line 3: a quote is not closed"
    );
    assert_eq!(
        line_of("A=\"multi\nline\"\nB='two\nlines'\nC=\"open\n"),
        ".env line 5: a quote is not closed"
    );
    assert_eq!(
        line_of("A=\"x\" # c\nB='y'   \nC='open\n"),
        ".env line 3: a quote is not closed"
    );
    assert_eq!(value("A=\"x\" # c\nB=2\n", "B").as_deref(), Some("2"));
    assert_eq!(value("A=\"x\"\nB=2", "B").as_deref(), Some("2"));
    assert_eq!(value("A='x'\nB=2", "B").as_deref(), Some("2"));
    assert_eq!(value("A=\"x\"", "A").as_deref(), Some("x"));
    assert_eq!(value("A=\"x\" B=2", "B"), None);
    assert_eq!(value("A='x' B=2", "B"), None);
}

#[test]
fn names_start_with_a_letter_or_underscore() {
    let text = "1A=x\nA-B=x\n_A=x\nA.b_2=x\n";
    assert_eq!(value(text, "1A"), None);
    assert_eq!(value(text, "A-B"), None);
    assert_eq!(value(text, "_A").as_deref(), Some("x"));
    assert_eq!(value(text, "A.b_2").as_deref(), Some("x"));
}

#[test]
fn port_zero_is_no_port() {
    assert_eq!(
        parse_env("DB_CONNECTION=mysql\nDB_PORT=0\n")
            .err()
            .as_deref(),
        Some("DB_PORT is not a port")
    );
    assert_eq!(
        parsed("DB_CONNECTION=mysql\nDB_PORT=1\n").port.as_deref(),
        Some("1")
    );
}

#[test]
fn errors_never_quote_a_value() {
    for text in [
        "DATABASE_URL=hunter2",
        "DATABASE_URL=postgres://u:hunter2/d",
        "DB_CONNECTION=hunter2",
        "DB_CONNECTION=mysql\nDB_PORT=hunter2",
    ] {
        let err = parse_env(text)
            .err()
            .unwrap_or_else(|| panic!("{text} parsed"));
        assert!(!err.contains("hunter2"), "{text}: {err}");
    }
}

proptest! {
    #[test]
    fn any_text_reads_without_panic(text in "\\PC{0,200}") {
        let _ = parse_env(&text);
    }

    #[test]
    fn any_lines_read_without_panic(lines in proptest::collection::vec("[A-Z_]{1,4}=[\"'$#{}\\\\ a-z\r]{0,12}", 0..8)) {
        let _ = parse_env(&lines.join("\n"));
    }
}

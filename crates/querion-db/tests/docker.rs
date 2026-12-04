//! Servers in containers, as Querion hands them over: a list of ways in,
//! tried in order, and the container's password asked for when the
//! server wants one.

use std::io::Read;
use std::net::{Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use querion_db_protocol::{Address, Answer, Docker, FromHelper, Server, Target, ToHelper, Way};

use crate::common::{Helper, SESSION, TestDir, text};
use crate::server::{Mysql, Postgres};

const PASSWORD: &str = "s3cret";

fn ok<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|err| panic!("{err}"))
}

fn helper_in(home: &std::path::Path) -> Helper {
    Helper::with(|command| {
        command.env("HOME", home).env_remove("PGPASSFILE");
    })
}

fn tcp(label: &str, port: u16) -> Way {
    Way {
        label: label.to_owned(),
        address: Address::Tcp {
            host: "127.0.0.1".to_owned(),
            port,
        },
    }
}

/// A port nothing listens on.
fn refused() -> u16 {
    ok(ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))).local_addr()).port()
}

/// A server that keeps quiet: with `close`, it closes each connection at
/// once, else it holds it a while; what clients sent is kept.
fn quiet(close: bool) -> (u16, Arc<Mutex<Vec<u8>>>) {
    let listener = ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)));
    let port = ok(listener.local_addr()).port();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let keep = Arc::clone(&heard);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let keep = Arc::clone(&keep);
            thread::spawn(move || {
                let wait = if close { 200 } else { 4000 };
                stream
                    .set_read_timeout(Some(Duration::from_millis(wait)))
                    .ok();
                let mut got = [0; 4096];
                let deadline = Instant::now() + Duration::from_millis(wait);
                while Instant::now() < deadline {
                    match stream.read(&mut got) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if let Ok(mut heard) = keep.lock() {
                                heard.extend_from_slice(&got[..read]);
                            }
                        }
                    }
                }
            });
        }
    });
    (port, heard)
}

fn in_container(server: Server, ways: Vec<Way>, password: bool) -> Server {
    Server {
        host: "db".to_owned(),
        docker: Some(Docker {
            container: "shop/db".to_owned(),
            context: None,
            ways,
            password,
            network: false,
        }),
        ..server
    }
}

/// The greeting once opened, `PASSWORD` answered when asked.
fn opened(helper: &mut Helper) -> String {
    loop {
        match helper.next() {
            FromHelper::Opened { server, .. } => return server,
            FromHelper::Secret { ask, .. } => helper.send(&ToHelper::Answer {
                ask,
                answer: Some(answer(PASSWORD)),
            }),
            FromHelper::Notice { .. } | FromHelper::Keep { .. } => {}
            other => panic!("{other:?}"),
        }
    }
}

fn answer(password: &str) -> Answer {
    Answer::new(zeroize::Zeroizing::new(password.as_bytes().to_vec()))
}

fn with_password(postgres: &Postgres) {
    postgres.psql(&format!(
        "SET password_encryption = 'scram-sha-256'; CREATE ROLE shop LOGIN PASSWORD '{PASSWORD}'"
    ));
}

#[test]
fn postgres_ways_are_tried_in_order_past_refused_closed_and_silent_ones() {
    let postgres = Postgres::start();
    with_password(&postgres);
    let home = TestDir::new();
    let (closed, _) = quiet(true);
    let (silent, _) = quiet(false);
    let ways = vec![
        tcp("refused", refused()),
        tcp("closed", closed),
        tcp("silent", silent),
        tcp("server", postgres.port),
    ];
    let server = in_container(postgres.tcp("127.0.0.1", "shop"), ways, false);
    let mut helper = helper_in(home.path());
    helper.open_target(SESSION, Target::Postgres(server));
    let greeting = opened(&mut helper);
    assert!(greeting.starts_with("PostgreSQL"), "{greeting}");
    let (_, rows) = helper.select("SELECT 1");
    assert_eq!(rows, [[text("1")]]);
    drop(helper.stdin.take());
    assert_eq!(helper.exit(), Some(0));
    let stderr = helper.stderr();
    assert!(stderr.contains("pg: connected by server"), "{stderr}");
}

#[test]
fn mariadb_ways_go_on_until_the_server_speaks_and_hear_no_password_before() {
    let my = Mysql::start();
    let user = my.user("docker", PASSWORD, "");
    let home = TestDir::new();
    let (closed, closed_heard) = quiet(true);
    let (silent, silent_heard) = quiet(false);
    let ways = vec![
        tcp("closed", closed),
        tcp("silent", silent),
        tcp("server", my.port),
    ];
    let server = in_container(my.tcp("127.0.0.1", &user), ways, false);
    let mut helper = helper_in(home.path());
    helper.open_target(SESSION, Target::Mysql(server));
    loop {
        match helper.next() {
            FromHelper::Secret { ask, .. } => helper.send(&ToHelper::Answer {
                ask,
                answer: Some(answer(PASSWORD)),
            }),
            FromHelper::Opened { .. } => break,
            FromHelper::Notice { .. } | FromHelper::Keep { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    let (_, rows) = helper.select("SELECT 1");
    assert_eq!(rows, [[text("1")]]);
    for heard in [closed_heard, silent_heard] {
        let heard = heard
            .lock()
            .map_or_else(|_| Vec::new(), |heard| heard.clone());
        assert_eq!(heard, b"", "a way that never spoke heard the client");
    }
}

#[test]
fn the_containers_password_is_asked_of_querion_when_the_server_wants_one() {
    let postgres = Postgres::start();
    with_password(&postgres);
    let home = TestDir::new();
    let ways = vec![tcp("server", postgres.port)];
    let server = in_container(postgres.tcp("127.0.0.1", "shop"), ways, true);
    let mut helper = helper_in(home.path());
    helper.open_target(SESSION, Target::Postgres(server));
    let ask = match helper.next() {
        FromHelper::ContainerPassword { ask, session, user } => {
            assert_eq!((session, user.as_str()), (SESSION, "shop"));
            ask
        }
        other => panic!("{other:?}"),
    };
    helper.send(&ToHelper::Answer {
        ask,
        answer: Some(answer(PASSWORD)),
    });
    let greeting = opened(&mut helper);
    assert!(greeting.starts_with("PostgreSQL"), "{greeting}");
}

#[test]
fn a_wrong_container_password_falls_through_to_asking_the_user() {
    let postgres = Postgres::start();
    with_password(&postgres);
    let home = TestDir::new();
    let ways = vec![tcp("server", postgres.port)];
    let server = in_container(postgres.tcp("127.0.0.1", "shop"), ways, true);
    let mut helper = helper_in(home.path());
    helper.open_target(SESSION, Target::Postgres(server.clone()));
    let mut asked_container = false;
    loop {
        match helper.next() {
            FromHelper::ContainerPassword { ask, .. } => {
                asked_container = true;
                helper.send(&ToHelper::Answer {
                    ask,
                    answer: Some(answer("wrong")),
                });
            }
            FromHelper::Secret { ask, .. } => helper.send(&ToHelper::Answer {
                ask,
                answer: Some(answer(PASSWORD)),
            }),
            FromHelper::Opened { .. } => break,
            FromHelper::Notice { .. } | FromHelper::Keep { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(asked_container);
    let without = Server {
        docker: server.docker.map(|docker| Docker {
            password: false,
            ..docker
        }),
        ..server
    };
    let mut helper = helper_in(home.path());
    helper.open_target(SESSION, Target::Postgres(without));
    match helper.next() {
        FromHelper::Secret { .. } => {}
        other => panic!("docker-password = false asked {other:?}"),
    }
}

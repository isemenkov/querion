use super::*;

const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1538 00000000:0000 0A 00000000:00000000 00:00000000 00000000   970        0 2201 1 0000000000000000 100 0 0 10 0
   1: 00000000:0CEA 00000000:0000 0A 00000000:00000000 00:00000000 00000000   970        0 2202 1 0000000000000000 100 0 0 10 0
   2: 0A00000A:1539 00000000:0000 0A 00000000:00000000 00:00000000 00000000   970        0 2203 1 0000000000000000 100 0 0 10 0
   3: 0100007F:1538 0100007F:D431 01 00000000:00000000 00:00000000 00000000   970        0 2204 1 0000000000000000 20 4 30 10 -1
   4: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 2205 1 0000000000000000 100 0 0 10 0
   5: 0100007F:ZZZZ 00000000:0000 0A
   6: 0100007F
";

const TCP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:1538 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000   970        0 3301 1 0000000000000000 100 0 0 10 0
   1: 00000000000000000000000000000000:0CEB 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000   970        0 3302 1 0000000000000000 100 0 0 10 0
   2: 000080FE00000000FF005452B1A3FEFE:0CEA 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000   970        0 3303 1 0000000000000000 100 0 0 10 0
   3: 0000000000000000FFFF00000A00000A:1538 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000   970        0 3304 1 0000000000000000 100 0 0 10 0
";

const UNIX: &str = "Num       RefCount Protocol Flags    Type St Inode Path
0000000000000000: 00000002 00000000 00010000 0001 01  4410 /run/postgresql/.s.PGSQL.5432
0000000000000000: 00000002 00000000 00010000 0001 01 14411 /run/mysqld/mysqld.sock
0000000000000000: 00000003 00000000 00000000 0001 03 14412 /run/mysqld/mysqld.sock
0000000000000000: 00000002 00000000 00010000 0001 01 14413 @/tmp/.s.PGSQL.5433
0000000000000000: 00000002 00000000 00010000 0001 01 14414
0000000000000000: 00000002 00000000 00010000 0001 01 14415 /var/run/my dir/mariadb.sock
0000000000000000: 00000002 00000000 00010000 0001 01 14416 /tmp/.s.PGSQL.5433.lock
0000000000000000: 00000002 00000000 00010000 0001 01 14417 /tmp/.s.PGSQL.x
0000000000000000: 00000002 00000000 00010000 0001 01 14418 /run/other.sock
0000000000000000: 00000002 00000000 00010000 0001 01 14419 /.s.PGSQL.5434
garbage
";

fn tcp(engine: Engine, host: &str, port: u16) -> Listener {
    Listener {
        engine,
        at: Listen::Tcp {
            host: host.to_owned(),
            port,
        },
    }
}

#[test]
fn only_listening_tcp_entries_are_read_in_the_kernel_s_byte_order() {
    let ports = tcp_listening(TCP);
    assert_eq!(
        ports,
        [
            (IpAddr::from([127, 0, 0, 1]), 5432),
            (IpAddr::from([0, 0, 0, 0]), 3306),
            (IpAddr::from([10, 0, 0, 10]), 5433),
            (IpAddr::from([0, 0, 0, 0]), 22),
        ]
    );
}

#[test]
fn ipv6_words_are_read_one_by_one_and_mapped_addresses_are_ipv4() {
    let ports = tcp_listening(TCP6);
    let address = |text: &str| text.parse::<IpAddr>().unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        ports,
        [
            (address("::1"), 5432),
            (address("::"), 3307),
            (address("fe80::5254:ff:fefe:a3b1"), 3306),
            (address("10.0.0.10"), 5432),
        ]
    );
}

#[test]
fn listening_named_unix_sockets_are_read_with_their_whole_path() {
    assert_eq!(
        unix_listening(UNIX),
        [
            "/run/postgresql/.s.PGSQL.5432",
            "/run/mysqld/mysqld.sock",
            "/var/run/my dir/mariadb.sock",
            "/tmp/.s.PGSQL.5433.lock",
            "/tmp/.s.PGSQL.x",
            "/run/other.sock",
            "/.s.PGSQL.5434",
        ]
    );
}

#[test]
fn servers_are_known_by_socket_name_and_port_and_counted_once() {
    let found = listeners(TCP, TCP6, UNIX);
    assert_eq!(
        found,
        [
            Listener {
                engine: Engine::Postgres,
                at: Listen::Directory {
                    path: "/".to_owned(),
                    port: 5434
                },
            },
            Listener {
                engine: Engine::Postgres,
                at: Listen::Directory {
                    path: "/run/postgresql".to_owned(),
                    port: 5432
                },
            },
            tcp(Engine::Postgres, "10.0.0.10", 5432),
            tcp(Engine::Postgres, "10.0.0.10", 5433),
            tcp(Engine::Postgres, "127.0.0.1", 5432),
            Listener {
                engine: Engine::Mysql,
                at: Listen::Socket("/run/mysqld/mysqld.sock".to_owned()),
            },
            Listener {
                engine: Engine::Mysql,
                at: Listen::Socket("/var/run/my dir/mariadb.sock".to_owned()),
            },
            tcp(Engine::Mysql, "127.0.0.1", 3306),
            tcp(Engine::Mysql, "::1", 3307),
            tcp(Engine::Mysql, "fe80::5254:ff:fefe:a3b1", 3306),
        ]
    );
}

#[test]
fn the_script_s_output_is_split_by_its_markers() {
    let output = format!("#querion tcp\n{TCP}#querion tcp6\n#querion unix\n{UNIX}");
    let found = parse(&output).unwrap_or_default();
    assert_eq!(found, listeners(TCP, "", UNIX));
    assert_eq!(parse(""), Err(Unread::NotRun));
    assert_eq!(parse("sh: cat: not found\n"), Err(Unread::NotRun));
    assert_eq!(
        parse("#querion tcp\n#querion tcp6\n#querion unix\n"),
        Err(Unread::NoProcNet)
    );
    assert_eq!(
        parse("#querion tcp\n  sl  local_address\n#querion tcp6\n#querion unix\n"),
        Ok(Vec::new())
    );
}

#[test]
fn a_listener_says_where_it_is() {
    let shown: Vec<String> = [
        Listen::Directory {
            path: "/run/postgresql".to_owned(),
            port: 5432,
        },
        Listen::Socket("/run/mysqld/mysqld.sock".to_owned()),
        Listen::Tcp {
            host: "127.0.0.1".to_owned(),
            port: 3306,
        },
        Listen::Tcp {
            host: "::1".to_owned(),
            port: 5432,
        },
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(
        shown,
        [
            "socket /run/postgresql, port 5432",
            "socket /run/mysqld/mysqld.sock",
            "127.0.0.1:3306",
            "[::1]:5432",
        ]
    );
}

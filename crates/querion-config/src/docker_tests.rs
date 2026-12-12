use proptest::prelude::*;

use super::*;
use crate::Engine;

const ID: &str = "4f1c0d7a9b2e3f4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a";
const NET: &str = "9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b";

fn inspect(networks: &str, ports: &str, mode: &str) -> String {
    format!(
        "{{\"Id\":\"{ID}\",\"Name\":\"/shop-db-1\",\"Status\":\"running\",\"Pid\":4242,\
         \"Health\":\"healthy\",\"NetworkMode\":\"{mode}\",\"Networks\":{networks},\
         \"Ports\":{ports},\"Labels\":{{\"com.docker.compose.project\":\"shop\"}},\
         \"Image\":\"postgres:17\"}}\n"
    )
}

fn bridge(ip: &str, ipv6: &str) -> String {
    format!(
        "{{\"shop_default\":{{\"NetworkID\":\"{NET}\",\"IPAddress\":\"{ip}\",\
         \"GlobalIPv6Address\":\"{ipv6}\",\"Gateway\":\"172.18.0.1\"}}}}"
    )
}

fn parsed(text: &str) -> Inspected {
    parse_inspect(text).unwrap_or_else(|err| panic!("{err}"))
}

fn facts<'a>(
    inspected: &'a Inspected,
    interfaces: &'a BTreeMap<String, bool>,
    local: bool,
    rootless: bool,
) -> Facts<'a> {
    Facts {
        inspected,
        port: 5432,
        local,
        rootless,
        interfaces,
    }
}

fn here() -> BTreeMap<String, bool> {
    BTreeMap::from([(NET.to_owned(), true)])
}

fn v4(text: &str) -> IpAddr {
    IpAddr::V4(text.parse().unwrap_or_else(|err| panic!("{err}")))
}

fn v6(text: &str) -> IpAddr {
    IpAddr::V6(text.parse().unwrap_or_else(|err| panic!("{err}")))
}

#[test]
fn names_never_read_as_options() {
    for name in ["a", "shop-db-1", "A_1.b", "9", ID] {
        assert!(is_name(name), "{name}");
    }
    for name in ["", "-H", ".a", "_a", "a;b", "a b", "ä", "a/b", "a\n", "a:b"] {
        assert!(!is_name(name), "{name:?}");
        assert!(name_problem(name).is_some(), "{name:?}");
    }
}

#[test]
fn compose_takes_a_project_and_a_service() {
    assert_eq!(
        Container::compose("shop/db"),
        Ok(Container::Compose {
            project: "shop".to_owned(),
            service: "db".to_owned(),
        })
    );
    for bad in ["shop", "/db", "shop/", "shop/-db", "a/b/c", "-p/db"] {
        assert!(Container::compose(bad).is_err(), "{bad}");
    }
    let compose = Container::compose("shop/db").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(compose.host(), "db");
    assert_eq!(compose.to_string(), "shop/db");
    assert_eq!(Container::Name("x".to_owned()).host(), "x");
}

#[test]
fn a_bridge_address_comes_before_the_published_port_and_the_relay_last() {
    let text = inspect(
        &bridge("172.18.0.2", "fd00::2"),
        "{\"5432/tcp\":[{\"HostIp\":\"0.0.0.0\",\"HostPort\":\"5433\"},{\"HostIp\":\"::\",\"HostPort\":\"5433\"}]}",
        "shop_default",
    );
    let inspected = parsed(&text);
    assert_eq!(inspected.pid, 4242);
    assert_eq!(inspected.health, "healthy");
    let interfaces = here();
    assert_eq!(
        ways(&facts(&inspected, &interfaces, true, false)),
        [
            Way::Address(v4("172.18.0.2"), 5432),
            Way::Address(v6("fd00::2"), 5432),
            Way::Published(v4("127.0.0.1"), 5433),
            Way::Published(v6("::1"), 5433),
            Way::Relay(5432),
        ]
    );
}

#[test]
fn a_daemon_elsewhere_has_the_relay_alone() {
    let text = inspect(
        &bridge("172.18.0.2", ""),
        "{\"5432/tcp\":[{\"HostIp\":\"0.0.0.0\",\"HostPort\":\"5433\"}]}",
        "host",
    );
    let inspected = parsed(&text);
    let interfaces = here();
    assert_eq!(
        ways(&facts(&inspected, &interfaces, false, false)),
        [Way::Relay(5432)]
    );
}

#[test]
fn rootless_and_missing_interfaces_skip_the_address() {
    let text = inspect(&bridge("172.18.0.2", ""), "{}", "shop_default");
    let inspected = parsed(&text);
    let interfaces = here();
    assert_eq!(
        ways(&facts(&inspected, &interfaces, true, true)),
        [Way::Relay(5432)]
    );
    let none = BTreeMap::new();
    assert_eq!(
        ways(&facts(&inspected, &none, true, false)),
        [Way::Relay(5432)]
    );
}

#[test]
fn host_networking_uses_loopback_and_none_the_relay() {
    let host = parsed(&inspect("{\"host\":{}}", "{}", "host"));
    let interfaces = here();
    assert_eq!(
        ways(&facts(&host, &interfaces, true, false)),
        [Way::Loopback(5432), Way::Relay(5432)]
    );
    for mode in ["none", "container:abc"] {
        let inspected = parsed(&inspect("{}", "null", mode));
        assert_eq!(
            ways(&facts(&inspected, &interfaces, true, false)),
            [Way::Relay(5432)],
            "{mode}"
        );
    }
}

#[test]
fn a_port_published_on_one_address_is_used_there() {
    let text = inspect(
        "null",
        "{\"5432/tcp\":[{\"HostIp\":\"192.168.1.5\",\"HostPort\":\"6000\"}],\"8080/tcp\":null}",
        "bridge",
    );
    let inspected = parsed(&text);
    let interfaces = BTreeMap::new();
    assert_eq!(
        ways(&facts(&inspected, &interfaces, true, false)),
        [Way::Published(v4("192.168.1.5"), 6000), Way::Relay(5432)]
    );
    let unpublished = parsed(&inspect("null", "{\"5432/tcp\":null}", "bridge"));
    assert_eq!(
        ways(&facts(&unpublished, &interfaces, true, false)),
        [Way::Relay(5432)]
    );
}

#[test]
fn only_bridges_have_an_interface() {
    let networks = parse_networks(&format!(
        "{{\"Id\":\"{NET}\",\"Driver\":\"bridge\",\"Bridge\":\"\"}}\n\
         {{\"Id\":\"{ID}\",\"Driver\":\"bridge\",\"Bridge\":\"docker0\"}}\n\
         {{\"Id\":\"{ID}\",\"Driver\":\"overlay\",\"Bridge\":\"\"}}\n\
         {{\"Id\":\"{ID}\",\"Driver\":\"macvlan\",\"Bridge\":\"\"}}\n\
         not json\n"
    ));
    let interfaces: Vec<Option<String>> = networks.iter().map(Network::interface).collect();
    assert_eq!(
        interfaces,
        [
            Some("br-9a8b7c6d5e4f".to_owned()),
            Some("docker0".to_owned()),
            None,
            None
        ]
    );
}

#[test]
fn states_say_why_a_container_is_not_used() {
    let mut inspected = parsed(&inspect("null", "null", "bridge"));
    assert_eq!(not_running(&inspected, "shop/db"), None);
    for (status, said) in [
        ("paused", "container shop/db is paused"),
        ("restarting", "container shop/db is restarting"),
        ("exited", "container shop/db is not running"),
        ("created", "container shop/db is not running"),
    ] {
        inspected.status = status.to_owned();
        assert_eq!(not_running(&inspected, "shop/db").as_deref(), Some(said));
    }
}

#[test]
fn a_service_is_one_container_not_of_compose_run() {
    let listed = |lines: &[(&str, &str, &str)]| {
        let text: Vec<String> = lines
            .iter()
            .map(|(id, state, oneoff)| {
                format!("{{\"Id\":\"{id}\",\"State\":\"{state}\",\"Oneoff\":\"{oneoff}\"}}")
            })
            .collect();
        parse_ps(&text.join("\n"))
    };
    assert_eq!(pick_service(&listed(&[])), Pick::None);
    assert_eq!(
        pick_service(&listed(&[
            ("a", "exited", "False"),
            ("b", "running", "True")
        ])),
        Pick::Id("a".to_owned())
    );
    assert_eq!(
        pick_service(&listed(&[("a", "exited", ""), ("b", "running", "")])),
        Pick::Id("b".to_owned())
    );
    assert_eq!(
        pick_service(&listed(&[("a", "running", ""), ("b", "running", "")])),
        Pick::Many(2)
    );
    assert_eq!(
        pick_service(&listed(&[("a", "exited", ""), ("b", "exited", "")])),
        Pick::Many(2)
    );
    assert_eq!(
        pick_service(&listed(&[("b", "running", "True")])),
        Pick::None
    );
}

#[test]
fn contexts_say_where_the_daemon_is() {
    let context = |text| parse_context(text).unwrap_or_else(|err| panic!("{err}"));
    let unix =
        context("{\"Name\":\"default\",\"Host\":\"unix:///var/run/docker.sock\",\"Tls\":false}");
    assert!(unix.is_unix());
    assert!(!unix.is_plain_network(false));
    let tcp = context("{\"Name\":\"far\",\"Host\":\"tcp://10.0.0.5:2375\",\"Tls\":false}");
    assert!(!tcp.is_unix());
    assert!(tcp.is_plain_network(false));
    assert!(!tcp.is_plain_network(true));
    let tls = context("{\"Name\":\"far\",\"Host\":\"tcp://10.0.0.5:2376\",\"Tls\":true}");
    assert!(!tls.is_plain_network(false));
    let ssh = context("{\"Name\":\"far\",\"Host\":\"ssh://me@far\",\"Tls\":false}");
    assert!(!ssh.is_unix() && !ssh.is_plain_network(false));
    assert!(parse_context("").is_err());
}

#[test]
fn rootless_is_read_from_the_security_options() {
    assert!(is_rootless(
        "[\"name=seccomp,profile=builtin\",\"name=rootless\",\"name=cgroupns\"]\n"
    ));
    assert!(!is_rootless("[\"name=seccomp,profile=builtin\"]"));
    assert!(!is_rootless("null"));
    assert!(!is_rootless(""));
}

#[test]
fn the_cgroup_names_the_full_id() {
    let v2 = format!("0::/system.slice/docker-{ID}.scope\n");
    let v1 = format!("12:memory:/docker/{ID}\n11:cpu:/docker/{ID}\n");
    let rootless = format!("0::/user.slice/user-1000.slice/user@1000.service/docker-{ID}.scope\n");
    for text in [&v2, &v1, &rootless] {
        assert!(cgroup_names(text, ID), "{text}");
    }
    assert!(!cgroup_names(&v2, NET));
    assert!(!cgroup_names("0::/\n", ID));
    assert!(!cgroup_names(&v2, &ID[..12]));
    assert!(!cgroup_names("", ""));
}

#[test]
fn the_variables_template_names_only_what_is_asked() {
    let format = variables_format(&["POSTGRES_USER"], &["POSTGRES_PASSWORD"]);
    assert!(format.contains("(eq (index (split . \"=\") 0) \"POSTGRES_USER\")"));
    assert!(format.contains("{{else if (eq (index (split . \"=\") 0) \"POSTGRES_PASSWORD\")}}"));
    assert!(format.starts_with("{{range .Config.Env}}"));
    let two = variables_format(&["A", "B"], &[]);
    assert!(two.contains("{{if (or (eq"), "{two}");
    assert!(two.contains("{{else if false}}"), "{two}");
    assert_eq!(
        variable_format("X"),
        "{{range .Config.Env}}{{if eq (index (split . \"=\") 0) \"X\"}}{{.}}{{end}}{{end}}"
    );
}

#[test]
fn printed_variables_are_read_with_equals_in_values() {
    let found = parse_variables(
        "\"POSTGRES_USER=shop\"\n\"POSTGRES_PASSWORD\"\n\"POSTGRES_DB=a=b\"\nnoise\n",
    );
    assert_eq!(found.get("POSTGRES_USER"), Some(&Some("shop".to_owned())));
    assert_eq!(found.get("POSTGRES_PASSWORD"), Some(&None));
    assert_eq!(found.get("POSTGRES_DB"), Some(&Some("a=b".to_owned())));
    assert_eq!(variable_value(b"X=a=b\n", "X"), Some(&b"a=b"[..]));
    assert_eq!(variable_value(b"X=\n", "X"), Some(&b""[..]));
    assert_eq!(variable_value(b"XY=a\n", "X"), None);
    assert_eq!(variable_value(b"", "X"), None);
}

fn variables(pairs: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.map(str::to_owned)))
        .collect()
}

#[test]
fn a_password_is_only_for_the_user_it_was_made_for() {
    let postgres = variables(&[("POSTGRES_PASSWORD", None)]);
    assert_eq!(
        password_source(Engine::Postgres, "postgres", &postgres),
        Some(PasswordSource::Variable("POSTGRES_PASSWORD".to_owned()))
    );
    assert_eq!(password_source(Engine::Postgres, "shop", &postgres), None);
    let named = variables(&[
        ("POSTGRES_USER", Some("shop")),
        ("POSTGRES_PASSWORD_FILE", None),
    ]);
    assert_eq!(
        password_source(Engine::Postgres, "shop", &named),
        Some(PasswordSource::File("POSTGRES_PASSWORD_FILE".to_owned()))
    );
    assert_eq!(password_source(Engine::Postgres, "postgres", &named), None);
    let mysql = variables(&[
        ("MYSQL_USER", Some("shop")),
        ("MYSQL_PASSWORD", None),
        ("MYSQL_ROOT_PASSWORD", None),
    ]);
    assert_eq!(
        password_source(Engine::Mysql, "shop", &mysql),
        Some(PasswordSource::Variable("MYSQL_PASSWORD".to_owned()))
    );
    assert_eq!(
        password_source(Engine::Mysql, "root", &mysql),
        Some(PasswordSource::Variable("MYSQL_ROOT_PASSWORD".to_owned()))
    );
    assert_eq!(password_source(Engine::Mysql, "other", &mysql), None);
    let no_user = variables(&[("MYSQL_PASSWORD", None)]);
    assert_eq!(password_source(Engine::Mysql, "", &no_user), None);
    let mariadb = variables(&[("MARIADB_ROOT_PASSWORD_FILE", None)]);
    assert_eq!(
        password_source(Engine::Mysql, "root", &mariadb),
        Some(PasswordSource::File(
            "MARIADB_ROOT_PASSWORD_FILE".to_owned()
        ))
    );
    assert_eq!(password_source(Engine::Postgres, "root", &mariadb), None);
    let (users, secrets) = password_variables(Engine::Mysql);
    assert_eq!(users, ["MYSQL_USER", "MARIADB_USER"]);
    assert!(secrets.contains(&"MARIADB_ROOT_PASSWORD_FILE".to_owned()));
    assert!(!secrets.iter().any(|name| name.starts_with("POSTGRES")));
}

#[test]
fn secret_files_are_absolute_short_and_lose_one_line_break() {
    assert_eq!(secret_path("/run/secrets/db"), Ok("/run/secrets/db"));
    assert!(secret_path("secrets/db").is_err());
    assert!(secret_path("/a\nb").is_err());
    assert_eq!(secret_of_file(b"pw\n\n"), Ok(&b"pw\n"[..]));
    assert_eq!(secret_of_file(b"pw\r\n"), Ok(&b"pw"[..]));
    assert_eq!(secret_of_file(b"pw"), Ok(&b"pw"[..]));
    assert!(secret_of_file(&[b'a'; SECRET_FILE_LIMIT + 1]).is_err());
    assert!(secret_of_file(&[b'a'; SECRET_FILE_LIMIT]).is_ok());
}

#[test]
fn the_picker_finds_databases_by_image_or_port() {
    let list = parse_list(
        "{\"Id\":\"a\",\"Names\":\"shop-db-1\",\"Image\":\"postgres:17-alpine\",\"Ports\":\"5432/tcp\",\
         \"Status\":\"Up 3 minutes (healthy)\",\"Project\":\"shop\",\"Service\":\"db\"}\n\
         {\"Id\":\"b\",\"Names\":\"custom,alias\",\"Image\":\"registry.local/team/db:1\",\
         \"Ports\":\"0.0.0.0:3307->3306/tcp\",\"Status\":\"Up 1 second (health: starting)\",\
         \"Project\":\"\",\"Service\":\"\"}\n\
         {\"Id\":\"c\",\"Names\":\"web\",\"Image\":\"nginx\",\"Ports\":\"80/tcp\",\"Status\":\"Up\",\
         \"Project\":\"\",\"Service\":\"\"}\n\
         garbage\n",
    );
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].engine(), Some(Engine::Postgres));
    assert_eq!(list[0].health(), "healthy");
    assert_eq!(
        list[0].container(),
        Container::Compose {
            project: "shop".to_owned(),
            service: "db".to_owned()
        }
    );
    assert_eq!(list[1].engine(), Some(Engine::Mysql));
    assert_eq!(list[1].name(), "custom");
    assert_eq!(list[1].health(), "starting");
    assert_eq!(list[1].container(), Container::Name("custom".to_owned()));
    assert_eq!(list[2].engine(), None);
    assert_eq!(list[2].health(), "");
    for (image, engine) in [
        ("mariadb:11", Some(Engine::Mysql)),
        ("docker.io/library/mysql:8.4", Some(Engine::Mysql)),
        ("postgis/postgis:16-3.4", Some(Engine::Postgres)),
        ("postgres@sha256:abc", Some(Engine::Postgres)),
        ("redis", None),
    ] {
        assert_eq!(image_engine(image), engine, "{image}");
    }
}

#[test]
fn the_account_comes_from_the_image_variables() {
    let found = variables(&[("POSTGRES_DB", Some("shop"))]);
    assert_eq!(
        account(Engine::Postgres, &found),
        (Some("postgres".to_owned()), Some("shop".to_owned()))
    );
    let found = variables(&[("MARIADB_USER", Some("me")), ("MYSQL_DATABASE", Some("db"))]);
    assert_eq!(
        account(Engine::Mysql, &found),
        (Some("me".to_owned()), Some("db".to_owned()))
    );
    assert_eq!(account(Engine::Mysql, &BTreeMap::new()), (None, None));
}

proptest! {
    #[test]
    fn parsing_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
        let text = String::from_utf8_lossy(&bytes);
        let _ = parse_inspect(&text);
        let _ = parse_ps(&text);
        let _ = parse_networks(&text);
        let _ = parse_context(&text);
        let _ = parse_list(&text);
        let _ = parse_variables(&text);
        let _ = is_rootless(&text);
        let _ = cgroup_names(&text, ID);
        let _ = variable_value(&bytes, "X");
        let _ = secret_of_file(&bytes);
        let _ = Container::compose(&text);
        if let Ok(inspected) = parse_inspect(&text) {
            let interfaces = BTreeMap::new();
            let _ = ways(&facts(&inspected, &interfaces, true, false));
        }
    }
}

#[test]
fn every_way_has_its_label_and_address() {
    let (bridge, published) = (v4("172.17.0.2"), v4("10.0.0.5"));
    let cases = [
        (
            Way::Loopback(5432),
            "host network, port 5432",
            Some((v4("127.0.0.1"), 5432)),
        ),
        (
            Way::Address(bridge, 5433),
            "container address 172.17.0.2, port 5433",
            Some((bridge, 5433)),
        ),
        (
            Way::Published(published, 15432),
            "published port 10.0.0.5, port 15432",
            Some((published, 15432)),
        ),
        (Way::Relay(3306), "docker exec relay to port 3306", None),
    ];
    for (way, label, address) in cases {
        assert_eq!(way.label(), label);
        assert_eq!(way.address(), address, "{label}");
    }
}

#[test]
fn compose_names_a_container_only_with_project_and_service() {
    let running = |project: &str, service: &str| Running {
        id: "a".to_owned(),
        names: "shop-db-1".to_owned(),
        image: "postgres".to_owned(),
        ports: String::new(),
        status: String::new(),
        project: project.to_owned(),
        service: service.to_owned(),
    };
    let named = Container::Name("shop-db-1".to_owned());
    assert_eq!(running("shop", "").container(), named);
    assert_eq!(running("", "db").container(), named);
}

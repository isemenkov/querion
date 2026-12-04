use querion_remote::ssh_config::{Config, parse};

fn hosts(text: &str) -> Vec<String> {
    parse(text).hosts
}

#[test]
fn host_lines_name_their_hosts() {
    assert_eq!(hosts("Host a b\n"), ["a", "b"]);
    assert_eq!(hosts("Host=a\n"), ["a"]);
    assert_eq!(hosts("  host = a\n"), ["a"]);
    assert_eq!(hosts("HOST\ta\t b\n"), ["a", "b"]);
    assert_eq!(hosts("Host \"my box\" c\n"), ["my box", "c"]);
}

#[test]
fn patterns_and_negations_are_no_hosts() {
    assert_eq!(hosts("Host * *.lan web? !bad db\n"), ["db"]);
}

#[test]
fn comments_end_the_line() {
    assert_eq!(hosts("# Host a\nHost b # c\nHost d#e\n"), ["b", "d#e"]);
}

#[test]
fn match_blocks_keep_the_hosts_after_them() {
    let text = "Match host x exec true\n  User me\nHost y\n  HostName y.lan\n";
    assert_eq!(hosts(text), ["y"]);
}

#[test]
fn other_keywords_name_no_hosts() {
    assert_eq!(hosts("HostName a\nHostKeyAlias b\n"), Vec::<String>::new());
}

#[test]
fn includes_keep_every_argument_in_order() {
    let text = "Include config.d/*\ninclude ~/.ssh/a \"/etc/ssh/b c\"\nHost z\n";
    assert_eq!(
        parse(text),
        Config {
            hosts: vec!["z".to_owned()],
            includes: vec![
                "config.d/*".to_owned(),
                "~/.ssh/a".to_owned(),
                "/etc/ssh/b c".to_owned()
            ],
        }
    );
}

#[test]
fn an_empty_text_has_nothing() {
    assert_eq!(parse(""), Config::default());
    assert_eq!(parse("Host\nInclude\n"), Config::default());
}

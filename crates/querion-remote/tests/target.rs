use std::path::{Path, PathBuf};

use proptest::prelude::*;
use querion_remote::{Target, TargetError, TargetPath, is_target};

fn parse(text: &str) -> Result<Target, TargetError> {
    Target::parse(text.as_bytes())
}

fn absolute(path: &str) -> TargetPath {
    TargetPath::Absolute(PathBuf::from(path))
}

fn home(path: &str) -> TargetPath {
    TargetPath::Home(PathBuf::from(path))
}

#[test]
fn a_bare_host_is_the_home() {
    let target = parse("ssh://box").unwrap();
    assert_eq!(target.user, None);
    assert_eq!(target.host, "box");
    assert_eq!(target.port, None);
    assert_eq!(target.path, home(""));
    assert_eq!(parse("ssh://box/~").unwrap().path, home(""));
}

#[test]
fn user_port_and_path_are_read() {
    let target = parse("ssh://me@box.lan:2222/srv/app").unwrap();
    assert_eq!(target.user.as_deref(), Some("me"));
    assert_eq!(target.host, "box.lan");
    assert_eq!(target.port, Some(2222));
    assert_eq!(target.path, absolute("/srv/app"));
    assert_eq!(target.ssh_args(), ["-l", "me", "-p", "2222"]);
    assert_eq!(target.authority(), "ssh://me@box.lan:2222");
}

#[test]
fn a_tilde_path_is_relative_to_the_home() {
    let target = parse("ssh://box/~/code/x").unwrap();
    assert_eq!(target.path, home("code/x"));
    assert_eq!(
        target.path.resolve(Path::new("/home/me")),
        PathBuf::from("/home/me/code/x")
    );
    assert_eq!(
        home("").resolve(Path::new("/home/me")).as_os_str(),
        "/home/me"
    );
    assert_eq!(
        absolute("/~x").resolve(Path::new("/h")),
        PathBuf::from("/~x")
    );
}

#[test]
fn a_target_at_the_home_prints_no_path() {
    let target = parse("ssh://me@box").unwrap();
    assert_eq!(target.to_string(), "ssh://me@box");
    let moved = target.with_path(home("x"));
    assert_eq!(moved.path, home("x"));
    assert_eq!(moved.to_string(), "ssh://me@box/~/x");
}

#[test]
fn a_signed_port_is_refused() {
    assert_eq!(
        parse("ssh://box:+1"),
        Err(TargetError::BadPort("+1".to_owned()))
    );
}

#[test]
fn target_errors_say_what_is_wrong() {
    let cases = [
        (TargetError::NotSsh, "a target starts with ssh://"),
        (TargetError::NoHost, "the target names no host"),
        (
            TargetError::BadHost("-x".to_owned()),
            "\"-x\" is not a host name",
        ),
        (
            TargetError::BadUser("a b".to_owned()),
            "\"a b\" is not a user name",
        ),
        (TargetError::BadPort("0".to_owned()), "\"0\" is not a port"),
        (TargetError::BadEscape, "the target has a bad % escape"),
        (TargetError::Nul, "the target path holds a NUL byte"),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn ipv6_hosts_go_in_brackets() {
    let target = parse("ssh://[::1]:22/x").unwrap();
    assert_eq!(target.host, "::1");
    assert_eq!(target.port, Some(22));
    assert_eq!(target.authority(), "ssh://[::1]:22");
    assert_eq!(parse("ssh://[fe80::1]").unwrap().port, None);
}

#[test]
fn escapes_are_decoded_and_printed_back() {
    let target = parse("ssh://a%40b@box/a%20b/%C3%A9").unwrap();
    assert_eq!(target.user.as_deref(), Some("a@b"));
    assert_eq!(target.path, absolute("/a b/é"));
    assert_eq!(target.to_string(), "ssh://a%40b@box/a%20b/%C3%A9");
    let tilde = Target {
        path: absolute("/~/x"),
        ..target
    };
    assert_eq!(tilde.to_string(), "ssh://a%40b@box/%7E/x");
    assert_eq!(Target::parse(tilde.to_string().as_bytes()).unwrap(), tilde);
}

#[test]
fn the_last_at_ends_the_user() {
    assert_eq!(parse("ssh://a@b@box").unwrap().user.as_deref(), Some("a@b"));
}

#[test]
fn malformed_targets_are_refused() {
    assert_eq!(parse("sftp://box"), Err(TargetError::NotSsh));
    assert_eq!(parse("ssh://"), Err(TargetError::NoHost));
    assert_eq!(parse("ssh:///x"), Err(TargetError::NoHost));
    assert_eq!(parse("ssh://me@/x"), Err(TargetError::NoHost));
    assert_eq!(
        parse("ssh://-oProxyCommand=x"),
        Err(TargetError::BadHost("-oProxyCommand=x".into()))
    );
    assert_eq!(
        parse("ssh://-l@box"),
        Err(TargetError::BadUser("-l".into()))
    );
    assert_eq!(
        parse("ssh://@box"),
        Err(TargetError::BadUser(String::new()))
    );
    assert_eq!(
        parse("ssh://box:"),
        Err(TargetError::BadPort(String::new()))
    );
    assert_eq!(parse("ssh://box:0"), Err(TargetError::BadPort("0".into())));
    assert_eq!(
        parse("ssh://box:65536"),
        Err(TargetError::BadPort("65536".into()))
    );
    assert_eq!(
        parse("ssh://box:2x"),
        Err(TargetError::BadPort("2x".into()))
    );
    assert_eq!(
        parse("ssh://[::1"),
        Err(TargetError::BadHost("[::1".into()))
    );
    assert_eq!(
        parse("ssh://[::1]x"),
        Err(TargetError::BadHost("[::1]x".into()))
    );
    assert_eq!(
        parse("ssh://[box]"),
        Err(TargetError::BadHost("[box]".into()))
    );
    assert_eq!(parse("ssh://a b"), Err(TargetError::BadHost("a b".into())));
    assert_eq!(parse("ssh://box/%zz"), Err(TargetError::BadEscape));
    assert_eq!(parse("ssh://box/%2"), Err(TargetError::BadEscape));
    assert_eq!(parse("ssh://box/a%00"), Err(TargetError::Nul));
}

#[test]
fn only_the_scheme_marks_a_target() {
    assert!(is_target(b"ssh://box"));
    assert!(!is_target(b"./ssh://box"));
    assert!(!is_target(b"ssh:/box"));
}

fn targets() -> impl Strategy<Value = Target> {
    let user =
        proptest::option::of("[a-z@:% é]{1,8}".prop_filter("no dash", |u| !u.starts_with('-')));
    let host = prop_oneof!["[a-z][a-z0-9.-]{0,10}", "[0-9a-f:]{1,8}:[0-9a-f]{1,4}"];
    let port = proptest::option::of(1u16..);
    let path = prop_oneof![
        "(/[^\u{0}/]{1,6}){0,3}".prop_map(|p: String| {
            if p.is_empty() {
                TargetPath::Home(PathBuf::new())
            } else {
                TargetPath::Absolute(p.into())
            }
        }),
        "[^\u{0}/]{1,6}(/[^\u{0}/]{1,6}){0,2}".prop_map(|p: String| TargetPath::Home(p.into())),
    ];
    (user, host, port, path).prop_map(|(user, host, port, path)| Target {
        user,
        host,
        port,
        path,
    })
}

proptest! {
    #[test]
    fn printed_targets_parse_back(target in targets()) {
        prop_assert_eq!(Target::parse(target.to_string().as_bytes()), Ok(target));
    }
}

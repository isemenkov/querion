use super::*;

#[test]
fn times_read_in_their_unit() {
    for (us, text) in [
        (0, "0 µs"),
        (999, "999 µs"),
        (1_000, "1 ms"),
        (999_999, "999 ms"),
        (1_000_000, "1.0 s"),
        (61_250_000, "61.2 s"),
    ] {
        assert_eq!(elapsed(us), text);
    }
}

#[test]
fn errors_are_one_line_with_their_place() {
    let error = Error {
        detail: Some("a\nb".to_owned()),
        hint: Some("try".to_owned()),
        ..Error::new("near\n\"x\"").at("select x", 7)
    };
    assert_eq!(error_text(&error), "near \"x\" at char 8; a b; try");
}

#[test]
fn typed_directories_start_at_home_the_root_or_here() {
    let (here, home) = (Path::new("/w"), Path::new("/home/u"));
    for (typed, dir) in [
        ("", "/w"),
        ("a/", "/w/a"),
        ("/a/", "/a"),
        ("~/a/", "/home/u/a"),
        ("~/", "/home/u"),
    ] {
        assert_eq!(
            typed_dir(typed, here, Some(home)).as_deref(),
            Some(Path::new(dir)),
            "{typed}"
        );
    }
    assert_eq!(typed_dir("~/", here, None), None);
}

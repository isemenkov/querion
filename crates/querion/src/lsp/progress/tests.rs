use super::*;
use crate::activity::tests::Recorder;

fn fixture() -> (Progress, Recorder) {
    let (loader, recorder) = Recorder::new();
    (
        Progress::new(loader, ServerId(1), "ra".to_owned()),
        recorder,
    )
}

fn token(name: &str) -> Id {
    Id::String(name.to_owned())
}

fn begin(title: &str) -> WorkDoneProgress {
    WorkDoneProgress::Begin {
        title: title.to_owned(),
        message: None,
        percentage: None,
    }
}

fn report(message: Option<&str>, percentage: Option<u8>) -> WorkDoneProgress {
    WorkDoneProgress::Report {
        message: message.map(str::to_owned),
        percentage,
    }
}

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn a_begin_shows_and_its_end_removes_it() {
    let (mut progress, recorder) = fixture();
    let now = Instant::now();
    progress.take(token("a"), begin("Indexing"), now);
    progress.take(token("b"), begin("Checking"), now);
    assert_eq!(recorder.running(), ["Indexing", "Checking"]);
    progress.take(token("a"), WorkDoneProgress::End, now);
    assert_eq!(recorder.running(), ["Checking"]);
    progress.take(token("a"), report(Some("late"), None), now + ms(500));
    assert_eq!(recorder.running(), ["Checking"]);
    progress.end_all();
    assert_eq!(recorder.running(), Vec::<String>::new());
    assert_eq!(progress.due(), None);
}

#[test]
fn a_second_begin_of_a_token_replaces_its_work() {
    let (mut progress, recorder) = fixture();
    let now = Instant::now();
    progress.take(token("a"), begin("cargo check"), now);
    progress.take(token("a"), begin("cargo clippy"), now);
    assert_eq!(recorder.running(), ["cargo clippy"]);
    assert_eq!(recorder.started(), 2);
    drop(progress);
    assert_eq!(recorder.running(), Vec::<String>::new());
}

#[test]
fn a_burst_of_reports_is_one_update_with_the_last_text() {
    let (mut progress, recorder) = fixture();
    let now = Instant::now();
    progress.take(token("a"), begin("Indexing"), now);
    for n in 0..100 {
        progress.take(token("a"), report(Some("crate"), Some(n)), now + ms(1));
    }
    assert_eq!(recorder.said(), ["Indexing"]);
    assert_eq!(progress.due(), Some(now + RATE));
    progress.update(now + RATE);
    assert_eq!(recorder.said(), ["Indexing", "Indexing  crate  99%"]);
    assert_eq!(progress.due(), None);
}

#[test]
fn reports_that_keep_coming_are_told_ten_times_a_second() {
    let (mut progress, recorder) = fixture();
    let now = Instant::now();
    progress.take(token("a"), begin("a"), now);
    progress.take(token("b"), begin("b"), now);
    for n in 1..=100 {
        let at = now + ms(10) * n;
        let message = n.to_string();
        progress.take(token("a"), report(Some(&message), None), at);
        progress.take(token("b"), report(Some(&message), None), at);
    }
    assert!(recorder.updates() <= 10, "{}", recorder.updates());
    assert!(recorder.updates() >= 9, "{}", recorder.updates());
    progress.update(now + ms(1_100));
    assert_eq!(recorder.running(), ["a  100", "b  100"]);
}

#[test]
fn begins_do_not_hold_reports_back() {
    let (mut progress, _) = fixture();
    let now = Instant::now();
    progress.take(token("a"), begin("a"), now);
    progress.take(token("a"), report(Some("1"), None), now + ms(50));
    progress.take(token("b"), begin("b"), now + ms(90));
    assert_eq!(progress.due(), Some(now + RATE));
}

#[test]
fn equal_reports_tell_nothing() {
    let (mut progress, recorder) = fixture();
    let now = Instant::now();
    progress.take(token("a"), begin("a"), now);
    progress.take(token("a"), report(None, None), now + ms(500));
    assert_eq!(progress.due(), None);
    progress.update(now + ms(500));
    assert_eq!(recorder.updates(), 0);
}

#[test]
fn a_report_keeps_the_message_and_drops_the_percentage_it_does_not_give() {
    let (mut progress, recorder) = fixture();
    let now = Instant::now();
    let begin = WorkDoneProgress::Begin {
        title: "Indexing".to_owned(),
        message: Some("0/9".to_owned()),
        percentage: Some(0),
    };
    progress.take(token("a"), begin, now);
    assert_eq!(recorder.running(), ["Indexing  0/9  0%"]);
    progress.take(token("a"), report(None, Some(45)), now + RATE);
    assert_eq!(recorder.running(), ["Indexing  0/9  45%"]);
    progress.take(token("a"), report(None, None), now + 2 * RATE);
    assert_eq!(recorder.running(), ["Indexing  0/9"]);
}

#[test]
fn texts_are_one_short_line() {
    assert_eq!(line(" a\r\n\tb\u{1b}[1m\u{2028}c "), "a b[1m c");
    assert_eq!(line("\u{7}"), "");
    assert_eq!(line(&"é".repeat(1_000)).chars().count(), TEXT_LIMIT);
    assert_eq!(label("", "m", None), "m");
    assert_eq!(label("", "", None), "");
}

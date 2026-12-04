use std::io::Cursor;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use querion_core::Rope;
use querion_editor::{ClipText, LineEnding, PasteError, SelectionTarget};

use super::fake::{App, Compositor, LIMIT, Serve};
use super::{Clipboard, ClipboardEvent, MIME_TYPES, choose_mime, read_text, write_text};
use crate::workers::Workers;

const CLIPBOARD: SelectionTarget = SelectionTarget::Clipboard;
const PRIMARY: SelectionTarget = SelectionTarget::Primary;

fn clip(values: &[&str], separator: LineEnding) -> ClipText {
    ClipText::new(
        values.iter().map(|v| Rope::from_str(v)).collect(),
        separator,
    )
}

fn workers() -> Workers<ClipboardEvent> {
    Workers::new(0, Arc::new(|| {})).unwrap_or_else(|e| panic!("{e}"))
}

fn querion(compositor: &Compositor, workers: &Workers<ClipboardEvent>) -> Clipboard {
    Clipboard::connect(compositor.connect(), Arc::new(workers.spawner()))
        .unwrap_or_else(|e| panic!("{e}"))
}

/// The next event, while `app` serves its sources.
fn next_event(workers: &Workers<ClipboardEvent>, app: &mut App) -> ClipboardEvent {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(event) = workers.take().into_iter().next() {
            return event;
        }
        assert!(Instant::now() < deadline, "no clipboard event");
        app.roundtrip();
        thread::sleep(Duration::from_millis(2));
    }
}

/// Asks for a paste once Querion sees the app's offer of `mimes`.
fn paste_when_offered(clipboard: &Clipboard, target: SelectionTarget, mimes: &[&str], seq: u64) {
    let deadline = Instant::now() + LIMIT;
    while clipboard.offered_mimes(target) != mimes {
        assert!(Instant::now() < deadline, "not offered");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(clipboard.paste(target, seq), Ok(()));
}

fn pasted(event: ClipboardEvent) -> (u64, SelectionTarget, Result<String, PasteError>) {
    match event {
        ClipboardEvent::Pasted {
            seq,
            target,
            result,
        } => (seq, target, result),
        other => panic!("not a paste: {other:?}"),
    }
}

#[test]
fn mime_choice_follows_the_order_and_ignores_charset_case() {
    let offered = |mimes: &[&str]| mimes.iter().map(|m| (*m).to_owned()).collect::<Vec<_>>();
    let mimes = offered(&["text/plain", "UTF8_STRING", "text/plain;charset=utf-8"]);
    assert_eq!(choose_mime(&mimes), Some("text/plain;charset=utf-8"));
    let mimes = offered(&["image/png", "text/plain; charset=UTF-8"]);
    assert_eq!(choose_mime(&mimes), Some("text/plain; charset=UTF-8"));
    let mimes = offered(&["text/plain", "UTF8_STRING"]);
    assert_eq!(choose_mime(&mimes), Some("UTF8_STRING"));
    let mimes = offered(&["TEXT/PLAIN"]);
    assert_eq!(choose_mime(&mimes), Some("TEXT/PLAIN"));
    let mimes = offered(&["image/png", "text/html", "text/plain;charset=latin1"]);
    assert_eq!(choose_mime(&mimes), None);
    assert_eq!(choose_mime(&[]), None);
}

#[test]
fn read_text_checks_utf8_and_size() {
    assert_eq!(read_text(Cursor::new("héllo"), 16), Ok("héllo".to_owned()));
    assert_eq!(read_text(Cursor::new(""), 16), Ok(String::new()));
    assert_eq!(read_text(Cursor::new("abcd"), 4), Ok("abcd".to_owned()));
    assert_eq!(
        read_text(Cursor::new("abcde"), 4),
        Err(PasteError::TooLarge)
    );
    assert_eq!(
        read_text(Cursor::new(vec![0x66, 0xff]), 16),
        Err(PasteError::NotUtf8)
    );
}

#[test]
fn read_text_over_a_pipe_ends_when_the_writer_closes() {
    let (reader, mut writer) = std::io::pipe().unwrap_or_else(|e| panic!("{e}"));
    let writing = thread::spawn(move || {
        std::io::Write::write_all(&mut writer, b"part").ok();
    });
    assert_eq!(read_text(reader, 64), Ok("part".to_owned()));
    writing.join().ok();
}

#[test]
fn write_text_writes_every_chunk_and_the_join() {
    let text = clip(&["ab", "", "c"], LineEnding::Crlf);
    let mut out = Vec::new();
    write_text(&text, &mut out).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(out, b"ab\r\n\r\nc");
    let (reader, writer) = std::io::pipe().unwrap_or_else(|e| panic!("{e}"));
    drop(reader);
    let error = write_text(&text, writer).err().map(|e| e.kind());
    assert_eq!(error, Some(std::io::ErrorKind::BrokenPipe));
}

#[test]
fn an_unavailable_clipboard_refuses() {
    let clipboard = Clipboard::unavailable();
    assert!(!clipboard.available());
    assert_eq!(
        clipboard.set(CLIPBOARD, clip(&["x"], LineEnding::Lf)),
        Err(PasteError::Unavailable)
    );
    assert_eq!(clipboard.paste(CLIPBOARD, 0), Err(PasteError::Unavailable));
    assert!(format!("{clipboard:?}").contains("available: false"));
}

#[test]
fn without_data_control_there_is_no_clipboard() {
    let compositor = Compositor::start(false);
    let workers = workers();
    let error = Clipboard::connect(compositor.connect(), Arc::new(workers.spawner())).err();
    assert_eq!(
        error.as_deref(),
        Some("the compositor has no ext-data-control")
    );
}

#[test]
fn a_copy_from_querion_reads_in_each_mime_type() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    assert!(clipboard.available());
    let mut app = App::connect(&compositor);
    let text = clip(&["one", "twö"], LineEnding::Crlf);
    assert_eq!(clipboard.set(CLIPBOARD, text), Ok(()));
    let deadline = Instant::now() + LIMIT;
    while app.offered(false).is_empty() {
        assert!(Instant::now() < deadline, "no offer");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(app.offered(false), MIME_TYPES);
    for mime in MIME_TYPES {
        assert_eq!(app.paste(false, mime), "one\r\ntwö", "{mime}");
    }
    assert_eq!(app.offered(true), Vec::<String>::new());
}

#[test]
fn a_paste_reads_another_apps_text() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    let mut app = App::connect(&compositor);
    app.copy(
        false,
        &["text/html", "text/plain;charset=UTF-8"],
        Serve::Text("from the app".to_owned()),
    );
    paste_when_offered(
        &clipboard,
        CLIPBOARD,
        &["text/html", "text/plain;charset=UTF-8"],
        7,
    );
    assert_eq!(
        pasted(next_event(&workers, &mut app)),
        (7, CLIPBOARD, Ok("from the app".to_owned()))
    );
}

#[test]
fn an_offer_without_text_has_no_text() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    let mut app = App::connect(&compositor);
    assert_eq!(clipboard.paste(CLIPBOARD, 0), Err(PasteError::NoText));
    app.copy(false, &["image/png"], Serve::Text("png".to_owned()));
    app.copy(true, &["text/plain"], Serve::Text("marker".to_owned()));
    paste_when_offered(&clipboard, PRIMARY, &["text/plain"], 1);
    assert_eq!(
        pasted(next_event(&workers, &mut app)),
        (1, PRIMARY, Ok("marker".to_owned()))
    );
    assert_eq!(clipboard.paste(CLIPBOARD, 2), Err(PasteError::NoText));
}

#[test]
fn the_primary_selection_both_ways() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    let mut app = App::connect(&compositor);
    assert_eq!(
        clipboard.set(PRIMARY, clip(&["mine"], LineEnding::Lf)),
        Ok(())
    );
    let deadline = Instant::now() + LIMIT;
    while app.offered(true).is_empty() {
        assert!(Instant::now() < deadline, "no primary offer");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(app.paste(true, "UTF8_STRING"), "mine");
    assert_eq!(app.offered(false), Vec::<String>::new());
    app.copy(true, &["UTF8_STRING"], Serve::Text("theirs".to_owned()));
    assert!(matches!(
        next_event(&workers, &mut app),
        ClipboardEvent::Lost(PRIMARY)
    ));
    paste_when_offered(&clipboard, PRIMARY, &["UTF8_STRING"], 3);
    assert_eq!(
        pasted(next_event(&workers, &mut app)),
        (3, PRIMARY, Ok("theirs".to_owned()))
    );
}

#[test]
fn only_losing_the_current_source_is_reported() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    let mut app = App::connect(&compositor);
    assert_eq!(
        clipboard.set(CLIPBOARD, clip(&["a"], LineEnding::Lf)),
        Ok(())
    );
    assert_eq!(
        clipboard.set(CLIPBOARD, clip(&["b"], LineEnding::Lf)),
        Ok(())
    );
    let deadline = Instant::now() + LIMIT;
    while app.offered(false).is_empty() || app.paste(false, "text/plain") != "b" {
        assert!(Instant::now() < deadline, "second copy not offered");
        thread::sleep(Duration::from_millis(2));
    }
    assert!(workers.take().is_empty());
    app.copy(false, &["text/plain"], Serve::Text("c".to_owned()));
    assert!(matches!(
        next_event(&workers, &mut app),
        ClipboardEvent::Lost(CLIPBOARD)
    ));
    thread::sleep(Duration::from_millis(50));
    app.roundtrip();
    assert!(workers.take().is_empty());
    assert_eq!(
        clipboard.set(CLIPBOARD, clip(&["d"], LineEnding::Lf)),
        Ok(())
    );
    let deadline = Instant::now() + LIMIT;
    while app.cancelled() == 0 {
        assert!(Instant::now() < deadline, "the app's source not cancelled");
        app.roundtrip();
        thread::sleep(Duration::from_millis(2));
    }
    assert!(workers.take().is_empty());
}

#[test]
fn querion_taking_the_selection_cancels_the_apps_source() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    let mut app = App::connect(&compositor);
    app.copy(false, &["text/plain"], Serve::Text("x".to_owned()));
    assert_eq!(app.cancelled(), 0);
    assert_eq!(
        clipboard.set(CLIPBOARD, clip(&["y"], LineEnding::Lf)),
        Ok(())
    );
    let deadline = Instant::now() + LIMIT;
    while app.cancelled() == 0 {
        assert!(Instant::now() < deadline, "not cancelled");
        app.roundtrip();
        thread::sleep(Duration::from_millis(2));
    }
    assert!(workers.take().is_empty());
}

#[test]
fn a_silent_source_does_not_block_and_ends_when_closed() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    let mut app = App::connect(&compositor);
    app.copy(false, &["text/plain"], Serve::Silent);
    let asked = Instant::now();
    paste_when_offered(&clipboard, CLIPBOARD, &["text/plain"], 4);
    assert!(asked.elapsed() < Duration::from_secs(1));
    for _ in 0..50 {
        app.roundtrip();
        thread::sleep(Duration::from_millis(4));
    }
    assert!(workers.take().is_empty());
    assert_eq!(
        clipboard.set(PRIMARY, clip(&["busy"], LineEnding::Lf)),
        Ok(())
    );
    app.release();
    assert_eq!(
        pasted(next_event(&workers, &mut app)),
        (4, CLIPBOARD, Ok(String::new()))
    );
}

#[test]
fn sixteen_megabytes_both_ways() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    let mut app = App::connect(&compositor);
    let line = "0123456789abcdef".repeat(4) + "\n";
    let big = line.repeat(16 * 1024 * 1024 / line.len());
    assert_eq!(
        clipboard.set(CLIPBOARD, clip(&[&big], LineEnding::Lf)),
        Ok(())
    );
    let deadline = Instant::now() + LIMIT;
    while app.offered(false).is_empty() {
        assert!(Instant::now() < deadline, "no offer");
        thread::sleep(Duration::from_millis(2));
    }
    let copied = app.paste(false, "text/plain;charset=utf-8");
    assert_eq!(copied.len(), big.len());
    assert!(copied.eq(&big));
    app.copy(false, &["text/plain"], Serve::Text(big.clone()));
    assert!(matches!(
        next_event(&workers, &mut app),
        ClipboardEvent::Lost(CLIPBOARD)
    ));
    paste_when_offered(&clipboard, CLIPBOARD, &["text/plain"], 5);
    let (seq, target, result) = pasted(next_event(&workers, &mut app));
    assert_eq!((seq, target), (5, CLIPBOARD));
    assert!(result.as_ref().is_ok_and(|text| *text == big));
}

#[test]
fn a_closed_compositor_makes_the_clipboard_unavailable() {
    let compositor = Compositor::start(true);
    let workers = workers();
    let clipboard = querion(&compositor, &workers);
    drop(compositor);
    let deadline = Instant::now() + LIMIT;
    let event = loop {
        if let Some(event) = workers.take().into_iter().next() {
            break event;
        }
        assert!(Instant::now() < deadline, "no disconnect");
        thread::sleep(Duration::from_millis(2));
    };
    assert!(matches!(event, ClipboardEvent::Disconnected));
    assert!(!clipboard.available());
    assert_eq!(
        clipboard.set(CLIPBOARD, clip(&["x"], LineEnding::Lf)),
        Err(PasteError::Unavailable)
    );
    assert_eq!(clipboard.paste(CLIPBOARD, 0), Err(PasteError::Unavailable));
}

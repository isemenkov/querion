//! A formatter's output diffed against a large file, and a large
//! references answer converted and listed, both per command.

use std::path::PathBuf;
use std::time::Instant;

use divan::{Bencher, black_box};
use querion_core::diff::diff;
use querion_core::position::{Encoding, LineCol};
use querion_core::{Rope, Selection};
use querion_editor::{Editor, Invocation, Location, Request, ServerFeatures};

fn main() {
    divan::main();
}

/// 10 000 lines of Rust-like text, and the same with every hundredth
/// line changed as a formatter would.
fn texts() -> (String, String) {
    let mut old = String::new();
    for n in 0..10_000 {
        old.push_str("    let value_");
        old.push_str(&n.to_string());
        old.push_str(" = compute( ");
        old.push_str(&n.to_string());
        old.push_str(",a ,b );\n");
    }
    let new: String = old
        .lines()
        .enumerate()
        .map(|(n, line)| {
            if n % 100 == 0 {
                format!(
                    "{}\n",
                    line.replace("( ", "(").replace(",a ,b )", ", a, b)")
                )
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    (old, new)
}

#[divan::bench]
fn diff_10000_lines_100_changed(bencher: Bencher) {
    let (old, new) = texts();
    bencher.bench(|| diff(black_box(&old), black_box(&new)));
}

/// An editor asking for references in a 10 000-line document.
fn asking(text: &Rope) -> (Editor, u64) {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
    let doc = editor.open_document(text.clone(), Some(PathBuf::from("/w/src/main.rs")));
    editor.show_document(doc).ok();
    editor.sync(doc, Encoding::Utf16).ok();
    editor
        .set_server_features(
            doc,
            ServerFeatures {
                references: true,
                ..ServerFeatures::default()
            },
        )
        .ok();
    editor
        .set_selection(editor.focused(), Selection::point(10))
        .ok();
    editor
        .run("goto_references", Invocation::new(Instant::now()))
        .ok();
    let seq = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::Goto { seq, .. } => Some(seq),
            _ => None,
        })
        .unwrap_or_default();
    (editor, seq)
}

#[divan::bench]
fn references_5000_converted_and_listed(bencher: Bencher) {
    let (old, _) = texts();
    let text = Rope::from_str(&old);
    bencher
        .with_inputs(|| asking(&text))
        .bench_local_values(|(mut editor, seq)| {
            let slice = text.slice(..);
            let locations: Vec<Location> = (0..5000)
                .map(|n| {
                    Location::from_units(
                        PathBuf::from("/w/src/main.rs"),
                        None,
                        slice,
                        LineCol::new(n * 2, 8),
                        LineCol::new(n * 2, 13),
                        Encoding::Utf16,
                    )
                })
                .collect();
            editor.goto_result(seq, Ok(locations), Instant::now());
            editor
        });
}

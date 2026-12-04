//! Grep's work on the UI thread: rows built from the matches as they
//! arrive and sorted once the search ends.

use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use divan::Bencher;
use querion_config::{Key, KeyCode, Modifiers};
use querion_editor::{
    Editor, GREP_CAP, GrepAnswer, GrepMatch, Invocation, KeyPress, PickerId, Request,
};

fn main() {
    divan::main();
}

/// `count` matches over `count / 10` files, out of path order.
fn matches(count: usize) -> Vec<GrepMatch> {
    (0..count)
        .map(|n| {
            let file = (n * 7919) % (count / 10).max(1);
            GrepMatch {
                path: PathBuf::from(format!("/w/crate{}/src/file_{file}.rs", file % 97)),
                line: n % 400,
                text: format!("    let value_{n} = rank(value, {n}); // a comment on the line"),
                range: 20..24,
                start: None,
            }
        })
        .collect()
}

/// An editor with the grep picker open, `rank` searched: its id and
/// search.
fn searching() -> (Editor, PickerId, u64) {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
    editor
        .run("global_search", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let now = Instant::now();
    for c in "rank".chars() {
        let press = KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        };
        editor
            .key(&press, now)
            .unwrap_or_else(|err| panic!("{err}"));
    }
    editor.tick(now + Duration::from_secs(1));
    let (picker, search) = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::Grep { picker, search, .. } => Some((picker, search)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no Grep"));
    (editor, picker, search)
}

/// One batch of 512 matches taken while the search runs.
#[divan::bench]
fn batch(bencher: Bencher<'_, '_>) {
    let batch = matches(512);
    bencher
        .with_inputs(|| (searching(), batch.clone()))
        .bench_local_values(|((mut editor, picker, search), matches)| {
            black_box(editor.grep_result(
                picker,
                search,
                GrepAnswer::Matches {
                    matches,
                    done: false,
                    capped: false,
                },
            ));
            editor
        });
}

/// The capped search's last answer: every row sorted by path and line.
#[divan::bench]
fn capped_end(bencher: Bencher<'_, '_>) {
    let all = matches(GREP_CAP);
    bencher
        .with_inputs(|| {
            let (mut editor, picker, search) = searching();
            let (most, last) = all.split_at(GREP_CAP - 512);
            editor.grep_result(
                picker,
                search,
                GrepAnswer::Matches {
                    matches: most.to_vec(),
                    done: false,
                    capped: false,
                },
            );
            (editor, picker, search, last.to_vec())
        })
        .bench_local_values(|(mut editor, picker, search, last)| {
            black_box(editor.grep_result(
                picker,
                search,
                GrepAnswer::Matches {
                    matches: last,
                    done: true,
                    capped: true,
                },
            ));
            editor
        });
}

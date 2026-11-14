#![allow(clippy::expect_used)]

#[allow(dead_code)]
mod common;

use std::hint::black_box;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::{Input, check, generate};
use divan::Bencher;
use divan::counter::BytesCount;
use glyph_core::grapheme::{next_grapheme_boundary, prev_grapheme_boundary};
use glyph_core::position::{
    Encoding, char_to_line_col, encoded_to_line_col, line_col_to_char, line_col_to_encoded,
};
use glyph_core::{Edit, History, Rope, RopeSlice, Selection, Transaction};

#[global_allocator]
static ALLOC: divan::AllocProfiler = divan::AllocProfiler::system();

const VIEWPORT_LINES: usize = 200;
const VIEWPORT_CHARS: usize = 10_000;
const SESSION_KEYSTROKES: usize = 200;
const KEYSTROKE_GAP: Duration = Duration::from_millis(1);

fn main() {
    divan::main();
}

struct Fixture {
    input: Input,
    text: String,
    rope: Rope,
}

impl Fixture {
    fn mid(&self) -> usize {
        self.rope.len_chars() / 2
    }
}

// One input at a time: two 1 GB fixtures alive together would not fit
// next to the copies the benches make.
static SLOT: Mutex<Option<Arc<Fixture>>> = Mutex::new(None);

fn fixture(input: Input) -> Arc<Fixture> {
    let mut slot = SLOT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(fixture) = slot.as_ref().filter(|fixture| fixture.input == input) {
        return Arc::clone(fixture);
    }
    *slot = None;
    let generated = generate(input);
    let rope = Rope::from_str(&generated.text);
    check(input, &generated, &rope);
    let fixture = Arc::new(Fixture {
        input,
        text: generated.text,
        rope,
    });
    *slot = Some(Arc::clone(&fixture));
    fixture
}

fn typed(rope: &Rope, before: &Selection) -> Transaction {
    Transaction::change_by_selection(rope.len_chars(), before, |range| {
        Edit::insert(range.head, "x")
    })
    .map(|tx| {
        let after = before.map(tx.changes());
        tx.with_selection(after)
    })
    .expect("inserts at cursors are valid edits")
}

fn keystroke(history: &mut History, rope: &mut Rope, at: usize, now: Instant) {
    let before = Selection::point(at);
    let tx = typed(rope, &before);
    history
        .apply(&tx, &before, rope, now)
        .expect("the rope is the history's text");
}

fn session(fixture: &Fixture, keystrokes: usize, start: Instant) -> (Rope, History) {
    let mut rope = fixture.rope.clone();
    let mut history = History::new(rope.len_chars());
    let at = fixture.mid();
    for i in 0..keystrokes {
        keystroke(
            &mut history,
            &mut rope,
            at + i,
            start + KEYSTROKE_GAP * gap_count(i),
        );
    }
    (rope, history)
}

fn gap_count(i: usize) -> u32 {
    u32::try_from(i).expect("keystroke count fits u32")
}

fn open(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    bencher
        .counter(BytesCount::new(fixture.text.len()))
        .bench(|| Rope::from_reader(black_box(fixture.text.as_bytes())).expect("valid UTF-8"));
}

fn full_pass(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    bencher
        .counter(BytesCount::new(fixture.rope.len_bytes()))
        .bench(|| {
            let mut sink = io::sink();
            for chunk in fixture.rope.chunks() {
                sink.write_all(black_box(chunk).as_bytes())
                    .expect("the sink takes everything");
            }
        });
}

fn clone(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    bencher.bench(|| black_box(&fixture.rope).clone());
}

fn insert_one(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let before = Selection::point(fixture.mid());
    bencher
        .with_inputs(|| fixture.rope.clone())
        .bench_local_values(|mut rope| {
            let tx = typed(&rope, &before);
            tx.apply(&mut rope).expect("the selection fits");
            rope
        });
}

fn multi_cursor(bencher: Bencher, input: Input, cursors: usize) {
    let fixture = fixture(input);
    let len = fixture.rope.len_chars();
    let ranges = (0..cursors)
        .map(|i| glyph_core::Range::point(i * len / cursors))
        .collect();
    let before = Selection::new(ranges, 0).expect("cursors are distinct and sorted");
    assert_eq!(before.ranges().len(), cursors);
    bencher
        .with_inputs(|| fixture.rope.clone())
        .bench_local_values(|mut rope| {
            let tx = typed(&rope, &before);
            tx.apply(&mut rope).expect("the selection fits");
            rope
        });
}

fn history_apply_undo(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let before = Selection::point(fixture.mid());
    let now = Instant::now();
    bencher
        .with_inputs(|| (fixture.rope.clone(), History::new(fixture.rope.len_chars())))
        .bench_local_values(|(mut rope, mut history)| {
            let tx = typed(&rope, &before);
            history
                .apply(&tx, &before, &mut rope, now)
                .expect("the rope is the history's text");
            history
                .undo(&mut rope)
                .expect("the rope is the history's text");
            (rope, history)
        });
}

fn session_keystroke(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let start = Instant::now();
    let last = SESSION_KEYSTROKES - 1;
    let at = fixture.mid() + last;
    let now = start + KEYSTROKE_GAP * gap_count(last);
    let (_, history) = session(&fixture, SESSION_KEYSTROKES, start);
    assert_eq!(history.revision_count(), 2, "keystrokes did not merge");
    bencher
        .with_inputs(|| session(&fixture, last, start))
        .bench_local_values(|(mut rope, mut history)| {
            keystroke(&mut history, &mut rope, at, now);
            (rope, history)
        });
}

fn session_undo(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let start = Instant::now();
    bencher
        .with_inputs(|| session(&fixture, SESSION_KEYSTROKES, start))
        .bench_local_values(|(mut rope, mut history)| {
            history
                .undo(&mut rope)
                .expect("the rope is the history's text");
            (rope, history)
        });
}

fn last_char(fixture: &Fixture) -> usize {
    fixture.rope.len_chars() - 1
}

fn to_line_col(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let text = fixture.rope.slice(..);
    let at = last_char(&fixture);
    bencher.bench(|| char_to_line_col(text, black_box(at)).expect("in bounds"));
}

fn from_line_col(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let text = fixture.rope.slice(..);
    let pos = char_to_line_col(text, last_char(&fixture)).expect("in bounds");
    bencher.bench(|| line_col_to_char(text, black_box(pos)).expect("in bounds"));
}

fn to_utf16(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let text = fixture.rope.slice(..);
    let pos = char_to_line_col(text, last_char(&fixture)).expect("in bounds");
    bencher
        .bench(|| line_col_to_encoded(text, black_box(pos), Encoding::Utf16).expect("in bounds"));
}

fn from_utf16(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let text = fixture.rope.slice(..);
    let pos = char_to_line_col(text, last_char(&fixture)).expect("in bounds");
    let col = line_col_to_encoded(text, pos, Encoding::Utf16).expect("in bounds");
    bencher.bench(|| {
        encoded_to_line_col(text, black_box(pos.line), black_box(col), Encoding::Utf16)
            .expect("in bounds")
    });
}

fn grapheme_next(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let text = fixture.rope.slice(..);
    let at = fixture.mid();
    bencher.bench(|| next_grapheme_boundary(text, black_box(at)));
}

fn grapheme_prev(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let text = fixture.rope.slice(..);
    let at = fixture.mid();
    bencher.bench(|| prev_grapheme_boundary(text, black_box(at)));
}

fn viewport_lines(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let rope = &fixture.rope;
    let first = rope.len_lines() / 2;
    let last = (first + VIEWPORT_LINES).min(rope.len_lines());
    bencher.bench(|| {
        let mut bytes = 0;
        for line in black_box(first)..last {
            for chunk in rope.line(line).chunks() {
                bytes += black_box(chunk).len();
            }
        }
        bytes
    });
}

fn viewport_slice(bencher: Bencher, input: Input) {
    let fixture = fixture(input);
    let rope = &fixture.rope;
    let from = fixture.mid();
    let to = (from + VIEWPORT_CHARS).min(rope.len_chars());
    bencher.bench(|| {
        let mut bytes = 0;
        for chunk in rope.slice(black_box(from)..to).chunks() {
            bytes += black_box(chunk).len();
        }
        bytes
    });
}

macro_rules! input_benches {
    ($name:ident, $input:expr, $samples:literal, { $($extra:item)* }) => {
        #[divan::bench_group(sample_count = $samples)]
        mod $name {
            use super::{Bencher, Input};

            const INPUT: Input = $input;

            #[divan::bench(sample_size = 1)]
            fn open(bencher: Bencher) {
                super::open(bencher, INPUT);
            }

            #[divan::bench(sample_size = 1)]
            fn full_pass(bencher: Bencher) {
                super::full_pass(bencher, INPUT);
            }

            #[divan::bench]
            fn clone(bencher: Bencher) {
                super::clone(bencher, INPUT);
            }

            #[divan::bench]
            fn insert_one(bencher: Bencher) {
                super::insert_one(bencher, INPUT);
            }

            #[divan::bench(args = [1_000, 10_000])]
            fn multi_cursor(bencher: Bencher, cursors: usize) {
                super::multi_cursor(bencher, INPUT, cursors);
            }

            #[divan::bench]
            fn history_apply_undo(bencher: Bencher) {
                super::history_apply_undo(bencher, INPUT);
            }

            #[divan::bench]
            fn session_keystroke(bencher: Bencher) {
                super::session_keystroke(bencher, INPUT);
            }

            #[divan::bench]
            fn session_undo(bencher: Bencher) {
                super::session_undo(bencher, INPUT);
            }

            #[divan::bench]
            fn to_line_col(bencher: Bencher) {
                super::to_line_col(bencher, INPUT);
            }

            #[divan::bench]
            fn from_line_col(bencher: Bencher) {
                super::from_line_col(bencher, INPUT);
            }

            #[divan::bench]
            fn to_utf16(bencher: Bencher) {
                super::to_utf16(bencher, INPUT);
            }

            #[divan::bench]
            fn from_utf16(bencher: Bencher) {
                super::from_utf16(bencher, INPUT);
            }

            #[divan::bench]
            fn grapheme_next(bencher: Bencher) {
                super::grapheme_next(bencher, INPUT);
            }

            #[divan::bench]
            fn grapheme_prev(bencher: Bencher) {
                super::grapheme_prev(bencher, INPUT);
            }

            $($extra)*
        }
    };
}

input_benches!(multi_1m, Input::Multi1M, 100, {
    #[divan::bench]
    fn viewport_lines(bencher: Bencher) {
        super::viewport_lines(bencher, INPUT);
    }
});

input_benches!(multi_100m, Input::Multi100M, 100, {
    #[divan::bench]
    fn viewport_lines(bencher: Bencher) {
        super::viewport_lines(bencher, INPUT);
    }
});

input_benches!(multi_1g, Input::Multi1G, 5, {
    #[divan::bench]
    fn viewport_lines(bencher: Bencher) {
        super::viewport_lines(bencher, INPUT);
    }
});

input_benches!(line_1g, Input::Line1G, 5, {
    #[divan::bench]
    fn viewport_slice(bencher: Bencher) {
        super::viewport_slice(bencher, INPUT);
    }
});

input_benches!(cluster_10m, Input::Cluster10M, 100, {
    #[divan::bench]
    fn viewport_slice(bencher: Bencher) {
        super::viewport_slice(bencher, INPUT);
    }
});

/// R5 of change 098: grapheme steps that look at most `cap` chars, a
/// cluster longer than that cut at the cap; bench-only.
fn capped_next(text: RopeSlice<'_>, at: usize, cap: usize) -> usize {
    let end = at.saturating_add(cap).min(text.len_chars());
    at + next_grapheme_boundary(text.slice(at..end), 0)
}

fn capped_prev(text: RopeSlice<'_>, at: usize, cap: usize) -> usize {
    let start = at.saturating_sub(cap);
    start + prev_grapheme_boundary(text.slice(start..at), at - start)
}

const CAPPED_INPUTS: [&str; 2] = ["multi_1m", "cluster_10m"];

fn capped_input(name: &str) -> Arc<Fixture> {
    fixture(Input::from_name(name).expect("a known input"))
}

#[divan::bench(args = CAPPED_INPUTS, consts = [1_000, 10_000])]
fn grapheme_next_capped<const CAP: usize>(bencher: Bencher, name: &str) {
    let fixture = capped_input(name);
    let text = fixture.rope.slice(..);
    let at = fixture.mid();
    let step = capped_next(text, at, CAP);
    if name == "multi_1m" {
        assert_eq!(step, next_grapheme_boundary(text, at));
    } else {
        assert_eq!(step, at + CAP);
    }
    bencher.bench(|| capped_next(text, black_box(at), CAP));
}

#[divan::bench(args = CAPPED_INPUTS, consts = [1_000, 10_000])]
fn grapheme_prev_capped<const CAP: usize>(bencher: Bencher, name: &str) {
    let fixture = capped_input(name);
    let text = fixture.rope.slice(..);
    let at = fixture.mid();
    let step = capped_prev(text, at, CAP);
    if name == "multi_1m" {
        assert_eq!(step, prev_grapheme_boundary(text, at));
    } else {
        assert_eq!(step, at - CAP);
    }
    bencher.bench(|| capped_prev(text, black_box(at), CAP));
}

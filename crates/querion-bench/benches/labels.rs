//! Label jumps on a full 4K screen of one common pair: assigning the
//! labels alone, and the keys that find and label every target.

use std::time::Instant;

use divan::{Bencher, black_box};
use querion_config::{Key, KeyCode, KeymapFile, Modifiers, keymap};
use querion_core::{Range, Rope};
use querion_editor::{Editor, KeyPress, Keymap, LabelOrigin, LabelTarget, assign};

fn main() {
    divan::main();
}

const ROWS: usize = 100;
const COLUMNS: usize = 40;

fn labels() -> Vec<char> {
    querion_config::JUMP_LABELS_DEFAULT.chars().collect()
}

#[divan::bench]
fn assign_4000_targets(bencher: Bencher) {
    let editor = Editor::with_builtin_commands();
    let view = editor.focused();
    let targets: Vec<LabelTarget> = (0..ROWS * COLUMNS)
        .map(|n| {
            let (row, column) = (n / COLUMNS, n % COLUMNS * 4);
            let at = row * 161 + column;
            LabelTarget {
                view,
                range: Range::new(at, at + 2),
                row,
                column,
            }
        })
        .collect();
    let origin = LabelOrigin {
        view,
        row: ROWS / 2,
        column: 80,
    };
    let labels = labels();
    bencher
        .with_inputs(|| targets.clone())
        .bench_values(|targets| assign(black_box(targets), origin, &labels, &[]));
}

fn press(c: char) -> KeyPress {
    KeyPress {
        key: Key::new(KeyCode::Char(c), Modifiers::NONE),
        fallback: None,
        text: Some(c.to_string()),
    }
}

#[divan::bench]
fn label_jump_full_screen(bencher: Bencher) {
    let line = "ab  ".repeat(COLUMNS);
    let text = format!("{line}\n").repeat(ROWS * 2);
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    );
    if let Ok(keymap) = keymap {
        editor.set_keymap(keymap);
    }
    let doc = editor.open_document(Rope::from_str(&text), None);
    editor.show_document(doc).ok();
    let view = editor.focused();
    editor.set_view_size(view, ROWS, COLUMNS * 4).ok();
    let esc = KeyPress::new(Key::new(KeyCode::Esc, Modifiers::NONE));
    let now = Instant::now();
    bencher.bench_local(|| {
        for c in ['g', 'w', 'a', 'b'] {
            editor.key(&press(c), now).ok();
        }
        editor.key(&esc, now).ok();
    });
}

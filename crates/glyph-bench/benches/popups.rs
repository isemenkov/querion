//! The completion refilter on a large answer and the layout of a long
//! hover, both on the UI thread per key.

use divan::{Bencher, black_box};
use glyph_config::Languages;
use glyph_editor::completion::{CompletionItem, rank, sort_order};
use glyph_editor::markup::Markup;

fn main() {
    divan::main();
}

/// Labels like rust-analyzer's flyimport answer: many similar names.
fn items(count: usize) -> Vec<CompletionItem> {
    let stems = ["iter", "into", "len", "push", "map", "filter", "get", "set"];
    (0..count)
        .map(|n| CompletionItem {
            label: format!(
                "{}_{}_{n}",
                stems[n % stems.len()],
                stems[(n / 8) % stems.len()]
            ),
            sort_text: Some(format!("{:08}", n % 97)),
            ..CompletionItem::default()
        })
        .collect()
}

#[divan::bench(args = ["i", "it", "iter_ma"])]
fn refilter_5000(bencher: Bencher, query: &str) {
    let items = items(5000);
    let order = sort_order(&items);
    bencher.bench(|| rank(black_box(&items), &order, black_box(query)));
}

fn hover_markdown(lines: usize) -> String {
    let mut text = String::from("```rust\npub fn example(value: &str) -> Option<usize>\n```\n\n");
    for n in 0..lines {
        match n % 10 {
            0 => text.push_str("# A heading\n\n"),
            1..=3 => text.push_str(
                "Some *prose* with `code` and a [link](https://example.com) that wraps at the width.\n",
            ),
            4 => text.push_str("\n- a list item\n  - nested item\n"),
            5 => text.push_str("\n```rust\nlet x = example(\"a\").unwrap_or_default();\n```\n"),
            _ => text.push_str("More text on its own line of the paragraph.\n"),
        }
    }
    text
}

#[divan::bench]
fn hover_layout_200_lines_no_fences(bencher: Bencher) {
    let text: String = hover_markdown(200)
        .split("```")
        .enumerate()
        .filter(|(n, _)| n % 2 == 0)
        .map(|(_, part)| part)
        .collect();
    let languages = Languages::builtin();
    bencher.bench(|| {
        let markup = Markup::markdown(black_box(&text), &languages);
        markup.rows(black_box(80)).len()
    });
}

#[divan::bench]
fn hover_layout_200_lines(bencher: Bencher) {
    let text = hover_markdown(200);
    let languages = Languages::builtin();
    bencher.bench(|| {
        let markup = Markup::markdown(black_box(&text), &languages);
        markup.rows(black_box(80)).len()
    });
}

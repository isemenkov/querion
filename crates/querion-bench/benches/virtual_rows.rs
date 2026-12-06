//! Scrolling a 100 000-line file a wheel notch at a time and drawing the
//! 4K frame, without blocks and with 10 000 blocks of virtual rows;
//! building the rows of 10 000 diagnostics with every line showing them.

#![allow(clippy::expect_used)]

use std::fmt::Write as _;
use std::path::PathBuf;

use divan::{Bencher, black_box};
use querion_core::Rope;
use querion_editor::{
    Block, BlockSource, Diagnostic, Editor, FileText, InlineDiagnostics, Place, Role, Severity,
    VirtualRow,
};
use querion_render::{TextSettings, TextSystem};
use querion_ui::{Compositor, FrameInput, Minibuffer, Panes, TabBar, Theme, Viewport};

const FAMILY: &str = "JetBrains Mono";
const LINES: usize = 100_000;
const BLOCKS: usize = 10_000;
const NOTCH: isize = 3;

fn main() {
    divan::main();
}

fn editor(blocks: bool) -> Editor {
    let text = (0..LINES).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "    let value_{n} = compute(input_{n}, {n});");
        text
    });
    let mut editor = Editor::with_builtin_commands();
    editor.set_working_dir(PathBuf::from("/p"));
    editor.open_file(
        PathBuf::from("/p/src/long.txt"),
        FileText::new(Rope::from_str(&text)),
        Place::Focused,
    );
    if blocks {
        let row = |n: usize| VirtualRow {
            text: format!("    let old_{n} = compute(old_{n});"),
            background: Some(Role::Dim),
            ..VirtualRow::default()
        };
        let blocks = (0..BLOCKS)
            .map(|n| Block {
                line: n * (LINES / BLOCKS),
                rows: vec![row(2 * n), row(2 * n + 1)],
            })
            .collect();
        let view = editor.focused();
        editor
            .set_blocks(view, BlockSource::Test, blocks)
            .expect("blocks");
    }
    editor
}

/// A compositor drawing the editor's views on a 4K window, the views
/// sized to it.
fn compositor(editor: &mut Editor) -> (Compositor, TextSystem, FrameInput) {
    let text = TextSystem::bundled_only(TextSettings {
        family: FAMILY.to_owned(),
        font_size: 14.0,
        line_height: 20.0,
        tab_width: 4,
        ligatures: true,
    });
    let mut compositor = Compositor::new(Theme::default());
    compositor.push(Box::new(TabBar::new()));
    compositor.push(Box::new(Panes::new()));
    compositor.push(Box::new(Minibuffer::new()));
    let input = FrameInput {
        size: (3840.0, 2160.0),
        cursor_visible: true,
        spinner: 0,
        scale: 1.0,
    };
    for Viewport {
        view,
        rows,
        columns,
        width,
    } in compositor.viewports(editor, &text, input)
    {
        editor
            .set_view_size(view, rows, columns)
            .expect("view size");
        editor.set_view_width(view, width).expect("view width");
    }
    (compositor, text, input)
}

/// One wheel notch down and the frame after it, back to the top at the
/// end of the file.
#[divan::bench(args = [false, true], sample_count = 200)]
fn scroll_frame_4k(bencher: Bencher, blocks: bool) {
    let mut editor = editor(blocks);
    let (mut compositor, mut text, input) = compositor(&mut editor);
    let view = editor.focused();
    bencher.bench_local(|| {
        if !editor.scroll_view(view, NOTCH).expect("scroll") {
            editor.scroll_view_to(view, 0).expect("scroll");
        }
        black_box(compositor.frame(&editor, &mut text, input))
    });
}

/// A new set of 10 000 diagnostics, one every tenth line, laid out on
/// rows under their lines with `other-lines` on.
#[divan::bench(sample_count = 50)]
fn diagnostics_rows(bencher: Bencher) {
    let mut editor = editor(false);
    let view = editor.focused();
    editor.set_view_size(view, 100, 200).expect("view size");
    editor.set_inline_diagnostics(InlineDiagnostics {
        other_lines: Some(Severity::Hint),
        ..InlineDiagnostics::default()
    });
    let document = editor.focused_view().document();
    let text = editor.focused_document().text().clone();
    let items: Vec<Diagnostic> = (0..BLOCKS)
        .map(|n| {
            let start = text.line_to_char(n * (LINES / BLOCKS)) + 8;
            Diagnostic {
                start,
                end: start + 5,
                severity: Severity::Warning,
                message: format!("unused variable: `value_{n}`"),
                source: Some("rustc".to_owned()),
                code: Some("unused_variables".to_owned()),
                server: 0,
            }
        })
        .collect();
    bencher.bench_local(|| {
        editor
            .set_diagnostics(document, items.clone())
            .expect("diagnostics");
        black_box(editor.blocks(view).expect("blocks").len())
    });
}

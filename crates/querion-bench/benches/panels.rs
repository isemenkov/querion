//! The Problems panel's rebuild on a busy server and a 4K frame with the
//! docks open, both on the UI thread.

#![allow(clippy::expect_used)]

use std::fmt::Write as _;
use std::path::PathBuf;

use divan::{Bencher, black_box};
use querion_core::Rope;
use querion_editor::{
    Diagnostic, DockSide, DocumentId, Editor, FileText, PanelSettings, Place, Severity,
};
use querion_render::{TextSettings, TextSystem};
use querion_ui::{Compositor, DockPane, FrameInput, Minibuffer, Panes, TabBar, Theme, Viewport};

const FAMILY: &str = "JetBrains Mono";

fn main() {
    divan::main();
}

fn text() -> String {
    (0..400).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "    let value_{n} = compute(input_{n}, {n});");
        text
    })
}

/// `files` open documents with `per_file` diagnostics each.
fn editor(files: usize, per_file: usize) -> (Editor, Vec<DocumentId>) {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from("/p"), PathBuf::from("/p"));
    let text = text();
    let mut documents = Vec::new();
    for n in 0..files {
        let id = editor.open_file(
            PathBuf::from(format!("/p/src/module_{n}.rs")),
            FileText::new(Rope::from_str(&text)),
            Place::Focused,
        );
        let items = diagnostics(per_file, n);
        editor.set_diagnostics(id, items).expect("diagnostics");
        documents.push(id);
    }
    editor.settle_panels();
    (editor, documents)
}

fn diagnostics(count: usize, seed: usize) -> Vec<Diagnostic> {
    let severities = [
        Severity::Error,
        Severity::Warning,
        Severity::Info,
        Severity::Hint,
    ];
    (0..count)
        .map(|n| {
            let start = (n * 97 + seed * 13) % 15_000;
            Diagnostic {
                start,
                end: start + 5,
                severity: severities[(n + seed) % severities.len()],
                message: format!("cannot find value `input_{n}` in this scope"),
                source: Some("rustc".to_owned()),
                code: Some("E0425".to_owned()),
                docs: None,
                server: 0,
            }
        })
        .collect()
}

/// One server publish over 10 000 diagnostics in 200 files: the
/// diagnostics of one file replaced, then the panel rebuilt.
#[divan::bench]
fn problems_rebuild_10k(bencher: Bencher) {
    let (mut editor, documents) = editor(200, 50);
    let items = diagnostics(50, 7);
    bencher.bench_local(|| {
        editor
            .set_diagnostics(documents[0], black_box(items.clone()))
            .expect("diagnostics");
        editor.settle_panels();
    });
}

/// A 4K frame of one view, then with the Problems panel in the left
/// dock and the Locations panel in the bottom one, both open.
#[divan::bench(args = [false, true])]
fn frame_4k_docks(bencher: Bencher, docks: bool) {
    let (mut editor, _) = editor(20, 50);
    editor.set_panel_settings(PanelSettings {
        problems: DockSide::Left,
        locations: DockSide::Bottom,
        ..PanelSettings::default()
    });
    if docks {
        editor.run_typed("problems", std::time::Instant::now()).ok();
        editor
            .run_typed("locations", std::time::Instant::now())
            .ok();
    }
    let mut text = TextSystem::bundled_only(TextSettings {
        family: FAMILY.to_owned(),
        font_size: 14.0,
        line_height: 20.0,
        tab_width: 4,
        ligatures: true,
    });
    let mut compositor = Compositor::new(Theme::default());
    compositor.push(Box::new(TabBar::new()));
    compositor.push(Box::new(Panes::new()));
    for side in [DockSide::Left, DockSide::Right, DockSide::Bottom] {
        compositor.push(Box::new(DockPane::new(side)));
    }
    compositor.push(Box::new(Minibuffer::new()));
    let input = FrameInput {
        size: (3840.0, 2160.0),
        cursor_visible: true,
        spinner: 0,
        scale: 1.0,
    };
    bencher.bench_local(|| {
        for (side, rows, columns) in compositor.dock_sizes(&editor, &text, input) {
            editor.set_dock_size(side, rows, columns);
        }
        for Viewport {
            view,
            rows,
            columns,
            width,
        } in compositor.viewports(&editor, &text, input)
        {
            editor
                .set_view_size(view, rows, columns)
                .expect("view size");
            editor.set_view_width(view, width).expect("view width");
        }
        black_box(compositor.frame(&editor, &mut text, input))
    });
}

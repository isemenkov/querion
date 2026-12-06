//! A 4K frame with the database panel's dock open, on the UI thread.

#![allow(clippy::expect_used)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use divan::{Bencher, black_box};
use querion_config::Databases;
use querion_core::Rope;
use querion_editor::{DockSide, Editor, FileText, Invocation, PanelSettings, Place};
use querion_render::{TextSettings, TextSystem};
use querion_ui::{Compositor, DockPane, FrameInput, Minibuffer, Panes, TabBar, Theme, Viewport};

const FAMILY: &str = "JetBrains Mono";

const CONNECTIONS: usize = 200;

fn main() {
    divan::main();
}

/// A document open and `CONNECTIONS` connections in the database panel.
fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor.set_working_dir(PathBuf::from("/p"));
    let text = (0..400).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "select value_{n} from items where id = {n};");
        text
    });
    editor.open_file(
        PathBuf::from("/p/query.sql"),
        FileText::new(Rope::from_str(&text)),
        Place::Focused,
    );
    let config = (0..CONNECTIONS).fold(String::new(), |mut config, n| {
        let _ = writeln!(
            config,
            "[connections.db_{n}]\nengine = \"sqlite\"\npath = \"/p/db_{n}.sqlite\""
        );
        config
    });
    let databases = Databases::parse(&config, Path::new("/c")).expect("databases");
    editor.set_databases(databases);
    editor.settle_panels();
    editor
}

/// A 4K frame of one view, then with the database panel open in the
/// left dock.
#[divan::bench(args = [false, true])]
fn frame_4k_docks(bencher: Bencher, docks: bool) {
    let mut editor = editor();
    editor.set_panel_settings(PanelSettings {
        database: DockSide::Left,
        ..PanelSettings::default()
    });
    if docks {
        editor
            .run("toggle_left_dock", Invocation::new(Instant::now()))
            .expect("dock opened");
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

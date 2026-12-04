use std::sync::Arc;
use std::time::Instant;

use querion_core::{Rope, Selection};
use querion_editor::{
    Affinity, Diagnostic, Editor, Inlay, InlayContent, InlaySource, Measure, Mode, Role, Severity,
};

use crate::common::{file_editor, keys};

fn hint(pos: usize, text: &str) -> Inlay {
    Inlay {
        pos,
        affinity: Affinity::Before,
        content: InlayContent::Text {
            text: text.to_owned(),
            role: Role::Text,
        },
    }
}

fn set(editor: &mut Editor, inlays: Vec<Inlay>) {
    let doc = editor.focused_view().document();
    assert_eq!(editor.set_inlays(doc, InlaySource::Test, inlays), Ok(()));
}

fn shown(editor: &Editor, lines: std::ops::Range<usize>) -> Vec<(usize, String)> {
    editor
        .inlays(editor.focused(), lines)
        .iter()
        .map(|inlay| (inlay.pos, inlay.content.text().to_owned()))
        .collect()
}

#[test]
fn a_view_gets_the_inlays_of_its_lines_until_they_change() {
    let mut editor = file_editor(Mode::Normal, "#[a|]#b\ncd\nef", "/t/a.txt");
    let view = editor.focused();
    assert!(editor.inlays(view, 0..3).is_empty());
    set(&mut editor, vec![hint(2, "x"), hint(3, "y"), hint(8, "z")]);
    assert_eq!(shown(&editor, 1..2), [(3, "y".to_owned())]);
    assert_eq!(
        shown(&editor, 0..1),
        [(2, "x".to_owned())],
        "the line end holds its inlay, the next line's start does not"
    );
    assert_eq!(shown(&editor, 2..3), [(8, "z".to_owned())]);
    let first = editor.inlays(view, 0..3);
    assert!(Arc::ptr_eq(&first, &editor.inlays(view, 0..3)));
    let generation = editor.inlays_generation(view);
    set(&mut editor, vec![hint(3, "y")]);
    assert!(editor.inlays_generation(view) > generation);
    assert_eq!(shown(&editor, 0..3), [(3, "y".to_owned())]);
    keys(&mut editor, "i o n e esc");
    assert_eq!(shown(&editor, 0..3), [(6, "y".to_owned())]);
}

#[test]
fn inlays_take_room_on_wrapped_rows() {
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(Rope::from_str("aaaa bbbb\n"), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_view_size(view, 10, 10), Ok(()));
    assert_eq!(editor.set_view_width(view, 101.0), Ok(()));
    editor.set_measure(Measure::cells(10.0, 4));
    editor.set_soft_wrap(true);
    let parts = |editor: &Editor| editor.view_rows(view).map(|rows| rows.parts(0));
    assert_eq!(parts(&editor), Ok(1));
    assert_eq!(
        editor.set_inlays(doc, InlaySource::Test, vec![hint(4, ": hint")]),
        Ok(())
    );
    assert_eq!(parts(&editor), Ok(2));
    assert_eq!(
        editor.view_rows(view).map(|rows| rows.span(0, 1)),
        Ok((4, 9))
    );
    assert_eq!(
        editor.set_inlays(doc, InlaySource::Test, Vec::new()),
        Ok(())
    );
    assert_eq!(parts(&editor), Ok(1));
}

#[test]
fn a_diagnostic_points_past_the_inlays_before_it() {
    let mut editor = file_editor(Mode::Normal, "#[l|]#et a = b;", "/t/a.txt");
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 20, 80), Ok(()));
    let doc = editor.focused_view().document();
    let item = Diagnostic {
        start: 4,
        end: 5,
        severity: Severity::Error,
        message: "unused".to_owned(),
        source: None,
        code: None,
        docs: None,
        server: 0,
    };
    assert_eq!(editor.set_diagnostics(doc, vec![item]), Ok(()));
    let rows = |editor: &Editor| {
        editor
            .blocks(view)
            .map_or_default(|blocks| blocks[0].rows[0].sketch())
    };
    assert_eq!(rows(&editor), "    └─ unused");
    set(
        &mut editor,
        vec![hint(1, "<>"), hint(4, "!"), hint(5, "after")],
    );
    assert_eq!(rows(&editor), "       └─ unused");
}

#[test]
fn an_inlay_whose_char_is_deleted_is_gone() {
    let mut editor = file_editor(Mode::Normal, "#[a|]#bc", "/t/a.txt");
    set(
        &mut editor,
        vec![Inlay {
            pos: 1,
            affinity: Affinity::After,
            content: InlayContent::Swatch {
                color: querion_config::Color::rgb(1, 2, 3),
            },
        }],
    );
    let view = editor.focused();
    assert_eq!(editor.set_selection(view, Selection::single(1, 2)), Ok(()));
    assert_eq!(
        editor.run(
            "delete_selection",
            querion_editor::Invocation::new(Instant::now())
        ),
        Ok(())
    );
    assert_eq!(shown(&editor, 0..1), []);
}

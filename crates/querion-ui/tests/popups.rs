#[allow(dead_code)]
mod common;

use common::Case;
use insta::assert_snapshot;
use querion_core::Selection;
use querion_editor::completion::Source;
use querion_editor::{CompletionItem, Diagnostic, Doc, Mode, Severity};
use querion_render::{CornerAt, Quad, Rect, Rgba};
use querion_ui::{Hit, Theme};

/// The popups' layer: after the tab bar, the panes and the minibuffer.
const LAYER: usize = 3;

fn opened(text: &str, size: (f32, f32)) -> Case {
    Case::themed(text, Some("main.rs"), size, Theme::default()).with_popups()
}

fn at(mut case: Case, pos: usize) -> Case {
    let view = case.editor.focused();
    case.editor
        .set_selection(view, Selection::point(pos))
        .unwrap_or_else(|err| panic!("{err}"));
    case.scene(true);
    case
}

/// The popup layer's runs of consecutive quads in `color`: each box
/// pushes its pieces of one color together.
fn runs(case: &mut Case, color: Rgba) -> Vec<Vec<Quad>> {
    let scene = case.scene(true);
    let mut runs: Vec<Vec<Quad>> = Vec::new();
    let mut open = false;
    for quad in scene
        .layers
        .get(LAYER)
        .map_or(&[][..], |layer| &layer.under)
    {
        if quad.color != color {
            open = false;
        } else if open && let Some(run) = runs.last_mut() {
            run.push(*quad);
        } else {
            runs.push(vec![*quad]);
            open = true;
        }
    }
    runs
}

fn union(quads: &[Quad]) -> Rect {
    let left = quads
        .iter()
        .map(|quad| quad.rect.x)
        .fold(f32::MAX, f32::min);
    let top = quads
        .iter()
        .map(|quad| quad.rect.y)
        .fold(f32::MAX, f32::min);
    let right = quads
        .iter()
        .map(|quad| quad.rect.x + quad.rect.width)
        .fold(f32::MIN, f32::max);
    let bottom = quads
        .iter()
        .map(|quad| quad.rect.y + quad.rect.height)
        .fold(f32::MIN, f32::max);
    Rect::new(left, top, right - left, bottom - top)
}

/// The popup boxes, one rect for each box's border pieces.
fn borders(case: &mut Case) -> Vec<Rect> {
    runs(case, Theme::default().border)
        .iter()
        .map(|run| union(run))
        .collect()
}

fn rounded(quads: &[Quad]) -> Vec<CornerAt> {
    quads
        .iter()
        .filter_map(|quad| quad.corner.map(|corner| corner.at))
        .collect()
}

fn caret(case: &mut Case) -> Rect {
    let caret = case.caret().unwrap_or_else(|| panic!("no caret"));
    let parts: Vec<f32> = caret
        .split(' ')
        .map(|part| part.parse().unwrap_or_else(|err| panic!("{err}")))
        .collect();
    Rect::new(parts[0], parts[1], parts[2], parts[3])
}

/// The hover of a diagnostic over the whole text saying `text`.
fn hover(mut case: Case, text: &str) -> Case {
    let doc = case.editor.focused_view().document();
    let end = case.editor.focused_document().text().len_chars();
    case.editor.set_inline_diagnostics_shown(false);
    case.editor
        .set_diagnostics(
            doc,
            vec![Diagnostic {
                start: 0,
                end,
                severity: Severity::Info,
                message: text.to_owned(),
                source: None,
                code: None,
                server: 0,
            }],
        )
        .unwrap_or_else(|err| panic!("{err}"));
    case.keys("space k")
}

fn menu(mut case: Case, items: Vec<CompletionItem>) -> Case {
    case = case.mode(Mode::Insert);
    case.editor.offer_completions(items);
    case
}

/// A name from a database's schema, the items that show a detail box.
fn item(label: &str, kind: u32, detail: Option<&str>) -> CompletionItem {
    CompletionItem {
        source: Source::Database,
        label: label.to_owned(),
        kind: Some(kind),
        detail: detail.map(str::to_owned),
        ..CompletionItem::default()
    }
}

const CODE: &str = "fn main() {\n    body();\n}\n";

#[test]
fn hover_below_the_cursor_with_its_diagnostics() {
    let mut case = at(opened(CODE, common::SIZE), 16);
    let doc = case.editor.focused_view().document();
    case.editor.set_inline_diagnostics_shown(false);
    case.editor
        .set_diagnostics(
            doc,
            vec![Diagnostic {
                start: 16,
                end: 20,
                severity: Severity::Error,
                message: "cannot find `body`".to_owned(),
                source: Some("rustc".to_owned()),
                code: Some("E0425".to_owned()),
                server: 0,
            }],
        )
        .unwrap_or_else(|err| panic!("{err}"));
    let mut case = case.keys("space k");
    let cursor = caret(&mut case);
    let boxes = borders(&mut case);
    assert_eq!(boxes.len(), 1);
    assert!(
        (boxes[0].y - (cursor.y + cursor.height)).abs() < 0.01,
        "{boxes:?} {cursor:?}"
    );
    assert_snapshot!(case.layer(LAYER));
}

#[test]
fn hover_rows_step_by_the_line_height_at_both_ends() {
    for line_height in [14.0, 28.0] {
        let case = at(opened(CODE, common::SIZE).line_height(line_height), 16);
        let mut case = hover(case, "fn body()\n\nRuns the body.");
        let cursor = caret(&mut case);
        assert!((cursor.height - line_height).abs() < 0.01, "{cursor:?}");
        let boxes = borders(&mut case);
        assert_eq!(boxes.len(), 1);
        assert!(
            (boxes[0].y - (cursor.y + cursor.height)).abs() < 0.01,
            "{boxes:?} {cursor:?}"
        );
        assert_snapshot!(
            format!("hover_rows_step_by_the_line_height_{line_height}"),
            case.layer(LAYER)
        );
    }
}

#[test]
fn hover_flips_above_at_the_bottom_row() {
    let text = (0..30)
        .map(|n| format!("line {n}\n"))
        .collect::<Vec<_>>()
        .concat();
    let end = text.chars().count() - 1;
    let case = at(opened(&text, common::SIZE), end);
    let mut case = hover(case, "one\n\ntwo");
    let cursor = caret(&mut case);
    let boxes = borders(&mut case);
    assert_eq!(boxes.len(), 1);
    assert!(
        (boxes[0].y + boxes[0].height - cursor.y).abs() < 0.01,
        "{boxes:?} {cursor:?}"
    );
}

#[test]
fn hover_is_pushed_left_at_the_right_edge() {
    let line = "x".repeat(40);
    let case = at(opened(&format!("{line}\n"), common::SIZE), 39);
    let mut case = hover(case, "a hover text that is fairly long");
    let boxes = borders(&mut case);
    assert_eq!(boxes.len(), 1);
    let right = boxes[0].x + boxes[0].width;
    assert!((right - common::SIZE.0).abs() < 0.01, "{boxes:?}");
}

#[test]
fn a_scrolled_hover_shows_its_later_rows() {
    let text = (1..=20)
        .map(|n| format!("row {n}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let case = at(opened(CODE, common::SIZE), 0);
    let mut case = hover(case, &text);
    let before = case.layer(LAYER);
    let mut case = case.keys("C-d");
    let after = case.layer(LAYER);
    assert!(before.contains("\"info: row 1\""), "{before}");
    assert!(!after.contains("\"info: row 1\""), "{after}");
    assert!(after.contains("\"row 3\""), "{after}");
}

#[test]
fn completion_rows_with_matched_chars_and_cut_details() {
    let case = at(opened("fn a() {\n    it\n}\n", (500.0, 300.0)), 15);
    let mut case = menu(
        case,
        vec![
            item("iter", 2, Some("fn(&self) -> Iter<'_, T>")),
            item(
                "into_iter",
                2,
                Some("fn(self) -> IntoIter<T, A> where A: Allocator + a very long tail"),
            ),
            item("item_old", 3, None),
            item("len", 2, None),
        ],
    );
    assert_snapshot!(case.layer(LAYER));
}

#[test]
fn the_doc_box_goes_right_then_left_then_nowhere() {
    let documented = |label: &str| CompletionItem {
        documentation: Some(Doc {
            markdown: false,
            text: "Some documentation of this item.".to_owned(),
        }),
        ..item(label, 3, None)
    };
    let mut left = at(opened("ab\n", (600.0, 300.0)), 0);
    left = menu(left, vec![documented("abc")]);
    let boxes = borders(&mut left);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(
        boxes[1].x >= boxes[0].x + boxes[0].width - 0.01,
        "{boxes:?}"
    );
    let line = format!("{}ab\n", " ".repeat(60));
    let mut right = at(opened(&line, (600.0, 300.0)), 60);
    right = menu(right, vec![documented("abc")]);
    let boxes = borders(&mut right);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(
        boxes[1].x + boxes[1].width <= boxes[0].x + 0.01,
        "{boxes:?}"
    );
    let mut narrow = at(opened("ab\n", (200.0, 300.0)), 0);
    narrow = menu(narrow, vec![documented("abc")]);
    assert_eq!(borders(&mut narrow).len(), 1);
}

#[test]
fn a_hover_box_rounds_all_four_corners() {
    let case = at(opened(CODE, common::SIZE), 0);
    let mut case = hover(case, "docs here");
    let runs = runs(&mut case, Theme::default().border);
    assert_eq!(runs.len(), 1);
    assert_eq!(
        rounded(&runs[0]),
        [
            CornerAt::TopLeft,
            CornerAt::TopRight,
            CornerAt::BottomLeft,
            CornerAt::BottomRight
        ]
    );
    let inner = self::runs(&mut case, Theme::default().popup_background);
    assert_eq!(rounded(&inner[0]).len(), 4);
}

#[test]
fn a_menu_and_its_documentation_join_with_square_corners() {
    let documented = CompletionItem {
        documentation: Some(Doc {
            markdown: false,
            text: "Some documentation of this item.".to_owned(),
        }),
        ..item("abc", 3, None)
    };
    let mut case = menu(at(opened("ab\n", (600.0, 300.0)), 0), vec![documented]);
    let runs = runs(&mut case, Theme::default().border);
    assert_eq!(runs.len(), 2, "{runs:?}");
    let (menu, doc) = (union(&runs[0]), union(&runs[1]));
    assert!((menu.height - doc.height).abs() < 0.01, "{menu:?} {doc:?}");
    assert_eq!(rounded(&runs[0]), [CornerAt::TopLeft, CornerAt::BottomLeft]);
    assert_eq!(
        rounded(&runs[1]),
        [CornerAt::TopRight, CornerAt::BottomRight]
    );
}

#[test]
fn a_selected_first_row_is_cut_by_the_inner_corners() {
    let mut case = menu(
        at(opened("ab\n", common::SIZE), 2),
        vec![item("abc", 3, None), item("abd", 3, None)],
    );
    let runs = runs(&mut case, Theme::default().selection);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(rounded(&runs[0]), [CornerAt::TopLeft, CornerAt::TopRight]);
}

#[test]
fn an_anchor_scrolled_out_of_view_draws_nothing() {
    let text = (0..40)
        .map(|n| format!("line {n}\n"))
        .collect::<Vec<_>>()
        .concat();
    let case = at(opened(&text, common::SIZE), 0);
    let mut case = hover(case, "docs");
    assert_eq!(borders(&mut case).len(), 1);
    let view = case.editor.focused();
    case.editor
        .scroll_view_to(view, 20)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(case.editor.popups().hover().is_some());
    assert_eq!(borders(&mut case), []);
}

#[test]
fn popups_take_the_pointer_and_the_picker_lies_over_them() {
    let case = at(opened(CODE, common::SIZE), 0);
    let mut case = hover(case, "docs here");
    let boxes = borders(&mut case);
    let inside = (boxes[0].x + 4.0, boxes[0].y + 4.0);
    assert_eq!(case.hit(inside), Hit::Popup);
    let below = (boxes[0].x + 4.0, boxes[0].y + boxes[0].height + 2.0);
    assert_ne!(case.hit(below), Hit::Popup);
    let mut menu_case = menu(
        at(opened("ab\n", common::SIZE), 2),
        vec![item("abc", 3, None)],
    );
    let boxes = borders(&mut menu_case);
    assert_eq!(
        menu_case.hit((boxes[0].x + 2.0, boxes[0].y + 2.0)),
        Hit::Popup
    );
    let mut picked = at(opened(CODE, common::SIZE), 0).with_picker();
    picked = hover(picked, "docs");
    picked = picked.keys("space f");
    let scene = picked.scene(true);
    assert_eq!(scene.layers.len(), 5);
    assert_ne!(scene.layers[LAYER + 1].under, []);
}

#[test]
fn completion_kinds_show_as_icons_in_one_cell() {
    let case = at(opened("fn a() {\n    it\n}\n", (500.0, 300.0)), 15).icons();
    let mut case = menu(
        case,
        vec![
            item("iter", 2, Some("fn(&self) -> Iter<'_, T>")),
            item("item", 22, None),
            item("it", 99, Some("other")),
            CompletionItem {
                kind: None,
                ..item("itself", 0, Some("none"))
            },
        ],
    );
    assert_snapshot!(case.layer(LAYER));
}

#[test]
fn hover_sits_below_the_cursor_on_a_view_with_gaps() {
    let nested = "fn f(x: u8) {\n    if x > 1 {\n        g(|y| {\n            y\n        });\n    } else {\n        h();\n    }\n}\n";
    let case = opened(nested, (500.0, 400.0)).code_blocks().parsed();
    let case = at(case, 80);
    let mut case = hover(case, "fn h()");
    let cursor = caret(&mut case);
    assert!(
        (cursor.y - (4.0 + 5.0 * 20.0 + 25.0)).abs() < 0.01,
        "{cursor:?} below the gaps"
    );
    let boxes = borders(&mut case);
    assert_eq!(boxes.len(), 1);
    assert!(
        (boxes[0].y - (cursor.y + cursor.height)).abs() < 0.01,
        "{boxes:?} {cursor:?}"
    );
}

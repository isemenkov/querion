#[allow(dead_code)]
mod common;

use std::collections::BTreeMap;
use std::time::Instant;

use common::Case;
use insta::assert_snapshot;
use querion_core::Selection;
use querion_core::position::Encoding;
use querion_editor::completion::Source;
use querion_editor::completion::TextEdit;
use querion_editor::signature::{Parameter, ParameterLabel, Signature, SignatureHelp};
use querion_editor::{
    CompletionItem, CompletionSettings, Diagnostic, Doc, Mode, Request, ServerFeatures, Severity,
};
use querion_render::{CornerAt, Quad, Rect, Rgba};
use querion_ui::{Hit, SyntaxStyle, Theme};

/// The popups' layer: after the tab bar, the panes and the minibuffer.
const LAYER: usize = 3;

fn served(text: &str, size: (f32, f32)) -> Case {
    served_in(text, size, Theme::default())
}

fn served_in(text: &str, size: (f32, f32), theme: Theme) -> Case {
    let mut case = Case::themed(text, Some("main.rs"), size, theme).with_popups();
    let doc = case.editor.focused_view().document();
    case.editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|err| panic!("{err}"));
    case.editor
        .set_server_features(
            doc,
            ServerFeatures {
                hover: true,
                completion: Some(vec![".".to_owned()]),
                resolve: false,
                signature: Some((vec!["(".to_owned()], Vec::new())),
                ..ServerFeatures::default()
            },
        )
        .unwrap_or_else(|err| panic!("{err}"));
    case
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

/// The request the editor made last, as its seq.
fn last_seq(case: &mut Case) -> u64 {
    case.editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Hover { seq, .. }
            | Request::Completion { seq, .. }
            | Request::SignatureHelp { seq, .. } => Some(seq),
            _ => None,
        })
        .next_back()
        .unwrap_or_else(|| panic!("nothing asked"))
}

fn hover(mut case: Case, text: &str) -> Case {
    case = case.keys("space k");
    let seq = last_seq(&mut case);
    let doc = case.editor.focused_view().document();
    let doc_text = Doc {
        markdown: true,
        text: text.to_owned(),
    };
    assert!(case.editor.hover_result(doc, seq, Some(doc_text)));
    case
}

fn menu(mut case: Case, items: Vec<CompletionItem>) -> Case {
    case = case.mode(Mode::Insert).keys("C-x");
    let seq = last_seq(&mut case);
    let doc = case.editor.focused_view().document();
    assert!(
        case.editor
            .completion_result(doc, seq, false, items, Instant::now())
    );
    case
}

fn item(label: &str, kind: u32, detail: Option<&str>) -> CompletionItem {
    CompletionItem {
        label: label.to_owned(),
        kind: Some(kind),
        detail: detail.map(str::to_owned),
        ..CompletionItem::default()
    }
}

const CODE: &str = "fn main() {\n    body();\n}\n";

#[test]
fn snippet_tabstops_stay_solid() {
    let mut case = at(served(CODE, common::SIZE), 0);
    let mut experiments = querion_config::Experiments::none(querion_config::EXPERIMENTS);
    assert!(experiments.set("snippets", true));
    case.editor.set_experiments(experiments);
    let snippet = CompletionItem {
        insert_text: Some("foo(${1:ab}, ${2:c})$0".to_owned()),
        snippet: true,
        ..item("foo", 3, None)
    };
    let mut case = menu(case, vec![snippet]).keys("tab");
    assert_eq!(
        case.editor.snippet_marks(case.editor.focused()),
        [(4, 6), (8, 9)]
    );
    let scene = case.scene(false);
    let marks: Vec<Rect> = scene.layers[1]
        .under
        .iter()
        .filter(|quad| quad.color == Theme::default().snippet_tabstop)
        .map(|quad| quad.rect)
        .collect();
    let cell = 8.4;
    let widths: Vec<f32> = marks.iter().map(|rect| rect.width / cell).collect();
    assert_eq!(marks.len(), 2, "{marks:?}");
    assert!((widths[0] - 2.0).abs() < 1e-3, "{marks:?}");
    assert!((widths[1] - 1.0).abs() < 1e-3, "{marks:?}");
}

#[test]
fn hover_below_the_cursor_with_its_diagnostics() {
    let mut case = at(served(CODE, common::SIZE), 16);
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
                docs: None,
                server: 0,
            }],
        )
        .unwrap_or_else(|err| panic!("{err}"));
    let mut case = hover(case, "```rust\nfn body()\n```\n\nRuns the *body*.");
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
        let case = at(served(CODE, common::SIZE).line_height(line_height), 16);
        let mut case = hover(case, "```rust\nfn body()\n```\n\nRuns the *body*.");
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
    let case = at(served(&text, common::SIZE), end);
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
    let case = at(served(&format!("{line}\n"), common::SIZE), 39);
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
    let case = at(served(CODE, common::SIZE), 0);
    let mut case = hover(case, &text);
    let before = case.layer(LAYER);
    let mut case = case.keys("C-d");
    let after = case.layer(LAYER);
    assert!(before.contains("\"row 1\""), "{before}");
    assert!(!after.contains("\"row 1\""), "{after}");
    assert!(after.contains("\"row 3\""), "{after}");
}

#[test]
fn completion_rows_with_matched_chars_and_cut_details() {
    let case = at(served("fn a() {\n    it\n}\n", (500.0, 300.0)), 15);
    let mut case = menu(
        case,
        vec![
            item("iter", 2, Some("fn(&self) -> Iter<'_, T>")),
            item(
                "into_iter",
                2,
                Some("fn(self) -> IntoIter<T, A> where A: Allocator + a very long tail"),
            ),
            CompletionItem {
                deprecated: true,
                ..item("item_old", 3, None)
            },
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
    let mut left = at(served("ab\n", (600.0, 300.0)), 0);
    left = menu(left, vec![documented("abc")]);
    let boxes = borders(&mut left);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(
        boxes[1].x >= boxes[0].x + boxes[0].width - 0.01,
        "{boxes:?}"
    );
    let line = format!("{}ab\n", " ".repeat(60));
    let mut right = at(served(&line, (600.0, 300.0)), 60);
    right = menu(right, vec![documented("abc")]);
    let boxes = borders(&mut right);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(
        boxes[1].x + boxes[1].width <= boxes[0].x + 0.01,
        "{boxes:?}"
    );
    let mut narrow = at(served("ab\n", (200.0, 300.0)), 0);
    narrow = menu(narrow, vec![documented("abc")]);
    assert_eq!(borders(&mut narrow).len(), 1);
}

#[test]
fn a_hover_box_rounds_all_four_corners() {
    let case = at(served(CODE, common::SIZE), 0);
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
    let mut case = menu(at(served("ab\n", (600.0, 300.0)), 0), vec![documented]);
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
        at(served("ab\n", common::SIZE), 2),
        vec![item("abc", 3, None), item("abd", 3, None)],
    );
    let runs = runs(&mut case, Theme::default().selection);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(rounded(&runs[0]), [CornerAt::TopLeft, CornerAt::TopRight]);
}

#[test]
fn signature_above_with_the_menu_below() {
    let case = at(served("\n\n\nfn a() {\n    f\n}\n", (500.0, 300.0)), 17);
    let mut case = case.mode(Mode::Insert);
    case.editor
        .insert_text("(", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = last_seq(&mut case);
    let doc = case.editor.focused_view().document();
    let help = SignatureHelp {
        signatures: vec![Signature {
            label: "fn f(a: u8, b: u8)".to_owned(),
            documentation: None,
            parameters: vec![
                Parameter {
                    label: ParameterLabel::Offsets(5, 10),
                    documentation: None,
                },
                Parameter {
                    label: ParameterLabel::Offsets(12, 17),
                    documentation: None,
                },
            ],
            active_parameter: None,
        }],
        active_signature: None,
        active_parameter: Some(1),
    };
    assert!(case.editor.signature_result(doc, seq, Some(help)));
    let mut case = menu(case, vec![item("alpha", 6, None), item("beta", 6, None)]);
    let cursor = caret(&mut case);
    let boxes = borders(&mut case);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(
        boxes[0].y >= cursor.y + cursor.height - 0.01,
        "menu {boxes:?}"
    );
    assert!(
        boxes[1].y + boxes[1].height <= cursor.y + 0.01,
        "signature {boxes:?}"
    );
    assert_snapshot!(case.layer(LAYER));
}

#[test]
fn an_anchor_scrolled_out_of_view_draws_nothing() {
    let text = (0..40)
        .map(|n| format!("line {n}\n"))
        .collect::<Vec<_>>()
        .concat();
    let case = at(served(&text, common::SIZE), 0);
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
    let case = at(served(CODE, common::SIZE), 0);
    let mut case = hover(case, "docs here");
    let boxes = borders(&mut case);
    let inside = (boxes[0].x + 4.0, boxes[0].y + 4.0);
    assert_eq!(case.hit(inside), Hit::Popup);
    let below = (boxes[0].x + 4.0, boxes[0].y + boxes[0].height + 2.0);
    assert_ne!(case.hit(below), Hit::Popup);
    let mut menu_case = menu(
        at(served("ab\n", common::SIZE), 2),
        vec![item("abc", 3, None)],
    );
    let boxes = borders(&mut menu_case);
    assert_eq!(
        menu_case.hit((boxes[0].x + 2.0, boxes[0].y + 2.0)),
        Hit::Popup
    );
    let mut picked = at(served(CODE, common::SIZE), 0).with_picker();
    picked = hover(picked, "docs");
    picked = picked.keys("space f");
    let scene = picked.scene(true);
    assert_eq!(scene.layers.len(), 5);
    assert_ne!(scene.layers[LAYER + 1].under, []);
}

#[test]
fn additional_edit_items_render_like_others() {
    let case = at(served("x\n", common::SIZE), 1);
    let mut case = menu(
        case,
        vec![CompletionItem {
            additional: vec![TextEdit {
                start: 0,
                end: 0,
                text: "use x;\n".to_owned(),
            }],
            ..item("xy", 22, Some("struct"))
        }],
    );
    assert_eq!(borders(&mut case).len(), 2, "the menu and its detail");
}

fn method(label: &str, about: &str, detail: Option<&str>) -> CompletionItem {
    CompletionItem {
        source: Source::Server,
        label_detail: detail.map(str::to_owned),
        label_description: Some(about.to_owned()),
        detail: Some(about.to_owned()),
        ..item(label, 2, None)
    }
}

#[test]
fn completion_rows_as_code_keep_matches_and_cut_parameters_first() {
    let theme = Theme {
        syntax: BTreeMap::from([
            (
                "function".to_owned(),
                SyntaxStyle::from(Rgba::rgb(0xff, 0, 0)),
            ),
            ("type".to_owned(), SyntaxStyle::from(Rgba::rgb(0, 0, 0xff))),
            (
                "keyword".to_owned(),
                SyntaxStyle::from(Rgba::rgb(0, 0xff, 0)),
            ),
        ]),
        ..Theme::default()
    };
    let mut case = served_in("fn a() {\n    i\n}\n", (900.0, 300.0), theme);
    let doc = case.editor.focused_view().document();
    case.editor
        .set_server_features(
            doc,
            ServerFeatures {
                server: "rust-analyzer".to_owned(),
                completion: Some(vec![".".to_owned()]),
                ..ServerFeatures::default()
            },
        )
        .unwrap_or_else(|err| panic!("{err}"));
    case.editor.set_completion_settings(CompletionSettings {
        syntax: true,
        ..CompletionSettings::default()
    });
    let case = at(case, 14);
    let mut case = menu(
        case,
        vec![
            method("insert(…)", "fn(&mut self, usize, T)", None),
            method(
                "iter().map(…)",
                "fn(self, F) -> Map<Self, F>",
                Some("(as Iterator)"),
            ),
            CompletionItem {
                deprecated: true,
                ..method("is_empty()", "fn(&self) -> bool", None)
            },
            method(
                "get_or_insert_with(…)",
                "fn(&mut self, Key, Vec<Entry<'static, Value>>, HashMap<String, usize>) -> &mut Value",
                None,
            ),
            item("if", 14, None),
        ],
    );
    let layer = case.layer(LAYER);
    assert!(
        layer.contains("\"md get_or_insert_with(&mut self, Key, Vec<En…) -> &mut Value\""),
        "{layer}"
    );
    assert_snapshot!(layer);
}

#[test]
fn completion_kinds_show_as_icons_in_one_cell() {
    let case = at(served("fn a() {\n    it\n}\n", (500.0, 300.0)), 15).icons();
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
    let case = served(nested, (500.0, 400.0)).code_blocks().parsed();
    let case = at(case, 80);
    let mut case = hover(case, "```rust\nfn h()\n```");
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

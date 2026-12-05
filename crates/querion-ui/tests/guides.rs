#![allow(dead_code)]
mod common;

use std::time::Instant;

use common::{Case, png};
use querion_editor::Invocation;
use querion_render::Shape;

/// The outline's tree guides at scale 2, the picker's lines alone over
/// the background, against `tests/png/guides_2.png`.
#[test]
fn tree_guides_at_scale_2_match_their_reference() {
    let code = "{\n  \"outer\": {\n    \"Point\": {\n      \"x\": 1,\n      \"y\": 2\n    },\n    \"length\": []\n  },\n  \"main\": {}\n}\n";
    let mut case = Case::sized(code, Some("/w/a.json"), (400.0, 240.0))
        .scaled(2.0)
        .parsed()
        .with_picker();
    case.editor
        .run("symbol_picker", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    case.symbols();
    case.editor.set_picker_preview(false);
    case.resize();
    let scene = case.scene(true);
    let shapes: Vec<Shape> = scene.layers[3]
        .shapes
        .iter()
        .copied()
        .filter(|shape| matches!(shape, Shape::Segment { .. } | Shape::Curve { .. }))
        .collect();
    assert!(
        shapes
            .iter()
            .any(|shape| matches!(shape, Shape::Curve { .. }))
    );
    png::assert_shapes_match("guides_2", shapes, (120.0, 160.0), 2.0);
}

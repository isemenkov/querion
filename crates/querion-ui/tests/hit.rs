#[allow(dead_code)]
mod common;

use std::time::Instant;

use common::Case;
use querion_config::Color;
use querion_core::Selection;
use querion_core::grapheme::next_grapheme_boundary;
use querion_editor::{
    Affinity, Axis, Block, BlockSource, Inlay, InlayContent, InlaySource, Invocation, Mode, Role,
    VirtualRow,
};
use querion_render::Rect;
use querion_ui::{Bar, HBar, Hit, Side};

fn middle(rect: Rect) -> f32 {
    rect.y + rect.height / 2.0
}

/// The primary cursor's block after a frame with it at `pos`.
fn block_at(case: &mut Case, pos: usize) -> Rect {
    let view = case.editor.focused();
    let text = case.editor.focused_document().text().slice(..);
    let end = next_grapheme_boundary(text, pos);
    case.editor
        .set_selection(view, Selection::single(pos, end))
        .unwrap_or_else(|err| panic!("{err}"));
    case.scene(true);
    case.editor.set_mode(Mode::Normal);
    let caret = case.caret().unwrap_or_else(|| panic!("no caret at {pos}"));
    let parts: Vec<f32> = caret
        .split(' ')
        .map(|part| part.parse().unwrap_or_else(|err| panic!("{err}")))
        .collect();
    Rect::new(parts[0], parts[1], parts[2], parts[3])
}

#[test]
fn no_frame_hits_nothing() {
    let case = Case::new("text", None);
    assert_eq!(case.hit((50.0, 10.0)), Hit::None);
}

#[test]
fn every_grapheme_is_hit_at_its_left_and_right_half() {
    let line = "ab 中文 e\u{301}x a->b\tz != y";
    let mut case = Case::new(&format!("{line}\nnext\n"), None);
    let view = case.editor.focused();
    let text = case.editor.focused_document().text().clone();
    let end = line.chars().count();
    let mut pos = 0;
    while pos < end {
        let next = next_grapheme_boundary(text.slice(..), pos);
        let block = block_at(&mut case, pos);
        let left = (block.x + block.width * 0.25, middle(block));
        let right = (block.x + block.width * 0.75, middle(block));
        assert_eq!(case.hit(left), Hit::Text { view, pos }, "left of {pos}");
        assert_eq!(
            case.hit(right),
            Hit::Text { view, pos: next },
            "right of {pos}"
        );
        pos = next;
    }
}

#[test]
fn past_the_text_hits_line_and_text_ends() {
    let mut case = Case::new("one\ntwo three\nlast", None);
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    let row = |n: f32| area.y + 4.0 + 20.0 * n + 10.0;
    let right = area.x + area.width - 20.0;
    assert_eq!(case.hit((right, row(0.0))), Hit::Text { view, pos: 3 });
    assert_eq!(case.hit((right, row(1.0))), Hit::Text { view, pos: 13 });
    assert_eq!(case.hit((right, row(2.0))), Hit::Text { view, pos: 18 });
    assert_eq!(
        case.hit((area.x + 1.0, row(5.0))),
        Hit::Text { view, pos: 18 }
    );
    assert_eq!(
        case.hit((area.x + 1.0, area.y + 1.0)),
        Hit::Text { view, pos: 0 }
    );
    assert_eq!(
        case.hit((area.x - 0.5, row(1.0))),
        Hit::Gutter { view, line: 1 }
    );
    assert_eq!(case.hit((1.0, row(6.0))), Hit::Gutter { view, line: 2 });
    let status = area.y + area.height + 2.0;
    assert_eq!(case.hit((area.x + 30.0, status)), Hit::Status { view });
    assert_eq!(case.hit((10.0, 190.0)), Hit::Minibuffer);
    assert_eq!(case.hit((500.0, 50.0)), Hit::None);
}

#[test]
fn the_lower_half_of_a_tall_line_hits_that_line() {
    let mut case = Case::new("one\ntwo\nlast", None).line_height(28.0);
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    let top = |n: f32| area.y + 4.0 + 28.0 * n;
    let x = area.x + 1.0;
    assert_eq!(case.hit((x, top(0.0) + 20.0)), Hit::Text { view, pos: 0 });
    assert_eq!(case.hit((x, top(0.0) + 27.5)), Hit::Text { view, pos: 0 });
    assert_eq!(case.hit((x, top(1.0) + 0.5)), Hit::Text { view, pos: 4 });
    assert_eq!(case.hit((x, top(1.0) + 27.5)), Hit::Text { view, pos: 4 });
    assert_eq!(case.hit((x, top(2.0) + 14.0)), Hit::Text { view, pos: 8 });
    assert_eq!(
        case.hit((area.x - 0.5, top(1.0) + 24.0)),
        Hit::Gutter { view, line: 1 }
    );
}

#[test]
fn each_part_of_the_gutter_is_gutter() {
    let hunk = querion_editor::Hunk {
        base: 0..0,
        current: 1..2,
        kind: querion_editor::HunkKind::Added,
        stage: querion_editor::Stage::Unstaged,
        words: None,
    };
    let mut case = Case::new("one\ntwo\nthree", None).hunks(vec![hunk]);
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    let row = area.y + 4.0 + 20.0 + 10.0;
    let cell = (area.x - 12.0) / 7.0;
    let parts = [
        4.0,
        8.0 + cell * 0.5,
        8.0 + cell * 1.5,
        8.0 + cell * 3.5,
        8.0 + cell * 5.5,
        8.0 + cell * 6.0 + 2.0,
        8.0 + cell * 6.5 + 4.0,
        area.x - 0.5,
    ];
    for x in parts {
        assert_eq!(case.hit((x, row)), Hit::Gutter { view, line: 1 }, "{x}");
    }
    assert_eq!(case.hit((area.x + 1.0, row)), Hit::Text { view, pos: 4 });
}

#[test]
fn a_scrolled_view_hits_from_its_top_line() {
    let text: String = (0..100).fold(String::new(), |text, n| text + &format!("{n}\n"));
    let mut case = Case::new(&text, None);
    let view = case.editor.focused();
    let at = case.editor.focused_document().text().line_to_char(50);
    case = case.select(Selection::single(at, at + 1));
    case.scene(true);
    let top = case.editor.focused_view().top();
    assert!(top > 0);
    let area = case.text_area(view);
    let line = case.editor.focused_document().text().line_to_char(top + 1);
    assert_eq!(
        case.hit((area.x + 1.0, area.y + 4.0 + 25.0)),
        Hit::Text { view, pos: line }
    );
}

#[test]
fn the_scrollbar_has_a_thumb_and_a_track() {
    let text = "x\n".repeat(100);
    let mut case = Case::new(&text, None);
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    let x = area.x + area.width - 4.0;
    assert_eq!(
        case.hit((x, area.y + 3.0)),
        Hit::Scrollbar {
            view,
            part: Bar::Thumb { grab: 3.0 }
        }
    );
    let Hit::Scrollbar {
        part: Bar::Track { top, grab },
        ..
    } = case.hit((x, area.y + area.height - 1.0))
    else {
        panic!("no track");
    };
    let rows = case.editor.focused_view().height();
    assert_eq!(top, 101 - rows);
    assert!(grab > 0.0);
    assert_eq!(case.scrollbar_top(view, area.y + 3.0, 3.0), Some(0));
    assert_eq!(case.scrollbar_top(view, area.y - 50.0, 3.0), Some(0));
    assert_eq!(
        case.scrollbar_top(view, area.y + 500.0, 3.0),
        Some(101 - rows)
    );
    assert_eq!(
        case.hit((x - 10.0, area.y + 3.0)),
        Hit::Text { view, pos: 1 }
    );
}

#[test]
fn a_short_text_has_no_scrollbar() {
    let mut case = Case::new("one\ntwo", None);
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    assert_eq!(
        case.hit((area.x + area.width - 4.0, area.y + 10.0)),
        Hit::Text { view, pos: 3 }
    );
    assert_eq!(case.scrollbar_top(view, 50.0, 0.0), None);
}

#[test]
fn split_panes_hit_their_own_view_and_the_separator_nothing() {
    let mut case = Case::new("left\n", None);
    let first = case.editor.focused();
    let second = case
        .editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    case.resize();
    case.scene(true);
    let a = case.text_area(first);
    let b = case.text_area(second);
    assert!(b.x > a.x + a.width);
    assert_eq!(
        case.hit((b.x + 1.0, b.y + 10.0)),
        Hit::Text {
            view: second,
            pos: 0
        }
    );
    assert_eq!(
        case.hit((a.x + 1.0, a.y + 10.0)),
        Hit::Text {
            view: first,
            pos: 0
        }
    );
    assert_eq!(case.hit((a.x + a.width + 0.5, a.y + 10.0)), Hit::None);
    assert_eq!(case.text_at(first, (b.x + 50.0, -40.0)), Some(4));
    assert_eq!(case.text_at(second, (0.0, 500.0)), Some(5));
}

#[test]
fn a_hit_after_an_edit_or_scroll_waits_for_the_next_frame() {
    let mut case = Case::new(&"line\n".repeat(50), None);
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    let point = (area.x + 1.0, area.y + 10.0);
    assert_eq!(case.hit(point), Hit::Text { view, pos: 0 });
    assert_eq!(case.editor.scroll_view(view, 2), Ok(true));
    assert_eq!(case.hit(point), Hit::None);
    assert_eq!(case.text_at(view, point), None);
    case.scene(true);
    assert_eq!(case.hit(point), Hit::Text { view, pos: 10 });
    case.editor.set_mode(Mode::Insert);
    case.editor
        .insert_text("x", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(case.hit(point), Hit::None);
}

#[test]
fn tabs_are_hit_and_hidden_ones_behind_their_edge() {
    let mut case = Case::new("a", Some("/w/first.txt"));
    let first = case.editor.focused_view().document();
    let second = case
        .editor
        .open_document(querion_core::Rope::new(), Some("/w/second.txt".into()));
    case.resize();
    case.scene(true);
    assert_eq!(case.hit((5.0, 5.0)), Hit::Tab { document: first });
    assert_eq!(case.hit((150.0, 5.0)), Hit::Tab { document: second });
    assert_eq!(case.hit((390.0, 5.0)), Hit::None);
    let mut many = Case::new("a", Some("/w/a_long_file_name_00.txt"));
    let documents: Vec<_> = (1..8)
        .map(|n| {
            many.editor.open_document(
                querion_core::Rope::new(),
                Some(format!("/w/a_long_file_name_{n:02}.txt").into()),
            )
        })
        .collect();
    many.editor
        .show_document(documents[6])
        .unwrap_or_else(|err| panic!("{err}"));
    many.resize();
    many.scene(true);
    let Hit::TabEdge { side, document } = many.hit((3.0, 5.0)) else {
        panic!("no edge");
    };
    assert_eq!(side, Side::Left);
    assert!(documents.contains(&document));
    assert_eq!(
        many.hit((100.0, 5.0)),
        Hit::Tab {
            document: documents[6]
        }
    );
}

#[test]
fn the_picker_takes_the_pointer_over_its_box_only() {
    let mut case = Case::new("one\ntwo\n", None).with_picker();
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    assert_eq!(case.hit((200.0, 90.0)), Hit::Text { view, pos: 8 });
    case.editor
        .run("buffer_picker", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    case.scene(true);
    assert!(matches!(case.hit((200.0, 90.0)), Hit::Picker { .. }));
    assert_eq!(
        case.hit((area.x + 1.0, area.y + 10.0)),
        Hit::Text { view, pos: 0 }
    );
}

fn dashboard_case() -> Case {
    let mut case = Case::dashboard((400.0, 300.0), &["/srv/a", "/srv/b"]);
    case.scene(true);
    case
}

/// The y of the middle of the dashboard text line `n`, the version
/// line being 0, from where the frame drew the version.
fn dashboard_line(case: &mut Case, n: u8) -> f32 {
    let scene = case.scene(true);
    let version = scene.layers[2].text[0].origin.1;
    version + 20.0 * f32::from(n) + 10.0
}

#[test]
fn dashboard_rows_take_the_pointer() {
    let mut case = dashboard_case();
    let first = dashboard_line(&mut case, 2);
    assert_eq!(case.hit((200.0, first)), Hit::Dashboard { row: Some(0) });
    let quit = dashboard_line(&mut case, 7);
    assert_eq!(case.hit((200.0, quit)), Hit::Dashboard { row: Some(5) });
    let project = dashboard_line(&mut case, 10);
    assert_eq!(case.hit((200.0, project)), Hit::Dashboard { row: Some(6) });
}

#[test]
fn dashboard_space_between_rows_hits_no_row() {
    let mut case = dashboard_case();
    for n in [0, 1, 8, 9, 12] {
        let y = dashboard_line(&mut case, n);
        assert_eq!(
            case.hit((200.0, y)),
            Hit::Dashboard { row: None },
            "line {n}"
        );
    }
    let first = dashboard_line(&mut case, 2);
    assert_eq!(case.hit((2.0, first)), Hit::Dashboard { row: None });
    assert_eq!(case.hit((200.0, 290.0)), Hit::Minibuffer);
}

#[test]
fn dashboard_rows_under_the_project_line_take_the_pointer_one_line_lower() {
    let mut case = Case::dashboard((400.0, 300.0), &["/srv/a", "/srv/b"]).project(
        "/w/querion",
        Some(querion_editor::GitHead::Branch("main".to_owned())),
    );
    case.scene(true);
    for (n, row) in [
        (1, None),
        (2, None),
        (3, Some(0)),
        (8, Some(5)),
        (11, Some(6)),
    ] {
        let y = dashboard_line(&mut case, n);
        assert_eq!(case.hit((200.0, y)), Hit::Dashboard { row }, "line {n}");
    }
}

#[test]
fn a_picker_over_the_dashboard_takes_the_pointer() {
    let case = dashboard_case().keys("f");
    let mut case = case;
    case.scene(true);
    assert!(matches!(case.hit((200.0, 140.0)), Hit::Picker { .. }));
}

#[test]
fn no_dashboard_hits_the_panes() {
    let mut case = dashboard_case().keys("esc");
    case.scene(true);
    assert!(matches!(case.hit((200.0, 50.0)), Hit::Text { .. }));
}

#[test]
fn dock_rows_tabs_and_the_edge_band_are_hit_before_the_text() {
    use querion_editor::{DockSide, PanelKind, PanelSettings};
    let mut case = Case::sized("one\ntwo\n", Some("a.rs"), (640.0, 240.0));
    case.editor.set_panel_settings(PanelSettings {
        problems: DockSide::Left,
        database: DockSide::Bottom,
        locations: DockSide::Left,
        ..PanelSettings::default()
    });
    let mut case = case.with_docks().keys("space [");
    case.scene(true);
    let problems = case
        .editor
        .panel_of(PanelKind::Problems)
        .map_or_else(|| panic!("no panel"), querion_editor::Panel::id);
    let left = case.editor.docks().get(DockSide::Left);
    let (_, columns) = left.drawn().unwrap_or_else(|| panic!("not drawn"));
    assert_eq!(columns, 32);
    assert_eq!(
        case.hit((5.0, 5.0)),
        Hit::PanelTab {
            side: DockSide::Left,
            panel: problems
        }
    );
    assert_eq!(
        case.hit((20.0, 35.0)),
        Hit::Panel {
            side: DockSide::Left,
            row: 0
        }
    );
    assert_eq!(case.hit((20.0, 200.0)), Hit::None);
    let edges: Vec<f32> = (0..2000_u16)
        .map(|n| f32::from(n) / 4.0)
        .filter(|&x| {
            case.hit((x, 40.0))
                == Hit::DockEdge {
                    side: DockSide::Left,
                }
        })
        .collect();
    let (first, last) = (edges[0], edges[edges.len() - 1]);
    assert!((last - first - 5.75).abs() < 0.01, "{first} {last}");
    assert!(matches!(case.hit((last + 0.25, 40.0)), Hit::Gutter { .. }));
    assert!(matches!(
        case.hit((first - 0.25, 40.0)),
        Hit::Panel { .. } | Hit::None
    ));
}

fn with_blocks(text: &str, blocks: &[(usize, usize)]) -> Case {
    let blocks = blocks
        .iter()
        .map(|&(line, n)| Block {
            line,
            rows: vec![VirtualRow::default(); n],
        })
        .collect();
    let mut case = Case::new(text, None).blocks(blocks);
    case.scene(true);
    case
}

#[test]
fn virtual_rows_hit_as_their_block_and_drag_to_its_line_start() {
    let case = with_blocks("one\ntwo\nthree", &[(1, 2), (3, 1)]);
    let view = case.editor.focused();
    let area = case.text_area(view);
    let row = |n: f32| area.y + 4.0 + 20.0 * n + 10.0;
    let x = area.x + 1.0;
    assert_eq!(case.hit((x, row(0.0))), Hit::Text { view, pos: 0 });
    for (n, index) in [(1.0, 0), (2.0, 1)] {
        assert_eq!(
            case.hit((x, row(n))),
            Hit::Virtual {
                view,
                line: 1,
                index
            }
        );
        assert_eq!(case.text_at(view, (x + 50.0, row(n))), Some(4));
    }
    assert_eq!(case.hit((x, row(3.0))), Hit::Text { view, pos: 4 });
    assert_eq!(case.hit((x, row(4.0))), Hit::Text { view, pos: 8 });
    assert_eq!(
        case.hit((x, row(5.0))),
        Hit::Virtual {
            view,
            line: 3,
            index: 0
        }
    );
    assert_eq!(case.text_at(view, (x, row(5.0))), Some(13));
    assert_eq!(case.hit((x, row(6.0))), Hit::Text { view, pos: 13 });
    assert_eq!(
        case.hit((5.0, row(2.0))),
        Hit::Virtual {
            view,
            line: 1,
            index: 1
        }
    );
    assert_eq!(case.hit((5.0, row(3.0))), Hit::Gutter { view, line: 1 });
}

#[test]
fn new_blocks_make_the_drawn_pane_stale() {
    let mut case = with_blocks("one\ntwo", &[(1, 1)]);
    let view = case.editor.focused();
    let area = case.text_area(view);
    let point = (area.x + 1.0, area.y + 14.0);
    assert_eq!(case.hit(point), Hit::Text { view, pos: 0 });
    assert_eq!(
        case.editor.set_blocks(view, BlockSource::Test, Vec::new()),
        Ok(())
    );
    assert_eq!(case.hit(point), Hit::None);
}

fn long_line_at_end() -> (Case, querion_editor::ViewId) {
    let line = "abcdefghij".repeat(20);
    let mut case = Case::new(&format!("{line}\nshort"), None);
    let end = line.len() - 1;
    case = case.select(Selection::single(end, end + 1));
    case.scene(true);
    let view = case.editor.focused();
    (case, view)
}

#[test]
fn a_cursor_past_the_right_edge_scrolls_the_view_sideways() {
    let (mut case, view) = long_line_at_end();
    let left = case.editor.focused_view().left();
    assert!(left > 0.0);
    let area = case.text_area(view);
    let block = block_at(&mut case, 199);
    let cell = block.width;
    assert!(block.x + block.width <= area.x + area.width - 3.0 * cell + 0.01);
    assert!(block.x >= area.x);
    assert_eq!(
        case.hit((block.x + 1.0, middle(block))),
        Hit::Text { view, pos: 199 }
    );
    assert_ne!(
        case.hit((area.x + 1.0, middle(block))),
        Hit::Text { view, pos: 0 }
    );
    let moved = case.editor.set_selection(view, Selection::single(0, 1));
    assert_eq!(moved, Ok(()));
    case.scene(true);
    assert_eq!(case.editor.focused_view().left(), 0.0);
}

#[test]
fn a_long_line_shows_a_horizontal_scrollbar_that_scrolls() {
    let (case, view) = long_line_at_end();
    let area = case.text_area(view);
    let left = case.editor.focused_view().left();
    let y = area.y + area.height - 4.0;
    let Hit::HScrollbar {
        part: HBar::Thumb { grab },
        ..
    } = case.hit((area.x + area.width - 20.0, y))
    else {
        panic!("no thumb at the right");
    };
    assert!(grab > 0.0);
    let Hit::HScrollbar {
        part: HBar::Track { left: to, .. },
        ..
    } = case.hit((area.x + 2.0, y))
    else {
        panic!("no track at the left");
    };
    assert_eq!(to, 0.0);
    assert_eq!(case.scrollbar_left(view, area.x - 50.0, 0.0), Some(0.0));
    let most = case.scrollbar_left(view, area.x + area.width, 0.0);
    assert!(most.is_some_and(|most| (most - left).abs() < 0.5));
}

#[test]
fn lines_that_fit_show_no_horizontal_scrollbar() {
    let mut case = Case::new("one\ntwo", None);
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    assert!(matches!(
        case.hit((area.x + 20.0, area.y + area.height - 4.0)),
        Hit::Text { .. }
    ));
    assert_eq!(case.scrollbar_left(view, 50.0, 0.0), None);
}

fn wrapped_line() -> (Case, querion_editor::ViewId, usize) {
    let line = "abcdefghi ".repeat(12);
    let len = line.len();
    let mut case = Case::new(&format!("{line}\nshort\n"), None).wrapped();
    case.scene(true);
    let view = case.editor.focused();
    (case, view, len)
}

#[test]
fn a_wrapped_line_keeps_every_cursor_inside_the_text_area() {
    let (mut case, view, len) = wrapped_line();
    let area = case.text_area(view);
    let mut ys = Vec::new();
    for pos in (0..len).step_by(7) {
        let block = block_at(&mut case, pos);
        assert!(block.x >= area.x - 0.01, "{pos} at {block:?} in {area:?}");
        assert!(
            block.x + block.width <= area.x + area.width + 0.01,
            "{pos} at {block:?}"
        );
        assert_eq!(
            case.hit((block.x + 1.0, middle(block))),
            Hit::Text { view, pos },
            "{pos}"
        );
        ys.push(block.y);
    }
    ys.dedup();
    assert!(ys.len() >= 3, "{ys:?}");
    assert!(case.editor.focused_view().left().abs() < f32::EPSILON);
}

#[test]
fn right_of_a_wrapped_row_hits_its_last_grapheme() {
    let (mut case, view, _) = wrapped_line();
    let area = case.text_area(view);
    let first = block_at(&mut case, 0);
    let Hit::Text { pos, .. } = case.hit((area.x + area.width - 1.0, middle(first))) else {
        panic!("no text right of the first row");
    };
    let second = block_at(&mut case, pos + 1);
    assert!(second.y > first.y, "{pos}");
    let back = block_at(&mut case, pos);
    assert!((back.y - first.y).abs() < 0.01, "{pos}");
}

#[test]
fn the_gutter_beside_a_continuation_row_hits_its_line() {
    let (mut case, view, _) = wrapped_line();
    let first = block_at(&mut case, 0);
    let gutter = case.text_area(view).x - 10.0;
    let y = middle(first) + first.height;
    assert_eq!(case.hit((gutter, y)), Hit::Gutter { view, line: 0 });
}

#[test]
fn a_wrapping_view_shows_no_horizontal_scrollbar() {
    let (mut case, view, _) = wrapped_line();
    case.scene(true);
    let area = case.text_area(view);
    assert!(matches!(
        case.hit((area.x + 20.0, area.y + area.height - 4.0)),
        Hit::Text { .. } | Hit::None
    ));
    assert_eq!(case.scrollbar_left(view, 50.0, 0.0), None);
}

const NESTED: &str = "fn f(x: u8) {\n    if x > 1 {\n        g(|y| {\n            y\n        });\n    } else {\n        h();\n    }\n}\n";

fn padded() -> Case {
    Case::sized(NESTED, Some("main.rs"), (400.0, 300.0))
        .code_blocks()
        .parsed()
}

#[test]
fn rows_with_gaps_hit_their_own_line_and_a_gap_the_row_below() {
    let mut case = padded();
    let view = case.editor.focused();
    let text = case.editor.focused_document().text().clone();
    for line in 0..9 {
        let pos = text.line_to_char(line);
        let block = block_at(&mut case, pos);
        let point = (block.x + 1.0, middle(block));
        assert_eq!(case.hit(point), Hit::Text { view, pos }, "line {line}");
    }
    let above = block_at(&mut case, text.line_to_char(4));
    let below = block_at(&mut case, text.line_to_char(5));
    assert!(
        below.y > above.y + above.height,
        "a gap between lines 5 and 6"
    );
    let gap = (below.x + 1.0, above.y + above.height + 1.0);
    assert_eq!(case.text_at(view, gap), Some(text.line_to_char(5)));
}

#[test]
fn a_drag_across_a_gap_selects_both_sides() {
    let mut case = padded();
    let view = case.editor.focused();
    let text = case.editor.focused_document().text().clone();
    let first = block_at(&mut case, text.line_to_char(3));
    let last = block_at(&mut case, text.line_to_char(6));
    let from = case.text_at(view, (first.x + 1.0, middle(first)));
    let to = case.text_at(view, (last.x + 1.0, middle(last)));
    assert_eq!(from, Some(text.line_to_char(3)));
    assert_eq!(to, Some(text.line_to_char(6)));
}

#[test]
fn clicks_on_an_inlay_go_to_its_char() {
    let hint = Inlay {
        pos: 7,
        affinity: Affinity::Before,
        content: InlayContent::Text {
            text: ": fn".to_owned(),
            role: Role::Text,
        },
    };
    let swatch = Inlay {
        pos: 16,
        affinity: Affinity::After,
        content: InlayContent::Swatch {
            color: Color::rgb(0xff, 0, 0),
        },
    };
    let mut case = Case::new("fn main() {\n    body();\n}\n", None).inlays(vec![hint, swatch]);
    case.scene(true);
    let view = case.editor.focused();
    let area = case.text_area(view);
    let cell = 8.4;
    let at = |cells: f32, row: f32| (area.x + cells * cell, area.y + 4.0 + 20.0 * row + 10.0);
    let hits = |points: &[(f32, f32)]| -> Vec<Hit> {
        points
            .iter()
            .map(|&point| case.hit(at(point.0, point.1)))
            .collect()
    };
    let text = |pos| Hit::Text { view, pos };
    assert_eq!(
        hits(&[
            (6.75, 0.0),
            (7.5, 0.0),
            (10.5, 0.0),
            (11.25, 0.0),
            (11.75, 0.0)
        ]),
        [text(7), text(7), text(7), text(7), text(8)]
    );
    assert_eq!(
        hits(&[
            (3.75, 1.0),
            (4.25, 1.0),
            (4.9, 1.0),
            (5.5, 1.0),
            (30.0, 1.0)
        ]),
        [text(16), text(16), text(16), text(16), text(23)]
    );
    let document = case.editor.focused_view().document();
    assert_eq!(
        case.editor
            .set_inlays(document, InlaySource::Test, Vec::new()),
        Ok(())
    );
    assert_eq!(
        case.hit(at(7.5, 0.0)),
        Hit::None,
        "drawn before the inlays changed"
    );
}

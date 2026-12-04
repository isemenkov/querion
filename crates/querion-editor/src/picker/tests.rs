use std::path::PathBuf;

use proptest::prelude::*;

use super::*;
use crate::layout::Axis;

fn files(labels: &[&str]) -> Items {
    labels
        .iter()
        .map(|label| {
            Item::new(
                [Cell::matched(*label)],
                Target::Path(PathBuf::from("/r").join(label)),
            )
        })
        .collect()
}

fn paths() -> PickerKind {
    PickerKind::Files {
        root: PathBuf::from("/r"),
    }
}

fn picker(labels: &[&str]) -> Picker {
    Picker::new(PickerId(1), paths(), files(labels), false)
}

fn key(picker: &mut Picker, text: &str) -> KeyResult {
    let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
    picker.key(key)
}

fn shown(p: &Picker) -> Vec<String> {
    (0..p.len())
        .filter_map(|n| p.row(n))
        .map(|(item, _)| item.label())
        .collect()
}

fn marked(p: &Picker) -> Vec<String> {
    (0..p.items().len())
        .filter(|&n| p.is_marked(n))
        .filter_map(|n| p.items().get(n))
        .map(Item::label)
        .collect()
}

#[test]
fn steps_wrap_and_pages_stop_at_the_ends() {
    let mut p = Picker::new(
        PickerId(1),
        PickerKind::Commands {
            count: None,
            register: None,
        },
        files(&["a", "b", "c", "d", "e"]),
        false,
    );
    p.set_height(2);
    assert_eq!(p.selected(), Some(0));
    key(&mut p, "up");
    assert_eq!((p.selected(), p.scroll()), (Some(4), 3));
    key(&mut p, "tab");
    assert_eq!((p.selected(), p.scroll()), (Some(0), 0));
    key(&mut p, "pagedown");
    key(&mut p, "pagedown");
    assert_eq!((p.selected(), p.scroll()), (Some(4), 3));
    key(&mut p, "pagedown");
    assert_eq!(p.selected(), Some(4));
    key(&mut p, "pageup");
    assert_eq!((p.selected(), p.scroll()), (Some(2), 2));
    key(&mut p, "S-tab");
    key(&mut p, "C-p");
    key(&mut p, "C-n");
    assert_eq!((p.selected(), p.scroll()), (Some(1), 0));
    p.set_height(1);
    assert_eq!(p.scroll(), 1);
    p.set_height(10);
    assert_eq!(p.scroll(), 0);
    assert_eq!(p.marked_count(), 0);
    let mut empty = picker(&[]);
    key(&mut empty, "down");
    key(&mut empty, "pageup");
    key(&mut empty, "tab");
    assert_eq!(empty.selected(), None);
}

#[test]
fn rankings_are_taken_newest_first_and_keep_the_selection() {
    let mut p = picker(&["ab", "b", "abc"]);
    key(&mut p, "down");
    key(&mut p, "down");
    assert_eq!(p.wanted_ranking(), None);
    p.insert("a");
    p.insert("b");
    assert_eq!(p.wanted_ranking(), Some((2, "ab".to_owned())));
    assert_eq!(p.wanted_ranking(), None);
    assert!(p.is_stale());
    let old = rank(p.items(), "a", p.kind(), RANK_CAP);
    let new = rank(p.items(), "ab", p.kind(), RANK_CAP);
    assert!(!p.take_ranking(3, new.clone()));
    assert!(p.take_ranking(2, new));
    assert!(!p.take_ranking(1, old));
    assert!(!p.is_stale());
    assert_eq!(p.matched(), 2);
    assert_eq!(
        p.row(1).map(|(item, _)| item.label()).as_deref(),
        Some("abc")
    );
    assert_eq!(p.selected(), Some(1));
    key(&mut p, "C-u");
    assert_eq!(p.selected(), Some(2));
    assert_eq!(p.len(), 3);
}

#[test]
fn line_keys_edit_the_query() {
    let mut p = picker(&[]);
    p.insert("ab cd");
    for k in [
        "C-w",
        "left",
        "backspace",
        "home",
        "del",
        "C-e",
        "end",
        "right",
        "C-a",
    ] {
        assert_eq!(key(&mut p, k), KeyResult::Done, "{k}");
    }
    assert_eq!((p.query(), p.cursor()), (" ", 0));
    assert_eq!(key(&mut p, "ret"), KeyResult::Action(ActionId::Accept));
    assert_eq!(
        key(&mut p, "C-v"),
        KeyResult::Action(ActionId::Split(Axis::Vertical))
    );
    assert_eq!(
        key(&mut p, "C-s"),
        KeyResult::Action(ActionId::Split(Axis::Horizontal))
    );
    assert_eq!(key(&mut p, "esc"), KeyResult::Close);
    assert_eq!(key(&mut p, "C-c"), KeyResult::Close);
    assert_eq!(key(&mut p, "A-p"), KeyResult::TogglePreview);
    assert_eq!(key(&mut p, "S-down"), KeyResult::PreviewLines(1));
    assert_eq!(key(&mut p, "S-up"), KeyResult::PreviewLines(-1));
    assert_eq!(key(&mut p, "S-pagedown"), KeyResult::PreviewPages(1));
    assert_eq!(key(&mut p, "S-pageup"), KeyResult::PreviewPages(-1));
    assert_eq!(key(&mut p, "C-up"), KeyResult::History(true));
    assert_eq!(key(&mut p, "C-down"), KeyResult::History(false));
    assert_eq!(key(&mut p, "x"), KeyResult::Other);
    assert_eq!(key(&mut p, "A-x"), KeyResult::Other);
    assert_eq!(key(&mut p, "A-d"), KeyResult::Other);
}

#[test]
fn items_arriving_with_a_query_make_the_ranking_stale() {
    let mut p = Picker::new(PickerId(1), paths(), Items::default(), true);
    assert_eq!(p.append(files(&["a"]).iter().cloned().collect(), false), 0);
    assert_eq!(p.wanted_ranking(), None);
    p.insert("a");
    assert_eq!(p.wanted_ranking(), Some((1, "a".to_owned())));
    assert_eq!(p.append(files(&["b"]).iter().cloned().collect(), true), 1);
    assert!(!p.walking());
    assert_eq!(p.wanted_ranking(), Some((2, "a".to_owned())));
    p.append(Vec::new(), true);
    assert_eq!(p.wanted_ranking(), None);
}

#[test]
fn tab_marks_and_moves_and_marks_stay_through_queries() {
    let mut p = picker(&["a", "b", "c"]);
    key(&mut p, "tab");
    assert_eq!((marked(&p), p.selected()), (vec!["a".to_owned()], Some(1)));
    key(&mut p, "S-tab");
    assert_eq!(
        (marked(&p), p.selected()),
        (vec!["a".to_owned(), "b".to_owned()], Some(0))
    );
    key(&mut p, "tab");
    assert_eq!(marked(&p), ["b"]);
    p.insert("c");
    let ranked = rank(p.items(), "c", p.kind(), RANK_CAP);
    assert!(p.take_ranking(1, ranked));
    key(&mut p, "A-a");
    assert_eq!(marked(&p), ["b", "c"]);
    key(&mut p, "A-a");
    assert_eq!(marked(&p), ["b"]);
    key(&mut p, "C-u");
    key(&mut p, "A-a");
    assert_eq!(p.marked_count(), 3);
    key(&mut p, "A-a");
    assert_eq!(p.marked_count(), 0);
}

#[test]
fn the_front_comes_first_and_the_last_last() {
    let mut p = picker(&["a", "b", "c", "d", "e"]);
    p.add_front(3, 2.0);
    p.add_front(1, 5.0);
    p.add_front(4, 2.0);
    p.set_last(0);
    assert_eq!(shown(&p), ["b", "d", "e", "c", "a"]);
    p.add_front(0, 9.0);
    assert_eq!(shown(&p), ["b", "d", "e", "c", "a"]);
    p.set_last(1);
    assert_eq!(shown(&p), ["d", "e", "a", "c", "b"]);
    for n in 0..5 {
        let item = p.item_of(n).unwrap_or(99);
        assert_eq!(p.order.row(item, 5), Some(n), "{n}");
    }
    assert_eq!(p.item_of(5), None);
    p.set_front(vec![2, 2, 9]);
    assert_eq!(shown(&p)[0], "c");
}

#[test]
fn rebuilt_items_keep_marks_and_selection_by_target() {
    let mut p = picker(&["a", "b", "c", "d"]);
    key(&mut p, "tab");
    key(&mut p, "down");
    key(&mut p, "tab");
    key(&mut p, "tab");
    assert_eq!(p.selected(), Some(0));
    key(&mut p, "down");
    key(&mut p, "down");
    key(&mut p, "down");
    p.replace_items(files(&["d", "a", "x"]));
    assert_eq!(marked(&p), ["d", "a"]);
    assert_eq!(p.selected_item().map(Item::label).as_deref(), Some("d"));
    p.replace_items(files(&["y"]));
    assert_eq!((p.marked_count(), p.selected()), (0, Some(0)));
}

#[test]
fn a_resumed_file_list_is_replaced_by_the_first_chunk() {
    let mut p = Picker::new(PickerId(1), paths(), files(&["a", "b", "c"]), true);
    p.replace_on_next_chunk();
    let c = Target::Path(PathBuf::from("/r/c"));
    let a = Target::Path(PathBuf::from("/r/a"));
    p.restore(
        Some(c),
        vec![a.clone(), Target::Path(PathBuf::from("/r/gone"))],
    );
    assert_eq!(p.selected(), Some(2));
    assert_eq!(marked(&p), ["a"]);
    p.append(files(&["b"]).iter().cloned().collect(), false);
    assert_eq!(shown(&p), ["b"]);
    assert_eq!(p.marked_count(), 0);
    p.append(files(&["c", "a"]).iter().cloned().collect(), true);
    assert_eq!(shown(&p), ["b", "c", "a"]);
    assert_eq!(marked(&p), ["a"]);
    assert_eq!(p.selected(), Some(1));
}

#[test]
fn moving_before_the_item_arrives_keeps_the_move() {
    let mut p = Picker::new(PickerId(1), paths(), Items::default(), true);
    p.restore(Some(Target::Path(PathBuf::from("/r/c"))), Vec::new());
    p.append(files(&["a", "b"]).iter().cloned().collect(), false);
    key(&mut p, "down");
    p.append(files(&["c"]).iter().cloned().collect(), true);
    assert_eq!(p.selected(), Some(1));
}

#[test]
fn history_steps_through_queries_with_the_typed_prefix() {
    let history: VecDeque<String> = ["main", "lib", "mod"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let mut p = picker(&[]);
    p.insert("m");
    p.browse(&history, true);
    assert_eq!(p.query(), "mod");
    p.browse(&history, true);
    assert_eq!(p.query(), "main");
    p.browse(&history, true);
    assert_eq!(p.query(), "main");
    p.browse(&history, false);
    assert_eq!(p.query(), "mod");
    p.browse(&history, false);
    assert_eq!(p.query(), "m");
    p.browse(&history, true);
    key(&mut p, "backspace");
    assert_eq!(p.query(), "mo");
    p.browse(&history, true);
    assert_eq!(p.query(), "mod");
}

#[test]
fn preview_scroll_belongs_to_the_selected_item() {
    let mut p = picker(&["a", "b"]);
    p.set_preview_scroll(4);
    assert_eq!(p.preview_scroll(), 4);
    key(&mut p, "down");
    assert_eq!(p.preview_scroll(), 0);
    key(&mut p, "up");
    assert_eq!(p.preview_scroll(), 4);
}

#[test]
fn clicks_select_and_the_wheel_scrolls() {
    let mut p = picker(&["a", "b", "c", "d", "e"]);
    p.set_height(2);
    p.select(3);
    assert_eq!((p.selected(), p.scroll()), (Some(3), 2));
    p.select(9);
    assert_eq!(p.selected(), Some(3));
    p.scroll_by(-5);
    assert_eq!((p.selected(), p.scroll()), (Some(1), 0));
    p.scroll_by(10);
    assert_eq!((p.selected(), p.scroll()), (Some(3), 3));
}

fn op() -> impl Strategy<Value = u8> {
    0u8..9
}

proptest! {
    #[test]
    fn marks_and_selection_stay_on_items_that_exist(ops in prop::collection::vec(op(), 0..40)) {
        let names = ["a", "ab", "b", "bc", "c"];
        let mut p = picker(&names);
        p.set_height(2);
        let mut kept = names.len();
        for op in ops {
            match op {
                0 => { key(&mut p, "tab"); }
                1 => { key(&mut p, "S-tab"); }
                2 => { key(&mut p, "A-a"); }
                3 => { key(&mut p, "down"); }
                4 => p.insert("b"),
                5 => { key(&mut p, "C-u"); }
                6 => {
                    let query = p.query().to_owned();
                    let ranked = rank(p.items(), &query, p.kind(), RANK_CAP);
                    let generation = p.generation;
                    p.take_ranking(generation, ranked);
                }
                7 => {
                    kept = kept.saturating_sub(1).max(1);
                    p.replace_items(files(&names[..kept]));
                }
                _ => p.replace_items(files(&names)),
            }
            prop_assert!(p.marked.iter().all(|&n| n < p.items().len()));
            prop_assert!(p.selected().is_some() || p.is_empty());
            prop_assert!(p.scroll() <= p.len().saturating_sub(1));
        }
    }
}

fn grep_kind() -> PickerKind {
    PickerKind::Grep {
        root: PathBuf::from("/r"),
        options: GrepOptions::default(),
        frozen: None,
    }
}

#[test]
fn a_live_picker_shows_its_rows_in_order_and_ranks_none() {
    let mut p = Picker::new(PickerId(1), grep_kind(), Items::default(), false);
    p.insert("zz");
    let search = p.search_text("zz");
    assert!(p.walking());
    p.append(files(&["b", "a", "c"]).iter().cloned().collect(), false);
    assert_eq!(shown(&p), ["b", "a", "c"]);
    assert_eq!(p.wanted_ranking(), None);
    key(&mut p, "tab");
    assert_eq!((p.selected(), p.marked_count()), (Some(1), 1));
    key(&mut p, "tab");
    key(&mut p, "tab");
    assert_eq!((p.selected(), p.marked_count()), (Some(0), 3));
    assert_eq!(p.search(), search);
    p.stop_search();
    assert!(!p.walking());
    assert!(p.search() > search);
}

#[test]
fn backspace_at_the_start_drops_the_prefix() {
    let mut p = picker(&["a"]);
    p.set_prefix(Some(Prefix::Grep));
    p.insert("x");
    assert_eq!(key(&mut p, "backspace"), KeyResult::Done);
    assert_eq!(key(&mut p, "backspace"), KeyResult::DropPrefix);
    p.set_prefix(None);
    assert_eq!(key(&mut p, "backspace"), KeyResult::Done);
}

#[test]
fn grep_keys_toggle_options_and_freeze() {
    let mut p = Picker::new(PickerId(1), grep_kind(), Items::default(), false);
    assert_eq!(key(&mut p, "A-r"), KeyResult::Grep(GrepKey::Regex));
    assert_eq!(key(&mut p, "A-c"), KeyResult::Grep(GrepKey::Case));
    assert_eq!(key(&mut p, "A-w"), KeyResult::Grep(GrepKey::Word));
    assert_eq!(key(&mut p, "A-f"), KeyResult::Grep(GrepKey::Freeze));
    p.set_kind(PickerKind::Grep {
        root: PathBuf::from("/r"),
        options: GrepOptions::default(),
        frozen: Some("x".to_owned()),
    });
    assert_eq!(key(&mut p, "A-r"), KeyResult::Other);
    assert_eq!(key(&mut p, "A-f"), KeyResult::Grep(GrepKey::Freeze));
    let mut files = picker(&["a"]);
    assert_eq!(key(&mut files, "A-f"), KeyResult::Other);
}

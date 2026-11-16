use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_config::keymap;
use glyph_core::{Range, Rope};
use glyph_editor::{
    Axis, Block, BlockSource, Editor, FileText, JumpMark, Keymap, Mode, Place, VirtualRow,
};

use crate::common::{file_editor, keys, run, state};

/// An editor on `marked` 10 rows tall in `mode`, with the default keymap.
fn editor(mode: Mode, marked: &str) -> Editor {
    let mut editor = file_editor(mode, marked, "a.txt");
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 10, 80), Ok(()));
    editor
}

fn labels(editor: &Editor) -> Vec<(Range, Option<char>, bool)> {
    editor
        .jump_marks(editor.focused())
        .into_iter()
        .map(
            |JumpMark {
                 range,
                 label,
                 preview,
             }| (range, label, preview),
        )
        .collect()
}

#[test]
fn the_default_keymap_leaves_few_safe_labels() {
    let editor = editor(Mode::Normal, "#[x|]#");
    assert_eq!(editor.safe_labels(), ['r', 'q', 'z']);
}

#[test]
fn a_lone_match_is_jumped_to() {
    let mut editor = editor(Mode::Normal, "#[x|]#yz abc\nfoo");
    keys(&mut editor, "g w a b");
    assert_eq!(state(&editor), "xyz #[a|]#bc\nfoo");
    assert_eq!(labels(&editor), []);
    assert!(editor.pending().is_empty());
}

#[test]
fn the_nearest_is_auto_jumped_to_and_a_label_goes_elsewhere() {
    let mut editor = editor(Mode::Normal, "#[x|]# ab ab ab");
    keys(&mut editor, "g w a b");
    assert_eq!(state(&editor), "x #[a|]#b ab ab");
    assert_eq!(
        labels(&editor),
        [
            (Range::new(2, 4), None, false),
            (Range::new(5, 7), Some('r'), false),
            (Range::new(8, 10), Some('q'), false),
        ]
    );
    keys(&mut editor, "q");
    assert_eq!(state(&editor), "x ab ab #[a|]#b");
    assert_eq!(labels(&editor), []);
}

#[test]
fn a_label_after_an_auto_jump_goes_back_one_jump() {
    let mut editor = editor(Mode::Normal, "#[x|]#\nab\nab\nab");
    keys(&mut editor, "g w a b");
    assert_eq!(state(&editor), "x\n#[a|]#b\nab\nab");
    keys(&mut editor, "q");
    assert_eq!(state(&editor), "x\nab\nab\n#[a|]#b");
    keys(&mut editor, "C-o");
    assert_eq!(state(&editor), "#[x|]#\nab\nab\nab");
}

#[test]
fn a_key_after_an_auto_jump_runs_as_a_command() {
    let mut editor = editor(Mode::Normal, "#[x|]# ab ab ab");
    keys(&mut editor, "g w a b d");
    assert_eq!(state(&editor), "x #[b|]# ab ab");
    assert_eq!(labels(&editor), []);
}

#[test]
fn esc_after_an_auto_jump_only_drops_the_labels() {
    let mut editor = editor(Mode::Normal, "#[x|]# ab ab ab");
    keys(&mut editor, "g w a b esc");
    assert_eq!(state(&editor), "x #[a|]#b ab ab");
    assert_eq!(labels(&editor), []);
}

const FIVE: &str = "#[x|]# ab ab ab ab ab";

#[test]
fn more_targets_than_safe_labels_take_the_full_set() {
    let mut editor = editor(Mode::Normal, FIVE);
    keys(&mut editor, "g w a b");
    assert_eq!(state(&editor), FIVE);
    let shown: Vec<Option<char>> = labels(&editor).into_iter().map(|(_, l, _)| l).collect();
    assert_eq!(
        shown,
        [Some('s'), Some('f'), Some('n'), Some('j'), Some('k')]
    );
    keys(&mut editor, "n");
    assert_eq!(state(&editor), "x ab ab #[a|]#b ab ab");
}

#[test]
fn esc_before_a_jump_keeps_the_selection() {
    for typed in [
        "g w esc",
        "g w a esc",
        "g w a b esc",
        "g w a b C-c",
        "g w a b 1",
    ] {
        let mut editor = editor(Mode::Normal, FIVE);
        keys(&mut editor, typed);
        assert_eq!(state(&editor), FIVE, "{typed}");
        assert_eq!(labels(&editor), [], "{typed}");
        assert!(editor.pending().is_empty(), "{typed}");
    }
}

#[test]
fn space_and_backspace_cycle_the_groups() {
    let mut editor = editor(Mode::Normal, FIVE);
    editor.set_jump_labels(vec!['s', 'f']);
    keys(&mut editor, "g w a b");
    let group: Vec<Option<char>> = labels(&editor).into_iter().map(|(_, l, _)| l).collect();
    assert_eq!(group, [Some('s'), Some('f'), None, None, None]);
    keys(&mut editor, "space");
    let group: Vec<Option<char>> = labels(&editor).into_iter().map(|(_, l, _)| l).collect();
    assert_eq!(group, [None, None, Some('s'), Some('f'), None]);
    keys(&mut editor, "f");
    assert_eq!(state(&editor), "x ab ab ab #[a|]#b ab");

    let mut editor = self::editor(Mode::Normal, FIVE);
    editor.set_jump_labels(vec!['s', 'f']);
    keys(&mut editor, "g w a b backspace s");
    assert_eq!(state(&editor), "x ab ab ab ab #[a|]#b");
}

#[test]
fn the_preview_shows_the_labels_the_pair_gets() {
    let mut editor = editor(Mode::Normal, "#[x|]# ab ac ab ad ab ab ab");
    keys(&mut editor, "g w a");
    let preview = labels(&editor);
    assert!(preview.iter().all(|&(_, _, preview)| preview));
    assert_eq!(preview.len(), 7);
    let ab: Vec<(Range, Option<char>)> = preview
        .iter()
        .filter(|(range, _, _)| {
            editor
                .focused_document()
                .text()
                .slice(range.from()..range.to())
                == "ab"
        })
        .map(|&(range, label, _)| (range, label))
        .collect();
    keys(&mut editor, "b");
    let live: Vec<(Range, Option<char>)> = labels(&editor)
        .into_iter()
        .map(|(range, label, _)| (range, label))
        .collect();
    assert_eq!(live, ab);
    assert_eq!(live.len(), 5);
}

#[test]
fn matching_is_smart_case() {
    let mut editor = editor(Mode::Normal, "#[x|]# ab Ab aB");
    keys(&mut editor, "g w A b");
    assert_eq!(state(&editor), "x ab #[A|]#b aB");
    let mut editor = self::editor(Mode::Normal, "#[x|]# Ab ab");
    keys(&mut editor, "g w a b");
    let found: Vec<Range> = labels(&editor).into_iter().map(|(r, _, _)| r).collect();
    assert_eq!(found, [Range::new(2, 4), Range::new(5, 7)]);
}

#[test]
fn ret_as_the_second_character_matches_a_line_end() {
    let mut editor = editor(Mode::Normal, "#[x|]#c cd\nabc\nc");
    keys(&mut editor, "g w c ret");
    let found: Vec<Range> = labels(&editor).into_iter().map(|(r, _, _)| r).collect();
    assert_eq!(found, [Range::new(8, 9), Range::new(10, 11)]);
    assert_eq!(state(&editor), "xc cd\nab#[c|]#\nc");
}

#[test]
fn the_pair_under_the_cursor_is_no_target() {
    let mut editor = editor(Mode::Normal, "#[a|]#b ab");
    keys(&mut editor, "g w a b");
    assert_eq!(state(&editor), "ab #[a|]#b");
}

#[test]
fn overlapping_pairs_are_skipped() {
    let mut editor = editor(Mode::Normal, "#[x|]# aaa");
    keys(&mut editor, "g w a a");
    assert_eq!(state(&editor), "x #[a|]#aa");
    assert_eq!(labels(&editor), []);
}

#[test]
fn ret_jumps_with_the_last_pair_again() {
    let mut editor = editor(Mode::Normal, "#[x|]#yz abc\nfoo");
    keys(&mut editor, "g w ret");
    assert_eq!(state(&editor), "#[x|]#yz abc\nfoo");
    keys(&mut editor, "g w a b g g g w ret");
    assert_eq!(state(&editor), "xyz #[a|]#bc\nfoo");
}

#[test]
fn only_visible_rows_hold_targets() {
    let text = (0..30)
        .map(|n| format!("l{n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut editor = editor(Mode::Normal, &format!("#[x|]#{text}"));
    keys(&mut editor, "g w l 2");
    assert_eq!(state(&editor).lines().nth(2), Some("#[l|]#2"));
    assert_eq!(labels(&editor), []);
}

#[test]
fn virtual_rows_take_rows_and_hold_no_targets() {
    let mut editor = editor(Mode::Normal, "#[x|]#\nab\nab\nab");
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 3, 80), Ok(()));
    let block = Block {
        line: 2,
        rows: vec![VirtualRow {
            text: "ab".to_owned(),
            ..VirtualRow::default()
        }],
    };
    assert_eq!(
        editor.set_blocks(view, BlockSource::Test, vec![block]),
        Ok(())
    );
    keys(&mut editor, "g w a b");
    assert_eq!(state(&editor), "x\n#[a|]#b\nab\nab");
}

#[test]
fn select_mode_extends_the_primary_and_keeps_the_others() {
    let mut editor = editor(Mode::Normal, "#(x|)# #[y|]# zz ab");
    editor.set_mode(Mode::Select);
    keys(&mut editor, "g w a b");
    assert_eq!(state(&editor), "#(x|)# #[y zz a|]#b");
    assert_eq!(editor.mode(), Mode::Select);
}

#[test]
fn a_target_in_another_view_focuses_it() {
    let mut editor = editor(Mode::Normal, "#[x|]# yz");
    let first = editor.focused();
    let second = editor.split_view(Axis::Vertical);
    assert!(second.is_ok());
    let second = second.unwrap_or(first);
    let doc = editor.open_document(Rope::from_str("one ab"), None);
    assert_eq!(editor.show_document(doc), Ok(()));
    assert_eq!(editor.set_view_size(second, 10, 40), Ok(()));
    let before = editor.view(second).map(|v| v.selection().clone());
    assert_eq!(editor.focus(first), Ok(()));
    keys(&mut editor, "g w a b");
    assert_eq!(editor.focused(), second);
    assert_eq!(state(&editor), "one #[a|]#b");
    keys(&mut editor, "C-o");
    assert_eq!(editor.focused(), second);
    assert_eq!(editor.view(second).map(|v| v.selection().clone()), before);
}

#[test]
fn select_mode_looks_only_in_the_focused_view() {
    let mut editor = editor(Mode::Normal, "#[x|]# yz");
    let first = editor.focused();
    let second = editor.split_view(Axis::Vertical).unwrap_or(first);
    let doc = editor.open_document(Rope::from_str("one ab"), None);
    assert_eq!(editor.show_document(doc), Ok(()));
    assert_eq!(editor.set_view_size(second, 10, 40), Ok(()));
    assert_eq!(editor.focus(first), Ok(()));
    editor.set_mode(Mode::Select);
    keys(&mut editor, "g w a b");
    assert_eq!(editor.focused(), first);
    assert_eq!(state(&editor), "#[x|]# yz");
}

#[test]
fn an_edit_drops_the_labels() {
    let mut editor = editor(Mode::Normal, FIVE);
    keys(&mut editor, "g w a b");
    assert_eq!(labels(&editor).len(), 5);
    run(&mut editor, "delete_selection", 1, Instant::now());
    assert_eq!(labels(&editor), []);
    keys(&mut editor, "s");
    assert_eq!(
        editor.focused_document().text().to_string(),
        " ab ab ab ab ab"
    );
}

#[test]
fn a_document_without_whole_file_features_still_labels() {
    let mut rope = Rope::from_str(&"ab\n".repeat(1 << 18));
    while rope.len_bytes() <= glyph_editor::WHOLE_FILE_LIMIT {
        rope.append(rope.clone());
    }
    let mut editor = editor(Mode::Normal, "#[x|]#");
    editor.open_file(PathBuf::from("/big"), FileText::new(rope), Place::Focused);
    assert!(!editor.focused_document().whole_file_features());
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 3, 80), Ok(()));
    keys(&mut editor, "g w a b");
    assert_eq!(
        editor.focused_view().selection().primary(),
        Range::new(3, 4)
    );
    assert_eq!(labels(&editor).len(), 2);
    keys(&mut editor, "r");
    assert_eq!(
        editor.focused_view().selection().primary(),
        Range::new(6, 7)
    );
}

#[test]
fn user_keymaps_change_the_safe_labels() {
    let mut editor = editor(Mode::Normal, "#[x|]#");
    let user = keymap::parse(
        "[normal]\ns = \"\"\nr = \"normal_mode\"\n",
        Path::new("keymap.toml"),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    assert_eq!(editor.safe_labels(), ['s', 'q', 'z']);
}

#[test]
fn a_click_drops_the_labels() {
    let mut editor = editor(Mode::Normal, "#[x|]# ab ab ab");
    keys(&mut editor, "g w a b");
    assert_eq!(labels(&editor).len(), 3);
    let view = editor.focused();
    assert_eq!(
        editor.click(
            view,
            0,
            glyph_editor::Unit::Grapheme,
            glyph_editor::ClickKind::Replace
        ),
        Ok(true)
    );
    assert_eq!(labels(&editor), []);
    keys(&mut editor, "q");
    assert_eq!(state(&editor), "#[x|]# ab ab ab");
}

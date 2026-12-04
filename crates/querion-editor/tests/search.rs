use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::common::{setup, state};
use querion_config::keymap;
use querion_config::{Key, KeyCode, KeySequence};
use querion_core::{Range, Rope};
use querion_editor::{
    DocumentId, Editor, EditorError, FileText, KeyPress, Keymap, Mode, Place, PromptKind, ReadOnly,
    Request, SearchKind,
};

const N: Mode = Mode::Normal;

fn editor(marked: &str) -> Editor {
    let user = keymap::parse("", Path::new("keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let mut editor = setup(N, marked);
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_primary_selection(false);
    editor
}

fn press(key: Key) -> KeyPress {
    let text = match key.code {
        KeyCode::Char(c) => Some(c.to_string()),
        _ => None,
    };
    KeyPress {
        key,
        fallback: None,
        text,
    }
}

fn try_keys(editor: &mut Editor, keys: &str) -> Result<(), EditorError> {
    let sequence = KeySequence::parse(keys).unwrap_or_else(|err| panic!("{err}"));
    let now = Instant::now();
    for key in sequence.keys() {
        editor.key(&press(*key), now)?;
    }
    Ok(())
}

fn keys(editor: &mut Editor, keys: &str) {
    try_keys(editor, keys).unwrap_or_else(|err| panic!("{keys}: {err}"));
}

/// Types `text` one key per char, as into a prompt.
fn typing(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let key = Key::new(KeyCode::Char(c), querion_config::Modifiers::NONE);
        editor
            .key(&press(key), Instant::now())
            .unwrap_or_else(|err| panic!("{c}: {err}"));
    }
}

/// `prompt` (a key), `pattern` typed, then `ret`.
fn try_search(editor: &mut Editor, prompt: &str, pattern: &str) -> Result<(), EditorError> {
    keys(editor, prompt);
    typing(editor, pattern);
    try_keys(editor, "ret")
}

fn search(editor: &mut Editor, prompt: &str, pattern: &str) {
    try_search(editor, prompt, pattern).unwrap_or_else(|err| panic!("{pattern}: {err}"));
}

fn try_line(editor: &mut Editor, line: &str) -> Result<(), EditorError> {
    keys(editor, ":");
    typing(editor, line);
    try_keys(editor, "ret")
}

fn line(editor: &mut Editor, text: &str) {
    try_line(editor, text).unwrap_or_else(|err| panic!("{text}: {err}"));
}

fn register(editor: &Editor, name: char) -> Option<String> {
    editor
        .registers()
        .get(name)
        .map(|values| values.iter().map(ToString::to_string).collect())
}

fn message(editor: &Editor) -> Option<&str> {
    editor.message()
}

fn kind(editor: &Editor) -> Option<PromptKind> {
    editor.prompt().map(|prompt| prompt.kind().clone())
}

#[test]
fn slash_selects_the_next_match_and_n_repeats_it() {
    let mut e = editor("#[x|]# foo bar foo");
    keys(&mut e, "/");
    assert_eq!(kind(&e), Some(PromptKind::Search(SearchKind::Forward)));
    assert_eq!(
        e.prompt().map(|p| p.label().to_owned()).as_deref(),
        Some("search: ")
    );
    typing(&mut e, "foo");
    keys(&mut e, "ret");
    assert_eq!(e.prompt(), None);
    assert_eq!(state(&e), "x #[foo|]# bar foo");
    assert_eq!(register(&e, '/').as_deref(), Some("foo"));
    assert_eq!(message(&e), None);
    keys(&mut e, "n");
    assert_eq!(state(&e), "x foo bar #[foo|]#");
    keys(&mut e, "n");
    assert_eq!(state(&e), "x #[foo|]# bar foo");
    assert_eq!(message(&e), Some("search wrapped around"));
    keys(&mut e, "N");
    assert_eq!(state(&e), "x foo bar #[foo|]#");
    assert_eq!(message(&e), Some("search wrapped around"));
    keys(&mut e, "N");
    assert_eq!(state(&e), "x #[foo|]# bar foo");
    assert_eq!(message(&e), None);
    keys(&mut e, "3 n");
    assert_eq!(state(&e), "x foo bar #[foo|]#");
    assert_eq!(message(&e), Some("search wrapped around"));
}

#[test]
fn question_mark_searches_backward() {
    let mut e = editor("foo bar foo #[x|]#");
    keys(&mut e, "?");
    assert_eq!(
        e.prompt().map(|p| p.label().to_owned()).as_deref(),
        Some("rsearch: ")
    );
    typing(&mut e, "foo");
    keys(&mut e, "ret");
    assert_eq!(state(&e), "foo bar #[foo|]# x");
    keys(&mut e, "N");
    assert_eq!(state(&e), "#[foo|]# bar foo x");
    keys(&mut e, "n");
    assert_eq!(state(&e), "foo bar #[foo|]# x");
}

#[test]
fn several_ranges_become_the_match_in_normal_mode() {
    let mut e = editor("#[a|]# x #(a|)# x");
    search(&mut e, "/", "x");
    assert_eq!(state(&e), "a #[x|]# a x");
}

#[test]
fn no_match_leaves_the_selection_with_a_message() {
    let mut e = editor("#[a|]#bc");
    search(&mut e, "/", "zz");
    assert_eq!(state(&e), "#[a|]#bc");
    assert_eq!(message(&e), Some("no match for zz"));
    assert_eq!(register(&e, '/').as_deref(), Some("zz"));
    keys(&mut e, "n");
    assert_eq!(message(&e), Some("no match for zz"));
    let mut e = editor("#[a|]#bc");
    assert_eq!(try_keys(&mut e, "n"), Err(EditorError::EmptyRegister('/')));
}

#[test]
fn typing_previews_and_esc_restores() {
    let mut e = editor("#[a|]#bc abc");
    keys(&mut e, "/");
    typing(&mut e, "b");
    assert_eq!(state(&e), "a#[b|]#c abc");
    typing(&mut e, "c");
    assert_eq!(state(&e), "a#[bc|]# abc");
    typing(&mut e, "x");
    assert_eq!(state(&e), "#[a|]#bc abc");
    keys(&mut e, "backspace");
    assert_eq!(state(&e), "a#[bc|]# abc");
    keys(&mut e, "C-u");
    assert_eq!(state(&e), "#[a|]#bc abc");
    typing(&mut e, "abc");
    assert_eq!(state(&e), "abc #[abc|]#");
    keys(&mut e, "esc");
    assert_eq!(e.prompt(), None);
    assert_eq!(state(&e), "#[a|]#bc abc");
    assert_eq!(register(&e, '/'), None);
    keys(&mut e, "/");
    typing(&mut e, "c");
    keys(&mut e, "C-c");
    assert_eq!(state(&e), "#[a|]#bc abc");
    keys(&mut e, "/");
    keys(&mut e, "backspace");
    assert_eq!(e.prompt(), None);
    assert_eq!(state(&e), "#[a|]#bc abc");
}

#[test]
fn the_preview_scrolls_and_esc_scrolls_back() {
    let text: String = (0..100)
        .flat_map(|n| ["line ".to_owned(), n.to_string(), "\n".to_owned()])
        .collect();
    let mut e = editor(&format!("#[l|]#{}", &text[1..]));
    let view = e.focused();
    e.set_view_size(view, 10, 0)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut e, "/");
    typing(&mut e, "line 90");
    assert!(e.focused_view().top() > 80, "{}", e.focused_view().top());
    keys(&mut e, "esc");
    assert_eq!(e.focused_view().top(), 0);
    assert_eq!(e.focused_view().selection().primary(), Range::new(0, 1));
}

#[test]
fn an_invalid_pattern_keeps_the_preview_and_fails_on_ret() {
    let mut e = editor("#[a|]#b(c");
    keys(&mut e, "/");
    typing(&mut e, "b");
    assert_eq!(state(&e), "a#[b|]#(c");
    typing(&mut e, "(");
    assert_eq!(state(&e), "a#[b|]#(c");
    let result = try_keys(&mut e, "ret");
    let Err(EditorError::InvalidPattern(err)) = result else {
        panic!("{result:?}");
    };
    assert_eq!(err.to_string(), "unclosed group");
    assert_eq!(e.prompt(), None);
    assert_eq!(state(&e), "#[a|]#b(c");
    assert_eq!(register(&e, '/'), None);
}

#[test]
fn an_empty_line_searches_for_the_last_pattern() {
    let mut e = editor("#[x|]# ab ab");
    assert_eq!(
        try_search(&mut e, "/", ""),
        Err(EditorError::EmptyRegister('/'))
    );
    search(&mut e, "/", "ab");
    assert_eq!(state(&e), "x #[ab|]# ab");
    search(&mut e, "/", "");
    assert_eq!(state(&e), "x ab #[ab|]#");
    search(&mut e, "?", "");
    assert_eq!(state(&e), "x #[ab|]# ab");
    assert_eq!(e.search_history().collect::<Vec<_>>(), ["ab"]);
}

#[test]
fn patterns_have_their_own_history() {
    let mut e = editor("#[x|]# a b");
    search(&mut e, "/", "a");
    search(&mut e, "?", "b");
    assert_eq!(e.search_history().collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(e.history().count(), 0);
    keys(&mut e, "/");
    keys(&mut e, "up");
    assert_eq!(
        e.prompt().map(|p| p.input().to_owned()).as_deref(),
        Some("b")
    );
    keys(&mut e, "up");
    assert_eq!(
        e.prompt().map(|p| p.input().to_owned()).as_deref(),
        Some("a")
    );
    keys(&mut e, "tab");
    assert_eq!(
        e.prompt().map(|p| p.input().to_owned()).as_deref(),
        Some("a")
    );
    keys(&mut e, "esc");
    keys(&mut e, ":");
    keys(&mut e, "up");
    assert_eq!(
        e.prompt().map(|p| p.input().to_owned()).as_deref(),
        Some("")
    );
}

#[test]
fn star_searches_for_the_selected_words() {
    let mut e = editor("#[foo|]# foobar foo");
    keys(&mut e, "*");
    assert_eq!(register(&e, '/').as_deref(), Some(r"\bfoo\b"));
    assert_eq!(message(&e), Some(r"register / set to \bfoo\b"));
    assert_eq!(state(&e), "#[foo|]# foobar foo");
    keys(&mut e, "n");
    assert_eq!(state(&e), "foo foobar #[foo|]#");
    let mut e = editor("#[foo|]# foobar foo");
    keys(&mut e, "A-*");
    assert_eq!(register(&e, '/').as_deref(), Some("foo"));
    keys(&mut e, "n");
    assert_eq!(state(&e), "foo #[foo|]#bar foo");
    let mut e = editor("f#[oo|]# foo");
    keys(&mut e, "*");
    assert_eq!(register(&e, '/').as_deref(), Some(r"oo\b"));
    let mut e = editor("#[a.b|]# #(a.b|)# #(c+|)#");
    keys(&mut e, "*");
    assert_eq!(register(&e, '/').as_deref(), Some(r"\ba\.b\b|\bc\+"));
}

#[test]
fn c_deletes_and_inserts_as_one_undo_step() {
    let mut e = editor("a#[bc|]#d");
    keys(&mut e, "c");
    assert_eq!(e.mode(), Mode::Insert);
    assert_eq!(state(&e), "a#[|]#d");
    assert_eq!(register(&e, '"').as_deref(), Some("bc"));
    assert_eq!(e.insert_text("xy", Instant::now()), Ok(true));
    keys(&mut e, "esc");
    assert_eq!(e.focused_document().text().to_string(), "axyd");
    keys(&mut e, "u");
    assert_eq!(e.focused_document().text().to_string(), "abcd");
    let mut e = editor("a#[bc|]#d");
    keys(&mut e, "A-c");
    assert_eq!(state(&e), "a#[|]#d");
    assert_eq!(register(&e, '"'), None);
    let mut e = editor("#[ab|]#c#(ab|)#c");
    keys(&mut e, "c");
    assert_eq!(state(&e), "#[|]#c#(|)#c");
    assert_eq!(e.insert_text("x", Instant::now()), Ok(true));
    assert_eq!(e.focused_document().text().to_string(), "xcxc");
    let mut e = editor("ab#[c|]#\nd");
    keys(&mut e, "c");
    assert_eq!(state(&e), "ab#[|]#\nd");
}

#[test]
fn s_then_c_replaces_every_match() {
    let mut e = editor("#[f|]#oo x foo");
    keys(&mut e, "%");
    search(&mut e, "s", "foo");
    assert_eq!(state(&e), "#[foo|]# x #(foo|)#");
    assert_eq!(register(&e, '/').as_deref(), Some("foo"));
    keys(&mut e, "c");
    assert_eq!(e.insert_text("bar", Instant::now()), Ok(true));
    keys(&mut e, "esc");
    assert_eq!(e.focused_document().text().to_string(), "bar x bar");
    keys(&mut e, "u");
    assert_eq!(e.focused_document().text().to_string(), "foo x foo");
}

#[test]
fn n_in_select_mode_adds_the_match() {
    let mut e = editor("#[x|]# foo foo foo");
    search(&mut e, "/", "foo");
    keys(&mut e, "v n");
    assert_eq!(state(&e), "x #(foo|)# #[foo|]# foo");
    keys(&mut e, "n");
    assert_eq!(state(&e), "x #(foo|)# #(foo|)# #[foo|]#");
    assert_eq!(e.mode(), Mode::Select);
}

#[test]
fn s_selects_the_matches_in_each_range() {
    let mut e = editor("#[fo|]#o #(foo|)#");
    search(&mut e, "s", "o");
    assert_eq!(state(&e), "f#[o|]#o f#(o|)##(o|)#");
    let mut e = editor("#(fo|)#o #[foo|]#");
    search(&mut e, "s", "o");
    assert_eq!(state(&e), "f#(o|)#o f#[o|]##(o|)#");
}

#[test]
fn split_keeps_the_parts_between_matches() {
    let mut e = editor("#[,a,,b,|]#");
    search(&mut e, "S", ",");
    assert_eq!(state(&e), ",#[a|]#,,#(b|)#,");
    let mut e = editor("#[a, b|]# #(c|)#");
    search(&mut e, "S", ", ");
    assert_eq!(state(&e), "#[a|]#, #(b|)# #(c|)#");
}

#[test]
fn keep_and_remove_ranges_by_match() {
    let mut e = editor("#[ab|]# #(cd|)# #(ae|)#");
    search(&mut e, "K", "a");
    assert_eq!(state(&e), "#[ab|]# cd #(ae|)#");
    let mut e = editor("#[ab|]# #(cd|)# #(ae|)#");
    search(&mut e, "A-K", "a");
    assert_eq!(state(&e), "ab #[cd|]# ae");
    assert_eq!(register(&e, '/').as_deref(), Some("a"));
}

#[test]
fn no_range_left_keeps_the_selection() {
    for (prompt, pattern) in [("s", "z"), ("K", "z"), ("A-K", "a"), ("S", "a+")] {
        let mut e = editor("#[aa|]# b");
        search(&mut e, prompt, pattern);
        assert_eq!(state(&e), "#[aa|]# b", "{prompt}");
        assert_eq!(
            message(&e).map(str::to_owned),
            Some(format!("no match for {pattern}")),
            "{prompt}"
        );
    }
}

#[test]
fn regex_selections_preview_too() {
    let mut e = editor("#[a b a|]#");
    keys(&mut e, "s");
    typing(&mut e, "a");
    assert_eq!(state(&e), "#[a|]# b #(a|)#");
    keys(&mut e, "esc");
    assert_eq!(state(&e), "#[a b a|]#");
}

#[test]
fn too_much_selected_text_is_refused() {
    let mut e = editor("#[abcd|]#");
    e.set_scan_limit(3);
    assert_eq!(
        try_search(&mut e, "s", "a"),
        Err(EditorError::SelectionTooLarge)
    );
    assert_eq!(state(&e), "#[abcd|]#");
    assert_eq!(
        try_line(&mut e, "s/a/b/"),
        Err(EditorError::SelectionTooLarge)
    );
    e.set_scan_limit(4);
    search(&mut e, "s", "a");
    assert_eq!(state(&e), "#[a|]#bcd");
}

#[test]
fn replace_in_the_selection() {
    let mut e = editor("#[a-a|]# a");
    line(&mut e, "s/a/b/");
    assert_eq!(state(&e), "#[b-b|]# a");
    assert_eq!(message(&e), Some("replaced 2"));
    keys(&mut e, "u");
    assert_eq!(e.focused_document().text().to_string(), "a-a a");
    let mut e = editor("#[a/b x|]#");
    line(&mut e, "s#a/b#c#");
    assert_eq!(state(&e), "#[c x|]#");
    let mut e = editor("#[a/b x|]#");
    line(&mut e, r"replace/a\/b/c\/d");
    assert_eq!(state(&e), "#[c/d x|]#");
    let mut e = editor("#[k1=v1 k2=v2|]#");
    line(&mut e, r"s /(\w+)=(?P<val>\w+)/${val}:$1$$/");
    assert_eq!(state(&e), "#[v1:k1$ v2:k2$|]#");
    let mut e = editor("#[ab|]# ab #(ab|)#");
    line(&mut e, "s/a/xy/");
    assert_eq!(state(&e), "#[xyb|]# ab #(xyb|)#");
    let mut e = editor("#[a|]#b#(a|)#b");
    line(&mut e, "s/a//");
    assert_eq!(state(&e), "#[b|]##(b|)#");
}

#[test]
fn replace_over_the_whole_file() {
    let mut e = editor("#[f|]#oo\nboo");
    keys(&mut e, "%");
    line(&mut e, "s/o/0/");
    assert_eq!(e.focused_document().text().to_string(), "f00\nb00");
    assert_eq!(message(&e), Some("replaced 4"));
    keys(&mut e, "u");
    assert_eq!(e.focused_document().text().to_string(), "foo\nboo");
}

#[test]
fn replace_errors() {
    let mut e = editor("#[ab|]#");
    assert_eq!(try_line(&mut e, "s/a"), Err(EditorError::ReplaceSyntax));
    assert_eq!(try_line(&mut e, "s/a/b/c"), Err(EditorError::ReplaceSyntax));
    assert!(matches!(
        try_line(&mut e, "s/(/x/"),
        Err(EditorError::InvalidPattern(_))
    ));
    assert_eq!(
        try_line(&mut e, "s"),
        Err(EditorError::MissingArgument {
            command: "s".to_owned(),
            what: "pattern"
        })
    );
    line(&mut e, "s/z/x/");
    assert_eq!(message(&e), Some("no match for z"));
    assert_eq!(state(&e), "#[ab|]#");
    assert_eq!(
        try_line(&mut e, "s//x/"),
        Err(EditorError::EmptyRegister('/'))
    );
    search(&mut e, "s", "b");
    keys(&mut e, "%");
    line(&mut e, "s//x/");
    assert_eq!(state(&e), "#[ax|]#");
}

#[test]
fn a_read_only_document_refuses_replace_and_change() {
    let mut e = editor("#[a|]#");
    let file = FileText {
        read_only: Some(ReadOnly::Binary),
        ..FileText::new(Rope::from_str("ab"))
    };
    e.open_file(PathBuf::from("/ro"), file, Place::Focused);
    keys(&mut e, "%");
    assert_eq!(
        try_line(&mut e, "s/a/b/"),
        Err(EditorError::ReadOnly(ReadOnly::Binary))
    );
    assert_eq!(
        try_keys(&mut e, "c"),
        Err(EditorError::ReadOnly(ReadOnly::Binary))
    );
    assert_eq!(e.mode(), Mode::Normal);
    search(&mut e, "s", "b");
    assert_eq!(state(&e), "a#[b|]#");
}

#[test]
fn the_search_register_pastes() {
    let mut e = editor("#[x|]# ab");
    search(&mut e, "/", "ab");
    keys(&mut e, "\" / p");
    assert_eq!(e.focused_document().text().to_string(), "x abab");
}

fn find_alls(editor: &mut Editor) -> Vec<(DocumentId, u64, u64, String)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::FindAll {
                document,
                version,
                generation,
                pattern,
                text,
            } => {
                assert_eq!(
                    text,
                    *editor
                        .document(document)
                        .map_or_else(|err| panic!("{err}"), querion_editor::Document::text)
                );
                Some((document, version, generation, pattern))
            }
            _ => None,
        })
        .collect()
}

fn hits(editor: &Editor) -> Option<(Vec<Range>, bool)> {
    editor
        .search_hits()
        .map(|hits| (hits.overlapping(0, usize::MAX).to_vec(), hits.provisional()))
}

const fn r(from: usize, to: usize) -> Range {
    Range::new(from, to)
}

#[test]
fn hits_are_asked_for_after_a_search_and_answered() {
    let mut e = editor("#[x|]# ab ab");
    assert_eq!(find_alls(&mut e), []);
    search(&mut e, "/", "ab");
    let doc = e.focused_view().document();
    let asked = find_alls(&mut e);
    let [(document, version, generation, pattern)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!((*document, *version, pattern.as_str()), (doc, 0, "ab"));
    assert_eq!(find_alls(&mut e), []);
    assert_eq!(hits(&e), None);
    assert!(e.search_result(doc, 0, *generation, vec![r(2, 4), r(5, 7)], false));
    assert_eq!(hits(&e), Some((vec![r(2, 4), r(5, 7)], false)));
    assert!(!e.search_hits().is_some_and(querion_editor::Hits::capped));
    keys(&mut e, "n");
    assert_eq!(find_alls(&mut e), []);
}

#[test]
fn a_new_pattern_asks_again_and_old_answers_are_dropped() {
    let mut e = editor("#[x|]# ab cd");
    search(&mut e, "/", "ab");
    let doc = e.focused_view().document();
    let first = find_alls(&mut e)[0].2;
    search(&mut e, "/", "cd");
    let asked = find_alls(&mut e);
    assert_eq!(asked.len(), 1);
    let second = asked[0].2;
    assert!(second > first);
    assert!(!e.search_result(doc, 0, first, vec![r(2, 4)], false));
    assert_eq!(hits(&e), None);
    assert!(!e.search_result(doc, 7, second, vec![r(5, 7)], false));
    assert!(e.search_result(doc, 0, second, vec![r(5, 7)], true));
    assert!(e.search_hits().is_some_and(querion_editor::Hits::capped));
}

#[test]
fn edits_map_the_hits_until_the_new_answer() {
    let mut e = editor("#[x|]# ab ab ab");
    search(&mut e, "/", "ab");
    let doc = e.focused_view().document();
    let generation = find_alls(&mut e)[0].2;
    let all = vec![r(2, 4), r(5, 7), r(8, 10)];
    assert!(e.search_result(doc, 0, generation, all, false));
    keys(&mut e, "g g i");
    assert_eq!(e.insert_text("yy", Instant::now()), Ok(true));
    assert_eq!(hits(&e), Some((vec![r(4, 6), r(7, 9), r(10, 12)], true)));
    keys(&mut e, "esc");
    let asked = find_alls(&mut e);
    let [(_, version, newer, _)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert!(!e.search_result(doc, 0, generation, vec![r(2, 4)], false));
    assert!(!e.search_result(doc, *version, generation, vec![r(2, 4)], false));
    assert!(e.search_result(
        doc,
        *version,
        *newer,
        vec![r(4, 6), r(7, 9), r(10, 12)],
        false
    ));
    assert_eq!(hits(&e), Some((vec![r(4, 6), r(7, 9), r(10, 12)], false)));
    e.set_mode(Mode::Insert);
    let view = e.focused();
    let selection = querion_core::Selection::point(8);
    e.set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(e.insert_text("z", Instant::now()), Ok(true));
    assert_eq!(hits(&e), Some((vec![r(4, 6), r(11, 13)], true)));
}

#[test]
fn edits_before_inside_and_after_hits_are_read_mapped() {
    let mut e = editor("#[x|]# ab ab ab");
    search(&mut e, "/", "ab");
    let doc = e.focused_view().document();
    let generation = find_alls(&mut e)[0].2;
    let all = vec![r(2, 4), r(5, 7), r(8, 10)];
    assert!(e.search_result(doc, 0, generation, all.clone(), false));
    e.set_mode(Mode::Insert);
    let view = e.focused();
    for (at, text) in [(0, "q"), (7, "z"), (12, "w")] {
        e.set_selection(view, querion_core::Selection::point(at))
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(e.insert_text(text, Instant::now()), Ok(true));
    }
    assert_eq!(hits(&e), Some((vec![r(3, 5), r(10, 12)], true)));
    let shown = e.search_hits().map(|hits| {
        (
            hits.ranges().to_vec(),
            hits.overlapping(4, 10).to_vec(),
            hits.overlapping(5, 10).to_vec(),
        )
    });
    assert_eq!(shown, Some((all, vec![r(3, 5)], vec![])));
    keys(&mut e, "esc u");
    let back = hits(&e).map(|(ranges, provisional)| (ranges.len(), provisional));
    assert_eq!(back, Some((2, true)));
    let asked = find_alls(&mut e);
    let Some((_, version, newer, _)) = asked.last() else {
        panic!("{asked:?}");
    };
    assert!(!e.search_result(doc, 0, generation, vec![r(2, 4)], false));
    assert!(e.search_result(doc, *version, *newer, vec![r(0, 2)], false));
    assert_eq!(hits(&e), Some((vec![r(0, 2)], false)));
    let fresh = e.search_hits().map(|hits| hits.ranges().to_vec());
    assert_eq!(fresh, Some(vec![r(0, 2)]));
}

#[test]
fn answers_for_a_closed_document_are_dropped() {
    let mut e = editor("#[x|]# ab");
    search(&mut e, "/", "ab");
    let doc = e.focused_view().document();
    let generation = find_alls(&mut e)[0].2;
    let other = e.open_document(Rope::from_str("ab"), None);
    e.show_document(other).unwrap_or_else(|err| panic!("{err}"));
    let asked = find_alls(&mut e);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, other);
    assert!(!e.search_result(doc, 0, generation, vec![r(2, 4)], false));
    assert!(e.document(doc).is_err());
}

#[test]
fn a_focus_change_asks_for_the_other_document() {
    let mut e = editor("#[x|]# ab");
    search(&mut e, "/", "ab");
    let first = e.focused();
    find_alls(&mut e);
    let other = e.open_document(Rope::from_str("ab ab"), None);
    let second = e.open_view(other).unwrap_or_else(|err| panic!("{err}"));
    let asked = find_alls(&mut e);
    assert_eq!(asked.iter().map(|a| a.0).collect::<Vec<_>>(), [other]);
    assert!(e.search_result(other, 0, asked[0].2, vec![r(0, 2), r(3, 5)], false));
    assert_eq!(hits(&e), Some((vec![r(0, 2), r(3, 5)], false)));
    e.focus(first).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(hits(&e), None);
    assert_eq!(find_alls(&mut e).len(), 1);
    e.focus(second).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(hits(&e).map(|(_, provisional)| provisional), Some(true));
}

#[test]
fn esc_in_normal_mode_clears_the_hits_until_the_next_search() {
    let mut e = editor("#[x|]# ab ab");
    search(&mut e, "/", "ab");
    let doc = e.focused_view().document();
    let generation = find_alls(&mut e)[0].2;
    assert!(e.search_result(doc, 0, generation, vec![r(2, 4), r(5, 7)], false));
    keys(&mut e, "v esc");
    assert!(hits(&e).is_some());
    keys(&mut e, "esc");
    assert_eq!(hits(&e), None);
    assert_eq!(find_alls(&mut e), []);
    assert!(!e.search_result(doc, 0, generation, vec![r(2, 4)], false));
    keys(&mut e, "n");
    assert_eq!(find_alls(&mut e).len(), 1);
}

#[test]
fn no_hits_without_whole_file_features() {
    let mut rope = Rope::from_str(&"ab\n".repeat(1 << 18));
    while rope.len_bytes() <= querion_editor::WHOLE_FILE_LIMIT {
        rope.append(rope.clone());
    }
    let mut e = editor("#[x|]#");
    e.open_file(PathBuf::from("/big"), FileText::new(rope), Place::Focused);
    assert!(!e.focused_document().whole_file_features());
    keys(&mut e, "/");
    typing(&mut e, "ab");
    assert_eq!(e.focused_view().selection().primary(), Range::new(0, 1));
    keys(&mut e, "ret");
    assert_eq!(e.focused_view().selection().primary(), Range::new(3, 5));
    assert_eq!(find_alls(&mut e), []);
}

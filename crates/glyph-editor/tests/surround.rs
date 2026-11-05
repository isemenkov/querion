#[allow(dead_code)]
mod common;

use std::path::PathBuf;
use std::time::Instant;

use common::{file_editor, keys, parse, state, try_keys};
use glyph_core::Rope;
use glyph_editor::{
    Editor, EditorError, FileText, Invocation, Mode, Place, PromptKind, ReadOnly, TagAction,
};

const N: Mode = Mode::Normal;
const S: Mode = Mode::Select;
const I: Mode = Mode::Insert;

fn editor(mode: Mode, marked: &str) -> Editor {
    file_editor(mode, marked, "/a/notes.txt")
}

fn check_in(mode: Mode, before: &str, typed: &str, after: &str) -> Editor {
    let mut e = editor(mode, before);
    keys(&mut e, typed);
    assert_eq!(state(&e), after, "{typed} on {before:?}");
    assert_eq!(e.mode(), mode, "{typed} on {before:?}");
    e
}

fn check(before: &str, typed: &str, after: &str) -> Editor {
    check_in(N, before, typed, after)
}

fn undo_all(e: &mut Editor) {
    let view = e.focused();
    while e.undo(view).unwrap_or_else(|err| panic!("{err}")) {}
}

fn revisions(e: &Editor) -> usize {
    e.focused_document().history().revision_count()
}

/// The error `typed` gives on `before`, which it leaves as it was.
fn error(before: &str, typed: &str) -> EditorError {
    let mut e = editor(N, before);
    let Err(err) = try_keys(&mut e, typed) else {
        panic!("{typed} on {before:?} gave no error");
    };
    assert_eq!(state(&e), before, "{typed} changed {before:?}");
    err
}

fn tag_prompt(e: &Editor) -> Option<(PromptKind, String, String)> {
    e.prompt().map(|prompt| {
        (
            prompt.kind().clone(),
            prompt.label().to_owned(),
            prompt.input().to_owned(),
        )
    })
}

fn type_in(e: &mut Editor, text: &str) {
    e.insert_text(text, Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
}

#[test]
fn add_wraps_every_range_in_one_step() {
    let mut e = check("a#[b|]#c #(d|)#", "m s (", "a#[(b)|]#c #((d)|)#");
    assert_eq!(revisions(&e), 2);
    keys(&mut e, "u");
    assert_eq!(state(&e), "a#[b|]#c #(d|)#");
    check("a#[b|]#c", "m s ) m s [", "a#[[(b)]|]#c");
    check("#[|ab]#", "m s \"", "#[|\"ab\"]#");
    check("#[a|]##(b|)#", "m s *", "#[*a*|]##(*b*|)#");
    check("#[x|]#", "m s <", "#[<x>|]#");
}

#[test]
fn add_on_whole_lines_makes_a_block() {
    let mut e = check("#[foo();\n|]#", "m s {", "#[{\n    foo();\n}\n|]#");
    keys(&mut e, "g g j m d {");
    assert_eq!(state(&e), "#[ |]#   foo();\n");
    let mut e = editor(N, "  #[a|]#\n  b\n");
    keys(&mut e, "x x m s {");
    assert_eq!(state(&e), "#[  {\n    a\n    b\n  }\n|]#");
    keys(&mut e, "g g j m d {");
    assert_eq!(state(&e), "#[ |]#   a\n    b\n");
    check("#[a\n|]#b", "m s \"", "#[\"a\"\n|]#b");
}

#[test]
fn delete_and_replace() {
    check("f(#[a|]#, b)", "m d (", "f#[a|]#, b");
    check("\"x #[y|]#\"", "m d \"", "x #[y|]#");
    check("((#[a|]#))", "2 m d (", "(#[a|]#)");
    check("{[#[a|]#]}", "m d m", "{#[a|]#}");
    check("(#[a|]#)", "m r ( [", "[#[a|]#]");
    check("\"#[a|]#\"", "m r \" '", "'#[a|]#'");
    check("[#[a|]#]", "m r m {", "{#[a|]#}");
    check("#[(|]#a)", "m d (", "#[a|]#");
    check("(#[a|]#) b #(c|)#", "m d (", "#[a|]# b #(c|)#");
}

#[test]
fn delete_on_a_block_leaves_no_blank_lines() {
    check(
        "fn f() {\n    {\n        #[a|]#();\n    }\n}\n",
        "m d {",
        "fn f() {\n        #[a|]#();\n}\n",
    );
}

#[test]
fn tags_through_the_prompt() {
    let mut e = editor(N, "#[ab|]#");
    keys(&mut e, "m s t");
    assert_eq!(
        tag_prompt(&e),
        Some((
            PromptKind::SurroundTag(TagAction::Add),
            "tag: ".to_owned(),
            String::new()
        ))
    );
    assert!(e.pending().is_empty());
    type_in(&mut e, "div class=\"x\"");
    keys(&mut e, "up tab ret");
    assert_eq!(state(&e), "#[<div class=\"x\">ab</div>|]#");
    assert!(e.prompt().is_none());

    let mut e = check(
        "<a href=\"u\">#[x|]#</a>",
        "m r t t",
        "<a href=\"u\">#[x|]#</a>",
    );
    assert_eq!(
        tag_prompt(&e).map(|(_, _, input)| input),
        Some("a href=\"u\"".to_owned())
    );
    keys(&mut e, "C-u");
    type_in(&mut e, "span href=\"u\"");
    keys(&mut e, "ret");
    assert_eq!(state(&e), "<span href=\"u\">#[x|]#</span>");

    let mut e = check("(#[x|]#)", "m r ( t", "(#[x|]#)");
    assert_eq!(
        tag_prompt(&e).map(|(_, _, input)| input),
        Some(String::new())
    );
    type_in(&mut e, "p");
    keys(&mut e, "ret");
    assert_eq!(state(&e), "<p>#[x|]#</p>");

    check("<p>#[x|]#</p>", "m r t (", "(#[x|]#)");
    check("<p>\n  #[x|]#\n</p>\n", "m d t", "  #[x|]#\n");
    check("<b><i>#[x|]#</i></b>", "2 m d t", "<i>#[x|]#</i>");
}

#[test]
fn rename_with_different_tags_starts_empty() {
    let mut e = editor(N, "<a>#[x|]#</a><b>#(y|)#</b>");
    keys(&mut e, "m r t t");
    assert_eq!(
        tag_prompt(&e).map(|(_, _, input)| input),
        Some(String::new())
    );
    type_in(&mut e, "i");
    keys(&mut e, "ret");
    assert_eq!(state(&e), "<i>#[x|]#</i><i>#(y|)#</i>");
}

#[test]
fn the_tag_prompt_cancels_and_checks_the_name() {
    for cancel in ["esc", "C-c"] {
        let mut e = editor(N, "#[ab|]#");
        keys(&mut e, "m s t");
        type_in(&mut e, "div");
        keys(&mut e, cancel);
        assert!(e.prompt().is_none());
        assert_eq!(state(&e), "#[ab|]#");
        assert_eq!(revisions(&e), 1);
    }
    for (input, shown) in [("1x", "1x"), ("", ""), ("  ", "")] {
        let mut e = editor(N, "#[ab|]#");
        keys(&mut e, "m s t");
        type_in(&mut e, input);
        assert_eq!(
            try_keys(&mut e, "ret"),
            Err(EditorError::NotATagName(shown.to_owned()))
        );
        assert_eq!(state(&e), "#[ab|]#");
    }
}

#[test]
fn ranges_without_a_pair_stay() {
    check("(#[a|]#) #(b|)#", "m r ( [", "[#[a|]#] #(b|)#");
}

#[test]
fn errors_leave_text_and_selection() {
    let none = |name: &str| EditorError::NoSurround(name.to_owned());
    assert_eq!(error("#[a|]#", "m d ("), none("( pair"));
    assert_eq!(error("#[a|]#", "m d m"), none("brackets"));
    assert_eq!(error("#[a|]#", "m d t"), none("tag"));
    assert_eq!(error("#[a|]#", "m d *"), none("*"));
    assert_eq!(error("#[a|]#", "m r t t"), none("tag"));
    assert_eq!(error("#[a|]#", "m s w"), EditorError::UnknownSurround('w'));
    assert_eq!(error("#[a|]#", "m d 1"), EditorError::UnknownSurround('1'));
    assert_eq!(error("#[a|]#", "m s m"), EditorError::UnknownSurround('m'));
    assert_eq!(
        error("(#[a|]#)", "m r ( m"),
        EditorError::UnknownSurround('m')
    );
    assert_eq!(
        error("(#[a|]#)", "m r w ("),
        EditorError::UnknownSurround('w')
    );
    assert_eq!(
        error("\"#[a|]#\"#(b|)#\"", "m d \""),
        EditorError::SurroundOverlap
    );
}

#[test]
fn select_mode_stays_and_insert_mode_does_nothing() {
    check_in(S, "a#[b|]#c", "m s (", "a#[(b)|]#c");
    check_in(S, "(#[b|]#)", "m d (", "#[b|]#");
    let mut e = editor(I, "a#[|]#b");
    for name in ["surround_add", "surround_delete", "surround_replace"] {
        let mut invocation = Invocation::new(Instant::now());
        invocation.char = Some('(');
        invocation.second_char = Some('[');
        assert_eq!(e.run(name, invocation), Ok(()));
    }
    assert_eq!(state(&e), "a#[|]#b");
    assert!(e.pending().is_empty());
}

#[test]
fn the_wait_shows_and_cancels() {
    let mut e = editor(N, "(#[a|]#)");
    keys(&mut e, "m r");
    assert_eq!(e.pending().to_string(), "m r");
    keys(&mut e, "(");
    assert_eq!(e.pending().to_string(), "m r (");
    keys(&mut e, "esc");
    assert!(e.pending().is_empty());
    assert_eq!(state(&e), "(#[a|]#)");

    let mut e = editor(N, "(#[a|]#)");
    keys(&mut e, "m r esc");
    assert!(e.pending().is_empty());
    keys(&mut e, "(");
    assert_eq!(state(&e), "(#[a|]#)");

    let mut e = editor(N, "(#[a|]#)");
    keys(&mut e, "m r ( C-x [");
    assert_eq!(state(&e), "(#[a|]#)");

    let mut e = editor(N, "(#[a|]#)");
    keys(&mut e, "2 \" a m r (");
    assert_eq!(e.pending().to_string(), "2 \"a m r (");
    e.set_mode(S);
    assert!(e.pending().is_empty());

    let mut e = editor(N, "((#[a|]#))");
    keys(&mut e, "2 m r ( [");
    assert_eq!(state(&e), "[(#[a|]#)]");

    let mut e = editor(N, "(#[a|]#)");
    assert_eq!(
        try_keys(&mut e, "m r ( space"),
        Err(EditorError::UnknownSurround(' '))
    );
    assert_eq!(state(&e), "(#[a|]#)");
    assert!(e.pending().is_empty());
}

#[test]
fn the_wait_from_the_command_line() {
    let mut e = editor(N, "(#[a|]#)");
    keys(&mut e, ":");
    type_in(&mut e, "surround_replace");
    keys(&mut e, "ret");
    assert_eq!(e.pending().to_string(), "surround_replace");
    keys(&mut e, "(");
    assert_eq!(e.pending().to_string(), "surround_replace (");
    keys(&mut e, "{");
    assert_eq!(state(&e), "{#[a|]#}");
}

#[test]
fn a_read_only_document_refuses() {
    let read_only = || FileText {
        read_only: Some(ReadOnly::Binary),
        ..FileText::new(Rope::from_str("(a)"))
    };
    let mut e = editor(N, "#[x|]#");
    e.open_file(PathBuf::from("/ro"), read_only(), Place::Focused);
    for typed in ["m s", "m d", "m r"] {
        assert_eq!(
            try_keys(&mut e, typed),
            Err(EditorError::ReadOnly(ReadOnly::Binary))
        );
        assert!(e.pending().is_empty());
    }
    assert_eq!(e.focused_document().text().to_string(), "(a)");

    let mut e = editor(N, "#[x|]#");
    keys(&mut e, "m s t");
    e.open_file(PathBuf::from("/ro"), read_only(), Place::Focused);
    assert!(e.prompt().is_some());
    type_in(&mut e, "p");
    assert_eq!(
        try_keys(&mut e, "ret"),
        Err(EditorError::ReadOnly(ReadOnly::Binary))
    );
    assert_eq!(e.focused_document().text().to_string(), "(a)");
}

#[test]
fn undo_restores_every_edit() {
    for (before, typed) in [
        ("#[a|]#\n#(b|)#\n", "m s ("),
        ("#[a\nb\n|]#", "m s {"),
        ("{\n  #[a|]#\n}\n", "m d {"),
        ("<p>#[a|]#</p>", "m r t ["),
    ] {
        let mut e = editor(N, before);
        keys(&mut e, typed);
        assert_ne!(state(&e), before, "{typed}");
        undo_all(&mut e);
        assert_eq!(e.focused_document().text().to_string(), parse(before).0);
    }
}

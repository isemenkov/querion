use std::time::Instant;

use crate::common::{file_editor, keys, run, state};
use querion_editor::{IndentUnit, Mode};

const N: Mode = Mode::Normal;
const I: Mode = Mode::Insert;

fn check(path: &str, mode: Mode, before: &str, typed: &str, after: &str) {
    let mut editor = file_editor(mode, before, path);
    keys(&mut editor, typed);
    assert_eq!(state(&editor), after, "{typed} on {before:?} in {path}");
    assert_eq!(editor.mode(), I, "{typed} on {before:?}");
}

fn rust_ret(before: &str, after: &str) {
    check("/a/main.rs", I, before, "ret", after);
}

#[test]
fn ret_indents_from_the_tree() {
    rust_ret("fn f() {#[|]#\n}\n", "fn f() {\n    #[|]#\n}\n");
    rust_ret(
        "fn f() {\n    if x {#[|]#\n    }\n}\n",
        "fn f() {\n    if x {\n        #[|]#\n    }\n}\n",
    );
    rust_ret(
        "fn f() {\n    a();#[|]#\n}\n",
        "fn f() {\n    a();\n    #[|]#\n}\n",
    );
    rust_ret(
        "fn f() {\n    g(a,#[|]# b);\n}\n",
        "fn f() {\n    g(a,\n        #[|]#b);\n}\n",
    );
    rust_ret("fn f() {}#[|]#\n", "fn f() {}\n#[|]#\n");
}

#[test]
fn ret_between_delimiters_splits_them() {
    rust_ret("fn f() {#[|]#}\n", "fn f() {\n    #[|]#\n}\n");
    rust_ret("fn f() {#[|]#  }\n", "fn f() {\n    #[|]#\n}\n");
    rust_ret(
        "fn f() {\n    a();\n#[|]#}\n",
        "fn f() {\n    a();\n\n#[|]#}\n",
    );
    rust_ret(
        "fn f() {\n    g(#[|]#);\n}\n",
        "fn f() {\n    g(\n        #[|]#\n    );\n}\n",
    );
}

#[test]
fn plain_text_copies_the_line_indentation() {
    check(
        "/a/notes.txt",
        I,
        "  ab#[|]#\ncd",
        "ret",
        "  ab\n  #[|]#\ncd",
    );
    check("/a/notes.txt", I, "  a#[|]#  b", "ret", "  a\n  #[|]#b");
    check("/a/notes.txt", I, " #[|]# ab", "ret", " \n #[|]#ab");
    check("/a/notes.txt", I, "ab#[|]#", "ret", "ab\n#[|]#");
    check(
        "/a/main.rs",
        I,
        "fn f() {\n    let s = \"a#[|]#b\";\n}\n",
        "ret",
        "fn f() {\n    let s = \"a\n    #[|]#b\";\n}\n",
    );
}

#[test]
fn the_unit_comes_from_the_file() {
    check(
        "/a/main.rs",
        I,
        "fn f() {\n\tif x {#[|]#\n\t}\n}\n",
        "ret",
        "fn f() {\n\tif x {\n\t\t#[|]#\n\t}\n}\n",
    );
    check(
        "/a/data.json",
        I,
        "{\n  \"a\": [#[|]#1]\n}",
        "ret",
        "{\n  \"a\": [\n    #[|]#1]\n}",
    );
    let editor = file_editor(N, "#[a|]#\n  b\n", "/a/notes.txt");
    assert_eq!(
        editor.focused_document().indent_unit(),
        IndentUnit::Spaces(2)
    );
}

#[test]
fn open_below_indents() {
    check(
        "/a/main.rs",
        N,
        "fn f() {\n    #[a|]#();\n}\n",
        "o",
        "fn f() {\n    a();\n    #[|]#\n}\n",
    );
    check(
        "/a/main.rs",
        N,
        "fn #[f|]#() {\n}\n",
        "o",
        "fn f() {\n    #[|]#\n}\n",
    );
    check(
        "/a/main.rs",
        N,
        "fn f() {\n}#[\n|]#",
        "o",
        "fn f() {\n}\n#[|]#\n",
    );
    check("/a/notes.txt", N, "\t#[a|]#\nb", "o", "\ta\n\t#[|]#\nb");
}

#[test]
fn every_cursor_gets_its_line_and_undo_takes_one_step() {
    let before = "fn f() {#[|]#}\nfn g() {#(|)#}\n";
    let mut editor = file_editor(I, before, "/a/main.rs");
    keys(&mut editor, "ret");
    assert_eq!(
        state(&editor),
        "fn f() {\n    #[|]#\n}\nfn g() {\n    #(|)#\n}\n"
    );
    keys(&mut editor, "esc u");
    assert_eq!(
        editor.focused_document().text().to_string(),
        "fn f() {}\nfn g() {}\n"
    );
}

#[test]
fn crlf_documents_get_crlf_breaks() {
    rust_ret("fn f() {#[|]#}\r\n", "fn f() {\r\n    #[|]#\r\n}\r\n");
    check(
        "/a/notes.txt",
        I,
        "  a#[|]#\r\nb",
        "ret",
        "  a\r\n  #[|]#\r\nb",
    );
}

fn tab(before: &str, after: &str) {
    check("/a/notes.txt", I, before, "tab", after);
}

#[test]
fn tab_inserts_a_tab_in_tab_indented_files() {
    tab("a\n\tb#[|]#c\n", "a\n\tb\t#[|]#c\n");
    tab("\t#[|]#a\n", "\t\t#[|]#a\n");
}

#[test]
fn tab_inserts_spaces_to_the_next_stop() {
    tab("#[|]#ab", "    #[|]#ab");
    tab("ab#[|]#", "ab  #[|]#");
    tab("abcd#[|]#", "abcd    #[|]#");
    tab("\t#[|]#x\n    y\n    z\n", "\t    #[|]#x\n    y\n    z\n");
    tab("a\n  b\n#[|]#", "a\n  b\n  #[|]#");
    tab("a\n  b\nc#[|]#", "a\n  b\nc #[|]#");
}

#[test]
fn every_cursor_reaches_its_own_stop() {
    tab("#[|]#a\nab#(|)#c", "    #[|]#a\nab  #(|)#c");
}

#[test]
fn tab_merges_into_the_typing_undo_step() {
    let mut editor = file_editor(I, "x#[|]#", "/a/notes.txt");
    keys(&mut editor, "a tab b");
    assert_eq!(state(&editor), "xa  b#[|]#");
    keys(&mut editor, "esc u");
    assert_eq!(editor.focused_document().text().to_string(), "x");
}

#[test]
fn insert_tab_does_nothing_outside_insert_mode() {
    let mut editor = file_editor(N, "#[a|]#b", "/a/notes.txt");
    run(&mut editor, "insert_tab", 1, Instant::now());
    assert_eq!(state(&editor), "#[a|]#b");
}

use crate::common::{file_editor, keys, parse_trees, state, try_keys};
use querion_editor::{EditorError, Mode};

const N: Mode = Mode::Normal;
const S: Mode = Mode::Select;

fn check_in(path: &str, mode: Mode, before: &str, typed: &str, after: &str, after_mode: Mode) {
    let mut editor = file_editor(mode, before, path);
    keys(&mut editor, typed);
    assert_eq!(
        (state(&editor), editor.mode()),
        (after.to_owned(), after_mode),
        "{typed} on {before:?} in {path}"
    );
}

fn rust(before: &str, typed: &str, after: &str) {
    check_in("/a/main.rs", N, before, typed, after, N);
}

fn plain(before: &str, typed: &str, after: &str) {
    check_in("/a/notes.txt", N, before, typed, after, N);
}

fn error(path: &str, before: &str, typed: &str) -> EditorError {
    let mut editor = file_editor(N, before, path);
    let Err(err) = try_keys(&mut editor, typed) else {
        panic!("{typed} on {before:?} gave no error");
    };
    assert_eq!(state(&editor), before, "{typed} changed the selection");
    err
}

const CALL: &str = "fn f() {\n    g(#[a|]#);\n}\n";

#[test]
fn expand_grows_and_shrink_returns() {
    rust(CALL, "A-o", "fn f() {\n    g#[(a)|]#;\n}\n");
    rust(CALL, "A-o A-o", "fn f() {\n    #[g(a)|]#;\n}\n");
    rust(CALL, "A-up A-up A-up", "fn f() {\n    #[g(a);|]#\n}\n");
    rust(CALL, "A-o A-o A-i", "fn f() {\n    g#[(a)|]#;\n}\n");
    rust(CALL, "A-o A-o A-i A-down", CALL);
    rust(CALL, "A-o A-i A-i", CALL);
    rust(CALL, "2 A-o", "fn f() {\n    #[g(a)|]#;\n}\n");
    rust(CALL, "2 A-o 2 A-i", CALL);
}

#[test]
fn shrink_without_history_takes_the_first_named_child() {
    rust(CALL, "A-o A-o A-; A-i", "fn f() {\n    #[g|]#(a);\n}\n");
    rust(CALL, "A-o A-o h A-i", "fn f() {\n    g(#[a|]#);\n}\n");
    rust("#[fn f() {}|]#\n", "A-i", "fn #[f|]#() {}\n");
    rust(CALL, "A-i", CALL);
}

#[test]
fn an_edit_forgets_the_expansions() {
    let mut editor = file_editor(N, CALL, "/a/main.rs");
    keys(&mut editor, "A-o A-o y P");
    assert_eq!(state(&editor), "fn f() {\n    #[g(a)|]#g(a);\n}\n");
    parse_trees(&mut editor);
    keys(&mut editor, "A-i");
    assert_eq!(state(&editor), "fn f() {\n    #[g|]#(a)g(a);\n}\n");
}

#[test]
fn expand_every_range_and_in_select_mode() {
    rust(
        "fn f() {\n    g(#[a|]#);\n    h(#(b|)#);\n}\n",
        "A-o",
        "fn f() {\n    g#[(a)|]#;\n    h#((b)|)#;\n}\n",
    );
    check_in(
        "/a/main.rs",
        N,
        CALL,
        "v A-o A-o",
        "fn f() {\n    #[g(a)|]#;\n}\n",
        S,
    );
    check_in("/a/main.rs", S, CALL, "A-o A-i", CALL, S);
}

#[test]
fn syntax_commands_need_a_tree() {
    assert_eq!(
        error("/a/notes.txt", "#[a|]#b", "A-o"),
        EditorError::NoSyntax
    );
    assert_eq!(
        error("/a/notes.txt", "#[a|]#b", "m i f"),
        EditorError::NoSyntax
    );
}

#[test]
fn an_edited_tree_is_used_before_its_parse() {
    let mut editor = file_editor(N, "fn #[f|]#() {}\n", "/a/main.rs");
    keys(&mut editor, "i x esc m a f");
    assert_eq!(state(&editor), "#[fn xf() {}|]#\n");
}

#[test]
fn before_the_first_parse_the_tree_is_not_ready() {
    let (text, selection) = crate::common::parse("fn #[f|]#() {}\n");
    let mut editor = querion_editor::Editor::with_builtin_commands();
    let doc = editor.open_document(
        querion_core::Rope::from_str(&text),
        Some(std::path::PathBuf::from("/a/main.rs")),
    );
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    let run = |editor: &mut querion_editor::Editor, name: &str, char| {
        let mut invocation = querion_editor::Invocation::new(std::time::Instant::now());
        invocation.char = char;
        editor.run(name, invocation)
    };
    assert_eq!(
        run(&mut editor, "expand_selection", None),
        Err(EditorError::SyntaxNotReady)
    );
    assert_eq!(
        run(&mut editor, "select_textobject_around", Some('f')),
        Err(EditorError::SyntaxNotReady)
    );
    assert_eq!(
        run(&mut editor, "select_textobject_around", Some('w')),
        Ok(())
    );
}

#[test]
fn syntax_objects() {
    rust(
        "fn f() {\n    #[a|]#();\n}\n",
        "m i f",
        "fn f() {\n    #[a();|]#\n}\n",
    );
    rust(
        "fn f() {\n    #[a|]#();\n}\n",
        "m a f",
        "#[fn f() {\n    a();\n}|]#\n",
    );
    rust(
        "fn f() {\n    g(#[a|]#, b);\n}\n",
        "m a a",
        "fn f() {\n    g(#[a, |]#b);\n}\n",
    );
    rust(
        "fn f() {\n    g(a, #[b|]#);\n}\n",
        "m a a",
        "fn f() {\n    g(a#[, b|]#);\n}\n",
    );
    rust(
        "fn f() {\n    g(a, #[b|]#c);\n}\n",
        "m i a",
        "fn f() {\n    g(a, #[bc|]#);\n}\n",
    );
    rust(
        "// x\n// #[y|]#\nfn f() {}\n",
        "m a c",
        "#[// x\n// y|]#\nfn f() {}\n",
    );
    rust(
        "struct S {\n    #[a|]#: u8,\n}\n",
        "m i t",
        "struct S {\n    #[a: u8,|]#\n}\n",
    );
    rust(
        "fn f() {\n    g(#[a|]#, b);\n}\n",
        "m a a m a a",
        "fn f() {\n    g(#[a, |]#b);\n}\n",
    );
}

#[test]
fn ranges_without_an_object_stay() {
    rust(
        "fn f() {\n    g(#[x|]#y, b);\n    #(h|)#;\n}\n",
        "m i a",
        "fn f() {\n    g(#[xy|]#, b);\n    #(h|)#;\n}\n",
    );
}

#[test]
fn missing_and_unknown_objects() {
    assert_eq!(
        error("/a/main.rs", "struct #[S|]#;\n", "m i f"),
        EditorError::NoTextObject("function")
    );
    assert_eq!(
        error("/a/main.rs", "struct #[S|]#;\n", "m i z"),
        EditorError::UnknownTextObject('z')
    );
    assert_eq!(
        error("/a/main.rs", "fn f() { g(#[x|]#); }\n", "m i k"),
        EditorError::NoTextObject("key")
    );
    assert_eq!(
        error("/a/notes.txt", "#[a|]# b", "m i n"),
        EditorError::NoTextObject("number")
    );
    assert_eq!(
        error("/a/notes.txt", "#[a|]# b", "m a x"),
        EditorError::NoTextObject("tag pair")
    );
    assert_eq!(
        error("/a/notes.txt", "(#[a|]#", "m i ("),
        EditorError::NoTextObject("( pair")
    );
    assert_eq!(
        error("/a/notes.txt", "\"#[a|]#b", "m i \""),
        EditorError::NoTextObject("\" pair")
    );
    assert_eq!(
        error("/a/notes.txt", "a\n#[\n|]#b", "m i w"),
        EditorError::NoTextObject("word")
    );
}

#[test]
fn words() {
    plain("ab #[c|]#d ef", "m i w", "ab #[cd|]# ef");
    plain("ab #[c|]#d ef", "m a w", "ab #[cd |]#ef");
    plain("ab c#[d|]# ef", "m a w", "ab #[cd |]#ef");
    plain("ab #[c|]#d\nef", "m a w", "ab#[ cd|]#\nef");
    plain("a#[.|]#.b", "m i w", "a#[..|]#b");
    plain("x #[a|]#.b y", "m i W", "x #[a.b|]# y");
    plain("x #[a|]#.b y", "m a W", "x #[a.b |]#y");
    plain("é #[ü|]#ö x", "m i w", "é #[üö|]# x");
}

#[test]
fn paragraphs() {
    plain("#[a|]#\nb\n\nc\n", "m i p", "#[a\nb\n|]#\nc\n");
    plain("#[a|]#\nb\n\nc\n", "m a p", "#[a\nb\n\n|]#c\n");
    plain("a\nb\n\n#[c|]#\n", "m a p", "a\nb\n#[\nc\n|]#");
    plain("a\r\nb#[c|]#\r\n\r\nd", "m i p", "#[a\r\nbc\r\n|]#\r\nd");
}

#[test]
fn bracket_pairs() {
    plain("(a (b#[b|]#) c)", "m i (", "(a (#[bb|]#) c)");
    plain("(a (b#[b|]#) c)", "m a )", "(a #[(bb)|]# c)");
    plain("(a (b#[b|]#) c)", "m a ( m a (", "#[(a (bb) c)|]#");
    plain("(a (bb#[)|]# c)", "m i (", "(a (#[bb|]#) c)");
    plain("(a #[(|]#bb) c)", "m a (", "(a #[(bb)|]# c)");
    plain("{a [#[b|]#b] c}", "m i m", "{a [#[bb|]#] c}");
    plain("{a [#[b|]#b] c}", "m a {", "#[{a [bb] c}|]#");
    plain("f<#[T|]#>", "m i <", "f<#[T|]#>");
    plain("f<#[T|]#U>", "m a >", "f#[<TU>|]#");
    plain("(é#[ü|]#)", "m i (", "(#[éü|]#)");
    plain("(#[|]#)", "m a (", "#[()|]#");
}

#[test]
fn an_object_of_one_line_break_becomes_the_cursor() {
    plain("(\n#[)|]#", "m i (", "#[(|]#\n)");
    plain("x(\n#[)|]#", "m i (", "x#[(|]#\n)");
    plain("(a\n#[)|]#", "m i (", "(#[a\n|]#)");
    check_in("/a/notes.txt", S, "(\n#[)|]#", "m i (", "#[(|]#\n)", S);
}

#[test]
fn quote_pairs() {
    plain("x #[\"|]#ab\" y", "m i \"", "x \"#[ab|]#\" y");
    plain("x \"ab#[\"|]# y", "m a \"", "x #[\"ab\"|]# y");
    plain("\"a\" #[x|]# \"b\"", "m i \"", "\"a\"#[ x |]#\"b\"");
    plain("x 'a#[b|]#' y", "m a '", "x #['ab'|]# y");
    plain("`#[a|]#`", "m i `", "`#[a|]#`");
    plain("a\r\n\"b#[c|]#\"\r\n", "m i \"", "a\r\n\"#[bc|]#\"\r\n");
}

#[test]
fn plain_objects_in_select_mode() {
    check_in(
        "/a/notes.txt",
        N,
        "ab #[c|]#d ef",
        "v m i w",
        "ab #[cd|]# ef",
        S,
    );
    check_in(
        "/a/main.rs",
        S,
        "fn f() {\n    g(#[a|]#, b);\n}\n",
        "m a a",
        "fn f() {\n    g(#[a, |]#b);\n}\n",
        S,
    );
}

#[test]
fn keys_and_values() {
    rust(
        "fn f() {\n    let x = #[a|]# + 1;\n}\n",
        "m i k",
        "fn f() {\n    let #[x|]# = a + 1;\n}\n",
    );
    rust(
        "fn f() {\n    let #[x|]# = a + 1;\n}\n",
        "m a v",
        "fn f() {\n    let x = #[a + 1;|]#\n}\n",
    );
    rust(
        "fn f() {\n    let #[x|]# = a + 1;\n}\n",
        "m a k",
        "fn f() {\n    let #[x = |]#a + 1;\n}\n",
    );
    check_in(
        "/a/data.json",
        N,
        "{\"a\": #[1|]#}",
        "m i k",
        "{#[\"a\"|]#: 1}",
        N,
    );
}

#[test]
fn new_plain_objects() {
    plain(
        "a:\n    #[b|]#\n    c\nd\n",
        "m i i",
        "a:\n#[    b\n    c\n|]#d\n",
    );
    plain(
        "a {\n    #[b|]#\n}\nd\n",
        "m a i",
        "#[a {\n    b\n}\n|]#d\n",
    );
    plain("f(\"x 'a#[b|]#'\")", "m i q", "f(\"x '#[ab|]#'\")");
    plain("f(\"x 'a#[b|]#'\")", "m i q m i q", "f(\"#[x 'ab'|]#\")");
    plain("let fooB#[a|]#r = 1", "m i s", "let foo#[Bar|]# = 1");
    plain("foo_b#[a|]#r_baz", "m a s", "foo_#[bar_|]#baz");
    plain("x = -1.#[5|]#e3;", "m a n", "x = #[-1.5e3|]#;");
    plain("x = 0x#[F|]#F_u8;", "m i n", "x = #[0xFF|]#_u8;");
    plain(
        "see (https://x.#[o|]#rg/a).",
        "m i u",
        "see (#[https://x.org/a|]#).",
    );
    plain("<a><b>#[x|]#y</b></a>", "m i x", "<a><b>#[xy|]#</b></a>");
    plain(
        "<a><b>#[x|]#y</b></a>",
        "m i x m i x",
        "<a>#[<b>xy</b>|]#</a>",
    );
    plain("<a><b>#[x|]#y</b></a>", "m a x", "<a>#[<b>xy</b>|]#</a>");
    plain(
        "<a><b>#[x|]#y</b></a>",
        "m a x m a x",
        "#[<a><b>xy</b></a>|]#",
    );
}

#[test]
fn new_plain_objects_in_select_mode() {
    check_in(
        "/a/notes.txt",
        N,
        "let fooB#[a|]#r = 1",
        "v m i s",
        "let foo#[Bar|]# = 1",
        S,
    );
    check_in(
        "/a/notes.txt",
        S,
        "x = #[4|]#2;",
        "m i n",
        "x = #[42|]#;",
        S,
    );
}

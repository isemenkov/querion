use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::common::{file_editor, keys, parse, state};
use querion_config::Languages;
use querion_core::Rope;
use querion_editor::{Editor, EditorError, FileText, Mode, Place, ReadOnly};

const N: Mode = Mode::Normal;
const I: Mode = Mode::Insert;

fn type_in(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let typed = editor.insert_text(&c.to_string(), Instant::now());
        assert_eq!(typed, Ok(true), "{c:?}");
    }
}

fn check(path: &str, before: &str, typed: &str, after: &str) -> Editor {
    let mut editor = file_editor(I, before, path);
    type_in(&mut editor, typed);
    assert_eq!(state(&editor), after, "{typed:?} on {before:?} in {path}");
    editor
}

fn txt(before: &str, typed: &str, after: &str) -> Editor {
    check("/a/notes.txt", before, typed, after)
}

fn with_languages(source: &str, marked: &str, path: &str) -> Editor {
    let mut editor = file_editor(I, marked, path);
    let user = Languages::parse(
        source,
        Path::new("languages.toml"),
        &["json", "sql", "toml"],
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_languages(Languages::builtin().merged(&user));
    editor
}

#[test]
fn typing_pairs_steps_over_and_quotes() {
    txt("#[|]#", "(", "(#[|]#)");
    txt("#[|]#", "(a", "(a#[|]#)");
    txt("#[|]#", "(a)", "(a)#[|]#");
    txt("#[|]#", "f(\"x\")", "f(\"x\")#[|]#");
    txt("#[|]#", "don't", "don't#[|]#");
    txt("#[|]#foo", "(", "(#[|]#foo");
    txt("#[|]#", "''", "''#[|]#");
    let unquoted = "[[language]]\nname = \"conf\"\ngrammar = \"toml\"\nfile-types = [\"conf\"]\nauto-pairs = { \"(\" = \")\" }\n";
    let mut editor = with_languages(unquoted, "#[|]#", "/a/main.conf");
    type_in(&mut editor, "&'a");
    assert_eq!(state(&editor), "&'a#[|]#");
    let mut editor = with_languages(unquoted, "#[|]#", "/a/main.conf");
    type_in(&mut editor, "('");
    assert_eq!(state(&editor), "('#[|]#)");
    check("/a/x.json", "#[|]#", "['", "['#[|]#']");
}

#[test]
fn cursors_decide_on_their_own_in_one_step() {
    let mut editor = txt(
        "#[|]# \"a#(|)#\"\n(#(|)#)",
        "\"",
        "\"#[|]#\" \"a\"#(|)#\n(\"#(|)#\")",
    );
    keys(&mut editor, "esc u");
    assert_eq!(editor.focused_document().text(), " \"a\"\n()");
    txt("(#[|]#)(#(|)#)", ")", "()#[|]#()#(|)#");
}

#[test]
fn one_undo_removes_the_typed_run_with_its_closers() {
    let mut editor = txt("a#[|]#\n", "(bc", "a(bc#[|]#)\n");
    keys(&mut editor, "esc u");
    assert_eq!(state(&editor), "#[a|]#\n");
}

#[test]
fn backspace_deletes_empty_pairs() {
    let mut editor = txt("x#[|]#", "(", "x(#[|]#)");
    keys(&mut editor, "backspace");
    assert_eq!(state(&editor), "x#[|]#");
    let mut editor = file_editor(I, "(#[|]#)(#(|)#)", "/a/notes.txt");
    keys(&mut editor, "backspace");
    assert_eq!(state(&editor), "#[|]#");
    let mut editor = file_editor(I, "(#[|]#)#(|)#", "/a/notes.txt");
    keys(&mut editor, "backspace");
    assert_eq!(state(&editor), "#[|]#");
    let mut editor = file_editor(I, "(#[|]#x)", "/a/notes.txt");
    keys(&mut editor, "backspace");
    assert_eq!(state(&editor), "#[|]#x)");
}

#[test]
fn ret_splits_a_pair_without_syntax() {
    let ret = |before: &str, after: &str| {
        let mut editor = file_editor(I, before, "/a/notes.txt");
        keys(&mut editor, "ret");
        assert_eq!(state(&editor), after, "ret on {before:?}");
    };
    ret("{#[|]#}", "{\n    #[|]#\n}");
    ret("  f(#[|]#)", "  f(\n    #[|]#\n  )");
    ret("x\n    f(#[|]#)", "x\n    f(\n        #[|]#\n    )");
    ret("{  #[|]#  }", "{\n    #[|]#\n}");
    ret(
        "\t[#[|]#]\n\tx\n\t\ty\n",
        "\t[\n\t\t#[|]#\n\t]\n\tx\n\t\ty\n",
    );
    ret("(#[|]#]", "(\n#[|]#]");
    ret("{#[|]#}#(|)#", "{\n    #[|]#\n}\n#(|)#");
    let mut editor = file_editor(I, "create table t (#[|]#);\n", "/a/main.sql");
    keys(&mut editor, "ret");
    assert_eq!(state(&editor), "create table t (\n    #[|]#\n);\n");
}

#[test]
fn closing_brackets_dedent() {
    let mut editor = txt("if x {\n    a\n    #[|]#", "}", "if x {\n    a\n}#[|]#");
    keys(&mut editor, "esc u");
    assert_eq!(state(&editor), "if x {\n    a\n   #[ |]#");
    txt("{\n#[|]#  #(|)#", "}", "{\n}#[|]#  }#(|)#");
    txt("{\n  a #[|]#", "}", "{\n  a }#[|]#");
}

#[test]
fn pairing_can_be_turned_off() {
    let mut editor = file_editor(I, "#[|]#", "/a/notes.txt");
    editor.set_auto_pairs(false);
    type_in(&mut editor, "(\"");
    assert_eq!(state(&editor), "(\"#[|]#");
    let mut editor = file_editor(I, "(#[|]#)\n  #(|)#", "/a/notes.txt");
    editor.set_auto_pairs(false);
    type_in(&mut editor, ")");
    assert_eq!(state(&editor), "()#[|]#)\n  )#(|)#");
    keys(&mut editor, "backspace backspace");
    assert_eq!(state(&editor), "#[|]#)\n #(|)#");
    let mut editor = file_editor(I, "    {#[|]#}", "/a/notes.txt");
    editor.set_auto_pairs(false);
    keys(&mut editor, "ret");
    assert_eq!(state(&editor), "    {\n    #[|]#}");
    type_in(&mut editor, "}");
    assert_eq!(state(&editor), "    {\n    }#[|]#}");
    let mut editor = with_languages(
        "[[language]]\nname = \"text\"\ngrammar = \"json\"\nfile-types = [\"txt\"]\nauto-pairs = false\n",
        "#[|]#",
        "/a/notes.txt",
    );
    type_in(&mut editor, "(\"");
    assert_eq!(state(&editor), "(\"#[|]#");
}

#[test]
fn a_language_table_replaces_the_pairs() {
    let mut editor = with_languages(
        "[[language]]\nname = \"html\"\ngrammar = \"json\"\nfile-types = [\"html\"]\nauto-pairs = { \"<\" = \">\" }\n",
        "#[|]#",
        "/a/x.html",
    );
    type_in(&mut editor, "<a'(");
    assert_eq!(state(&editor), "<a'(#[|]#>");
    type_in(&mut editor, ">");
    assert_eq!(state(&editor), "<a'(>#[|]#");
}

#[test]
fn longer_text_and_registers_go_in_unchanged() {
    let mut editor = file_editor(I, "#[|]#", "/a/notes.txt");
    assert_eq!(editor.insert_text("((", Instant::now()), Ok(true));
    assert_eq!(state(&editor), "((#[|]#");
    let mut editor = file_editor(N, "#[(|]#", "/a/notes.txt");
    keys(&mut editor, "y a C-r \"");
    assert_eq!(state(&editor), "((#[|]#");
}

#[test]
fn read_only_documents_refuse_typing() {
    let (text, selection) = parse("#[|]#ab\n");
    let mut editor = Editor::with_builtin_commands();
    let contents = FileText {
        read_only: Some(ReadOnly::Binary),
        ..FileText::new(Rope::from_str(&text))
    };
    editor.open_file(PathBuf::from("/a/notes.txt"), contents, Place::Focused);
    let view = editor.focused();
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(I);
    assert_eq!(
        editor.insert_text("(", Instant::now()),
        Err(EditorError::ReadOnly(ReadOnly::Binary))
    );
    assert_eq!(editor.focused_document().text(), "ab\n");
}

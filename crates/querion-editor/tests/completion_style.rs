use std::path::PathBuf;
use std::time::Instant;

use querion_config::{KeymapFile, keymap};
use querion_core::Rope;
use querion_editor::completion::Source;
use querion_editor::completion_style::{self, Rules, Shown, Style};
use querion_editor::{CompletionItem, CompletionSettings, Editor, Keymap, ServerFeatures};
use querion_syntax::Grammar;
use serde_json::Value;

use crate::popups::{features, item, keys, menu_of, served, typed};

fn fixture(server: &str) -> Vec<CompletionItem> {
    let path = format!(
        "{}/tests/fixtures/completion/{server}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"));
    let items: Vec<Value> = serde_json::from_str(&text).unwrap_or_else(|err| panic!("{err}"));
    items
        .iter()
        .map(|item| {
            let text = |value: Option<&Value>| {
                value
                    .and_then(Value::as_str)
                    .map(|text| text.trim().to_owned())
                    .filter(|text| !text.is_empty())
            };
            let details = item.get("labelDetails");
            CompletionItem {
                source: Source::Server,
                label: text(item.get("label")).unwrap_or_default(),
                kind: item
                    .get("kind")
                    .and_then(Value::as_u64)
                    .and_then(|kind| u32::try_from(kind).ok()),
                label_detail: text(details.and_then(|d| d.get("detail"))),
                label_description: text(details.and_then(|d| d.get("description"))),
                detail: item
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                ..CompletionItem::default()
            }
        })
        .collect()
}

fn shown(server: &str, rules: Rules, grammar: Grammar) -> Vec<Shown> {
    fixture(server)
        .iter()
        .map(|item| {
            let mut shown = Shown::new(item, Style { on: true, rules });
            shown.highlight(Some(grammar));
            shown
        })
        .collect()
}

/// The fixture's items shown by `rules` and highlighted by `grammar`,
/// by label.
fn shown_by_label(server: &str, rules: Rules, grammar: Grammar) -> impl Fn(&str) -> Shown {
    let items = fixture(server);
    let all = shown(server, rules, grammar);
    move |label: &str| {
        let n = items
            .iter()
            .position(|item| item.label == label)
            .unwrap_or_else(|| panic!("{label} not in {server}"));
        all[n].clone()
    }
}

/// The text, the label in it, the detail, and the colored parts.
fn look(shown: &Shown) -> (String, String, Option<String>, Vec<(String, &'static str)>) {
    let colors = shown
        .colors()
        .into_iter()
        .map(|(bytes, name)| (shown.text[bytes].to_owned(), name))
        .filter(|(_, name)| !name.starts_with("punctuation"))
        .collect();
    (
        shown.text.clone(),
        shown.text[shown.label.clone()].to_owned(),
        shown.detail.clone(),
        colors,
    )
}

fn colors(pairs: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
    pairs
        .iter()
        .map(|&(text, name)| (text.to_owned(), name))
        .collect()
}

fn on(rules: Rules) -> Style {
    Style { on: true, rules }
}

#[test]
fn rust_analyzer_methods_read_as_signatures() {
    let shown = shown_by_label("rust-analyzer", Rules::RustAnalyzer, Grammar::Rust);
    let push = shown("push(…)");
    assert_eq!(
        look(&push),
        (
            "push(&mut self, T)".to_owned(),
            "push".to_owned(),
            None,
            colors(&[
                ("push", "function"),
                ("&", "operator"),
                ("mut", "keyword"),
                ("self", "variable.builtin"),
                ("T", "type"),
            ])
        )
    );
    assert_eq!(
        push.params.map(|p| &push.text[p] == "&mut self, T"),
        Some(true)
    );
    let len = shown("len()");
    assert_eq!(len.text, "len(&self) -> usize");
    assert!(look(&len).3.contains(&("usize".to_owned(), "type.builtin")));
    let into_iter = shown("into_iter()");
    assert_eq!(into_iter.detail.as_deref(), Some("(as IntoIterator)"));
    let map = shown("iter().map(…)");
    assert_eq!(
        look(&map),
        (
            "iter().map(self, F) -> Map<Self, F>".to_owned(),
            "iter().map".to_owned(),
            Some("(as Iterator)".to_owned()),
            colors(&[
                ("map", "function"),
                ("self", "variable.builtin"),
                ("F", "type"),
                ("Map", "type"),
                ("Self", "type"),
                ("F", "type"),
            ])
        )
    );
    assert_eq!(shown("origin()").text, "origin() -> Point");
    assert_eq!(
        shown("helper(…)").text,
        "helper(&T, usize) -> Vec<T, Global>"
    );
}

#[test]
fn rust_analyzer_fields_locals_constants_and_variants() {
    let shown = shown_by_label("rust-analyzer", Rules::RustAnalyzer, Grammar::Rust);
    assert_eq!(
        look(&shown("x")),
        (
            "x: i32".to_owned(),
            "x".to_owned(),
            None,
            colors(&[("x", "property"), ("i32", "type.builtin")])
        )
    );
    assert_eq!(
        look(&shown("local_count")).3,
        colors(&[("local_count", "variable"), ("i32", "type.builtin")])
    );
    let limit = shown("LIMIT");
    assert_eq!(
        (limit.text.as_str(), limit.detail.as_deref()),
        ("LIMIT: usize", Some("= 10"))
    );
    assert_eq!(shown("TOTAL").text, "TOTAL: u64");
    assert_eq!(
        look(&shown("Circle(…)")),
        (
            "Circle(f64)".to_owned(),
            "Circle".to_owned(),
            None,
            colors(&[("Circle", "constructor"), ("f64", "type.builtin")])
        )
    );
    assert_eq!(
        look(&shown("Some(…)")),
        (
            "Some(…)".to_owned(),
            "Some(…)".to_owned(),
            None,
            colors(&[("Some", "constructor")])
        )
    );
    assert_eq!(look(&shown("None")).3, colors(&[("None", "constructor")]));
}

#[test]
fn rust_analyzer_items_without_a_rule_get_kind_colors() {
    let shown = shown_by_label("rust-analyzer", Rules::RustAnalyzer, Grammar::Rust);
    assert_eq!(
        look(&shown("println!(…)")),
        (
            "println!(…)".to_owned(),
            "println!(…)".to_owned(),
            Some("macro_rules! println".to_owned()),
            colors(&[("println!(…)", "function")])
        )
    );
    assert_eq!(
        look(&shown("Point")),
        (
            "Point".to_owned(),
            "Point".to_owned(),
            Some("Point".to_owned()),
            colors(&[("Point", "type")])
        )
    );
    assert_eq!(look(&shown("loop")).3, colors(&[("loop", "keyword")]));
    assert_eq!(
        look(&shown("ref")),
        (
            "ref".to_owned(),
            "ref".to_owned(),
            Some("&expr".to_owned()),
            Vec::new()
        )
    );
}

#[test]
fn gopls_lua_and_intelephense_items_read_as_code() {
    let go = shown_by_label("gopls", Rules::Gopls, Grammar::Go);
    assert_eq!(
        look(&go("Moved")).3,
        colors(&[
            ("Moved", "function"),
            ("dx", "variable.parameter"),
            ("int", "type.builtin"),
            ("dy", "variable.parameter"),
            ("int", "type.builtin"),
            ("Point", "type"),
        ])
    );
    assert_eq!(go("WriteString").text, "WriteString(s string) (int, error)");
    assert_eq!(go("len").text, "len(v Type) int");
    assert_eq!(look(&go("X")).3, colors(&[("X", "property")]));
    assert_eq!(
        look(&go("localCount")).3,
        colors(&[("localCount", "variable")])
    );
    assert_eq!(
        look(&go("Limit")).3,
        colors(&[("Limit", "constant"), ("int", "type.builtin")])
    );
    assert_eq!(
        look(&go("Builder")),
        (
            "Builder".to_owned(),
            "Builder".to_owned(),
            Some("struct{...}".to_owned()),
            colors(&[("Builder", "type")])
        )
    );
    let lua = shown_by_label(
        "lua-language-server",
        Rules::LuaLanguageServer,
        Grammar::Lua,
    );
    let moved = lua("moved(self, dx, dy)");
    assert_eq!(
        look(&moved),
        (
            "moved(self, dx, dy)".to_owned(),
            "moved(self, dx, dy)".to_owned(),
            None,
            colors(&[
                ("moved", "function"),
                ("self", "variable.parameter"),
                ("dx", "variable.parameter"),
                ("dy", "variable.parameter"),
            ])
        )
    );
    assert_eq!(look(&lua("x")).3, colors(&[("x", "property")]));
    let php = shown_by_label("intelephense", Rules::Intelephense, Grammar::Php);
    assert_eq!(
        look(&php("moved")),
        (
            "moved($dx, $dy): Point".to_owned(),
            "moved".to_owned(),
            None,
            colors(&[
                ("moved", "function"),
                ("$", "operator"),
                ("dx", "variable.parameter"),
                ("$", "operator"),
                ("dy", "variable.parameter"),
                ("Point", "type"),
            ])
        )
    );
    assert_eq!(
        look(&php("x")),
        (
            "x".to_owned(),
            "x".to_owned(),
            Some("int".to_owned()),
            colors(&[("x", "property")])
        )
    );
}

#[test]
fn servers_without_rules_get_kind_colors() {
    for (server, grammar) in [
        ("pyright", Grammar::Python),
        ("typescript-language-server", Grammar::Typescript),
    ] {
        assert_eq!(Rules::for_server(server), Rules::Kinds);
        let by_label = shown_by_label(server, Rules::Kinds, grammar);
        assert_eq!(
            look(&by_label("moved")).3,
            colors(&[("moved", "function.method")])
        );
        assert_eq!(
            look(&by_label("helper")).3,
            colors(&[("helper", "function")])
        );
    }
    let ts = shown_by_label(
        "typescript-language-server",
        Rules::Kinds,
        Grammar::Typescript,
    );
    assert_eq!(look(&ts("Kind")).3, colors(&[("Kind", "type")]));
    assert_eq!(look(&ts("x")).3, colors(&[("x", "property")]));
    assert_eq!(
        Rules::for_server("/usr/bin/rust-analyzer"),
        Rules::RustAnalyzer
    );
    assert_eq!(Rules::for_server("gopls"), Rules::Gopls);
    assert_eq!(
        Rules::for_server("lua-language-server"),
        Rules::LuaLanguageServer
    );
    assert_eq!(Rules::for_server("intelephense.exe"), Rules::Intelephense);
}

fn method(detail: &str) -> CompletionItem {
    CompletionItem {
        source: Source::Server,
        kind: Some(2),
        label_description: Some(detail.to_owned()),
        detail: Some(detail.to_owned()),
        ..item("push(…)")
    }
}

#[test]
fn an_unreadable_detail_a_long_line_or_a_parse_error_falls_back_to_kind_colors() {
    let kind_only = |shown: &Shown| look(shown).3 == colors(&[("push", "function.method")]);
    let unreadable = Shown::new(&method("push something"), on(Rules::RustAnalyzer));
    assert_eq!(unreadable.text, "push(…)");
    assert_eq!(unreadable.detail.as_deref(), Some("push something"));
    assert!(!unreadable.pending());
    assert_eq!(
        look(&unreadable).3,
        colors(&[("push(…)", "function.method")])
    );
    let long = format!("fn(&self) -> {}", "A".repeat(completion_style::CODE_LIMIT));
    let mut long = Shown::new(&method(&long), on(Rules::RustAnalyzer));
    long.highlight(Some(Grammar::Rust));
    assert!(kind_only(&long));
    let mut broken = Shown::new(&method("fn(&self) -> Vec<"), on(Rules::RustAnalyzer));
    broken.highlight(Some(Grammar::Rust));
    assert_eq!(broken.text, "push(&self) -> Vec<");
    assert!(kind_only(&broken));
    let mut wrong_grammar = Shown::new(&method("fn(&mut self, T)"), on(Rules::RustAnalyzer));
    wrong_grammar.highlight(Some(Grammar::Json));
    assert!(kind_only(&wrong_grammar));
    let var = |label: &str, detail: String| CompletionItem {
        source: Source::Server,
        kind: Some(6),
        detail: Some(detail),
        ..item(label)
    };
    let array = |digits: usize| var("x", format!("[u8; {}]", "9".repeat(digits)));
    let digits = completion_style::CODE_LIMIT - "let x: [u8; ];".len();
    let mut fits = Shown::new(&array(digits), on(Rules::RustAnalyzer));
    fits.highlight(Some(Grammar::Rust));
    assert!(look(&fits).3.contains(&("u8".to_owned(), "type.builtin")));
    let mut over = Shown::new(&array(digits + 1), on(Rules::RustAnalyzer));
    over.highlight(Some(Grammar::Rust));
    assert_eq!(look(&over).3, colors(&[("x", "variable")]));
    let mut not_a_name = Shown::new(&var("1x", "int".to_owned()), on(Rules::Gopls));
    not_a_name.highlight(Some(Grammar::Go));
    assert_eq!(look(&not_a_name).0, "1x");
    let mut no_grammar = Shown::new(&method("fn(&mut self, T)"), on(Rules::RustAnalyzer));
    no_grammar.highlight(None);
    assert!(!no_grammar.pending());
    assert!(kind_only(&no_grammar));
}

#[test]
fn words_paths_and_the_setting_off_stay_plain() {
    let word = CompletionItem::word("garden".to_owned(), Some("b.md".to_owned()));
    let path = CompletionItem {
        source: Source::Path,
        kind: Some(19),
        ..item("src/")
    };
    for item in [&word, &path] {
        let shown = Shown::new(item, on(Rules::RustAnalyzer));
        assert_eq!(shown, Shown::plain(item));
        assert_eq!(shown.colors(), Vec::new());
    }
    let push = method("fn(&mut self, T)");
    let off = Shown::new(
        &push,
        Style {
            on: false,
            rules: Rules::RustAnalyzer,
        },
    );
    assert_eq!(off, Shown::plain(&push));
    assert_eq!(
        (off.text.as_str(), off.detail.as_deref(), off.colors()),
        ("push(…)", Some("fn(&mut self, T)"), Vec::new())
    );
}

fn rust_items(n: usize) -> Vec<CompletionItem> {
    (0..n)
        .map(|n| CompletionItem {
            label: format!("m{n:02}(…)"),
            ..method("fn(&self, usize) -> bool")
        })
        .collect()
}

fn rust_features() -> ServerFeatures {
    ServerFeatures {
        server: "rust-analyzer".to_owned(),
        ..features()
    }
}

#[test]
fn the_menu_highlights_only_shown_rows_and_each_once() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(rust_features()));
    assert!(editor.focused_document().syntax().is_some());
    editor.set_completion_settings(CompletionSettings {
        syntax: true,
        ..CompletionSettings::default()
    });
    keys(&mut editor, "i", now);
    let before = completion_style::parses();
    menu_of(&mut editor, doc, rust_items(30), now);
    let rows = editor.popups().menu_rows();
    assert_eq!(completion_style::parses() - before, rows);
    let menu = editor.popups().menu().unwrap_or_else(|| panic!("no menu"));
    let first = menu.shown(0).unwrap_or_else(|| panic!("no row"));
    assert_eq!(first.text, "m00(&self, usize) -> bool");
    assert!(first.colors().contains(&(0..3, "function")));
    assert!(menu.shown(rows).is_some_and(Shown::pending));
    assert_eq!(menu.width(), 3 + "m00(&self, usize) -> bool".len());
    keys(&mut editor, "down", now);
    assert_eq!(completion_style::parses() - before, rows);
    for _ in 0..rows {
        keys(&mut editor, "down", now);
    }
    assert_eq!(completion_style::parses() - before, rows + 2);
    assert!(editor.scroll_popup(10));
    assert_eq!(completion_style::parses() - before, 2 * rows + 2);
    assert!(editor.scroll_popup(-20));
    assert_eq!(completion_style::parses() - before, 2 * rows + 2);
    typed(&mut editor, "m0", now);
    assert_eq!(completion_style::parses() - before, 2 * rows + 2);
    keys(&mut editor, "backspace backspace", now);
    assert_eq!(completion_style::parses() - before, 2 * rows + 2);
}

#[test]
fn the_menu_shows_plain_rows_with_the_setting_off_or_no_grammar() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(rust_features()));
    keys(&mut editor, "i", now);
    menu_of(&mut editor, doc, rust_items(2), now);
    let menu = editor.popups().menu().unwrap_or_else(|| panic!("no menu"));
    assert_eq!(menu.shown(0).map(|s| s.text.as_str()), Some("m00(…)"));
    assert_eq!(
        menu.width(),
        3 + "m00(…) fn(&self, usize) -> bool".chars().count()
    );
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    editor.set_keymap(keymap);
    let plain = editor.open_document(Rope::from_str("\n"), Some(PathBuf::from("/w/a.unknown")));
    editor
        .show_document(plain)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .sync(plain, querion_core::position::Encoding::Utf16)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_server_features(plain, rust_features())
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_completion_settings(CompletionSettings {
        syntax: true,
        ..CompletionSettings::default()
    });
    editor.set_popup_size(40, 6);
    assert!(editor.focused_document().syntax().is_none());
    keys(&mut editor, "i", now);
    menu_of(&mut editor, plain, rust_items(2), now);
    let menu = editor.popups().menu().unwrap_or_else(|| panic!("no menu"));
    let row = menu.shown(0).unwrap_or_else(|| panic!("no row"));
    assert_eq!(row.text, "m00(&self, usize) -> bool");
    assert_eq!(row.colors(), [(0..3, "function.method")]);
}

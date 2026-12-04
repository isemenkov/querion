use crate::grammar::Grammar;

pub(crate) const CSS: &str = include_str!("../tests/fixtures/css/sample.css");
pub(crate) const GO: &str = include_str!("../tests/fixtures/go/sample.go");
pub(crate) const HTML: &str = include_str!("../tests/fixtures/html/sample.html");
pub(crate) const JAVASCRIPT: &str = include_str!("../tests/fixtures/javascript/sample.jsx");
pub(crate) const LUA: &str = include_str!("../tests/fixtures/lua/sample.lua");
pub(crate) const MARKDOWN: &str = include_str!("../tests/fixtures/markdown/sample.md");
pub(crate) const PHP: &str = include_str!("../tests/fixtures/php/sample.php");
pub(crate) const PHP_PAGE: &str = include_str!("../tests/fixtures/php/page.php");
pub(crate) const PYTHON: &str = include_str!("../tests/fixtures/python/sample.py");
pub(crate) const SCSS: &str = include_str!("../tests/fixtures/scss/sample.scss");
pub(crate) const SQL_POSTGRES: &str = include_str!("../tests/fixtures/sql/postgres.sql");
pub(crate) const SQL_MYSQL: &str = include_str!("../tests/fixtures/sql/mysql.sql");
pub(crate) const SQL_SQLITE: &str = include_str!("../tests/fixtures/sql/sqlite.sql");
pub(crate) const TSX: &str = include_str!("../tests/fixtures/tsx/sample.tsx");
pub(crate) const TYPESCRIPT: &str = include_str!("../tests/fixtures/typescript/sample.ts");
pub(crate) const VUE_OPTIONS: &str = include_str!("../tests/fixtures/vue/options.vue");
pub(crate) const VUE_SETUP: &str = include_str!("../tests/fixtures/vue/setup.vue");
pub(crate) const VUE_COMPONENTS: &str = include_str!("../tests/fixtures/vue/components.vue");
pub(crate) const BARREL: &str = include_str!("../tests/fixtures/javascript/barrel.js");

/// The fixture of each grammar that has one.
pub(crate) const SAMPLES: [(Grammar, &str); 17] = [
    (Grammar::Css, CSS),
    (Grammar::Go, GO),
    (Grammar::Html, HTML),
    (Grammar::Javascript, JAVASCRIPT),
    (Grammar::Lua, LUA),
    (Grammar::Markdown, MARKDOWN),
    (Grammar::Php, PHP),
    (Grammar::Php, PHP_PAGE),
    (Grammar::Python, PYTHON),
    (Grammar::Scss, SCSS),
    (Grammar::Sql, SQL_POSTGRES),
    (Grammar::Sql, SQL_MYSQL),
    (Grammar::Sql, SQL_SQLITE),
    (Grammar::Tsx, TSX),
    (Grammar::Typescript, TYPESCRIPT),
    (Grammar::Vue, VUE_OPTIONS),
    (Grammar::Vue, VUE_SETUP),
];

/// The byte of the `nth` occurrence of `needle` in `source` that is not
/// part of a longer word.
pub(crate) fn find(source: &str, needle: &str, nth: usize) -> usize {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let bounded = |at: usize| {
        let before = source[..at].chars().next_back();
        let after = source[at + needle.len()..].chars().next();
        (!word(needle.chars().next()) || !word(before))
            && (!word(needle.chars().next_back()) || !word(after))
    };
    source
        .match_indices(needle)
        .map(|(at, _)| at)
        .filter(|&at| bounded(at))
        .nth(nth)
        .unwrap_or_else(|| panic!("no {needle:?} #{nth}"))
}

/// A syntax whose tree was edited, not parsed again, by deleting the
/// three lone `\r`s of `"\r\r\rfn a() {\n    b();\n}\n"`, one holding a
/// fresh parse of the text after, and that text.
pub(crate) fn edited_after_lone_crs() -> (crate::Syntax, crate::Syntax, querion_core::Rope) {
    let before = querion_core::Rope::from_str("\r\r\rfn a() {\n    b();\n}\n");
    let changes =
        querion_core::ChangeSet::from_edits(before.len_chars(), [querion_core::Edit::delete(0, 3)])
            .unwrap_or_else(|err| panic!("{err}"));
    let mut after = before.clone();
    changes
        .apply(&mut after)
        .unwrap_or_else(|err| panic!("{err}"));
    let parsed =
        |text| crate::parse(Grammar::Rust, text, None).unwrap_or_else(|| panic!("no tree"));
    let mut edited = crate::Syntax::new(Grammar::Rust);
    edited.set_tree(parsed(&before));
    edited.edit(&crate::input_edits(&changes, &before, edited.tree()));
    let mut fresh = crate::Syntax::new(Grammar::Rust);
    fresh.set_tree(parsed(&after));
    (edited, fresh, after)
}

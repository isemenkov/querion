use crate::grammar::Grammar;

pub(crate) const GO: &str = include_str!("../tests/fixtures/go/sample.go");
pub(crate) const JAVASCRIPT: &str = include_str!("../tests/fixtures/javascript/sample.jsx");
pub(crate) const LUA: &str = include_str!("../tests/fixtures/lua/sample.lua");
pub(crate) const PHP: &str = include_str!("../tests/fixtures/php/sample.php");
pub(crate) const PYTHON: &str = include_str!("../tests/fixtures/python/sample.py");
pub(crate) const TSX: &str = include_str!("../tests/fixtures/tsx/sample.tsx");
pub(crate) const TYPESCRIPT: &str = include_str!("../tests/fixtures/typescript/sample.ts");

/// The fixture of each grammar that has one.
pub(crate) const SAMPLES: [(Grammar, &str); 7] = [
    (Grammar::Go, GO),
    (Grammar::Javascript, JAVASCRIPT),
    (Grammar::Lua, LUA),
    (Grammar::Php, PHP),
    (Grammar::Python, PYTHON),
    (Grammar::Tsx, TSX),
    (Grammar::Typescript, TYPESCRIPT),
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

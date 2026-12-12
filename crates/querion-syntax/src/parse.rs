use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use querion_core::Rope;
use tree_sitter::{InputEdit, Node, Parser, Point};

use crate::grammar::Grammar;

static SERIAL: AtomicU64 = AtomicU64::new(0);

/// A parsed syntax tree. Copies are cheap; two trees are equal when one
/// is an unedited copy of the other.
#[derive(Debug, Clone)]
pub struct Tree {
    pub(crate) root: tree_sitter::Tree,
    grammar: Grammar,
    serial: u64,
}

impl Tree {
    fn edit(&mut self, edits: &[InputEdit]) {
        for edit in edits {
            self.root.edit(edit);
        }
        self.serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    }

    /// The same for a tree and its unedited copies, different for every
    /// parse and edit.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.serial
    }

    #[must_use]
    pub fn has_error(&self) -> bool {
        self.root.root_node().has_error()
    }

    /// The tree as an S-expression of its named nodes.
    #[must_use]
    pub fn to_sexp(&self) -> String {
        self.root.root_node().to_sexp()
    }

    pub(crate) const fn grammar(&self) -> Grammar {
        self.grammar
    }

    pub(crate) fn root_node(&self) -> Node<'_> {
        self.root.root_node()
    }
}

impl PartialEq for Tree {
    fn eq(&self, other: &Self) -> bool {
        self.serial == other.serial
    }
}

impl Eq for Tree {}

/// The byte ranges of `new` whose syntax differs from `old`, the tree
/// `new` was parsed from after it was edited to `new`'s text; sorted,
/// apart and not empty, as tree-sitter gives them. Tree-sitter compares
/// the node structure, so a token whose text changed but whose kind
/// stayed may be left out.
#[must_use]
pub fn changed_bytes(old: &Tree, new: &Tree) -> Vec<Range<usize>> {
    old.root
        .changed_ranges(&new.root)
        .map(|range| range.start_byte..range.end_byte)
        .collect()
}

/// Parses `text` reading it chunk by chunk; `old` is the document's
/// previous tree, edited to the text with `input_edits`, so the parse
/// reuses what did not change. `None` when the parser gives up.
#[must_use]
pub fn parse(grammar: Grammar, text: &Rope, old: Option<&Tree>) -> Option<Tree> {
    run(grammar, text, old.map(|old| &old.root))
}

fn run(grammar: Grammar, text: &Rope, old: Option<&tree_sitter::Tree>) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&grammar.language()).ok()?;
    let mut read = |byte: usize, _: Point| -> &[u8] {
        if byte >= text.len_bytes() {
            return &[];
        }
        let (chunk, start, _, _) = text.chunk_at_byte(byte);
        &chunk.as_bytes()[byte - start..]
    };
    let root = parser.parse_with_options(&mut read, old, None)?;
    Some(Tree {
        root,
        grammar,
        serial: SERIAL.fetch_add(1, Ordering::Relaxed),
    })
}

/// A document's grammar and its last tree, kept in step with the text by
/// `edit` until a new parse replaces it.
#[derive(Debug, Clone)]
pub struct Syntax {
    grammar: Grammar,
    tree: Option<Tree>,
    edited: bool,
}

impl Syntax {
    /// No tree yet, so it needs a parse.
    #[must_use]
    pub const fn new(grammar: Grammar) -> Self {
        Self {
            grammar,
            tree: None,
            edited: true,
        }
    }

    #[must_use]
    pub const fn grammar(&self) -> Grammar {
        self.grammar
    }

    #[must_use]
    pub const fn tree(&self) -> Option<&Tree> {
        self.tree.as_ref()
    }

    /// Whether the text changed since the tree was parsed, or there is no
    /// tree yet.
    #[must_use]
    pub const fn needs_parse(&self) -> bool {
        self.edited
    }

    /// Moves the tree's nodes with the edits, in the order given, so its
    /// highlights stay in place until the next parse.
    pub fn edit(&mut self, edits: &[InputEdit]) {
        if edits.is_empty() {
            return;
        }
        if let Some(tree) = &mut self.tree {
            tree.edit(edits);
        }
        self.edited = true;
    }

    /// A tree parsed from the current text; gives back the tree it
    /// replaces.
    pub fn set_tree(&mut self, tree: Tree) -> Option<Tree> {
        self.edited = false;
        self.tree.replace(tree)
    }
}

#[cfg(test)]
mod tests {
    use tree_sitter::Point;

    use super::*;

    const SAMPLES: [(Grammar, &str); 3] = [
        (
            Grammar::Sql,
            "-- comment\ncreate table point (\n    x int primary key,\n    y float not null\n);\n\ninsert into point values (1, 2.0);\nselect x, y from point where x > 0 order by y;\n",
        ),
        (
            Grammar::Toml,
            "# comment\n[package]\nname = \"querion\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n\n[[bin]]\nname.a = 1979-05-27T07:32:00Z\n",
        ),
        (
            Grammar::Json,
            "{\n  \"name\": \"querion\",\n  \"list\": [1, 2.5, true, false, null],\n  \"nested\": { \"a\": \"b\\n\" }\n}\n",
        ),
    ];

    #[test]
    fn each_grammar_parses_its_sample_without_errors() {
        for (grammar, source) in SAMPLES {
            let tree = parse(grammar, &Rope::from_str(source), None);
            let Some(tree) = tree else {
                panic!("{grammar}: no tree");
            };
            assert!(!tree.has_error(), "{grammar}: {}", tree.to_sexp());
        }
    }

    #[test]
    fn sexp_lists_the_named_nodes() {
        let tree =
            parse(Grammar::Json, &Rope::from_str("{\"a\": 1}\n"), None).map(|tree| tree.to_sexp());
        assert_eq!(
            tree.as_deref(),
            Some("(document (object (pair key: (string (string_content)) value: (number))))")
        );
    }

    #[test]
    fn broken_input_still_gives_a_tree_with_errors() {
        let tree = parse(Grammar::Json, &Rope::from_str("{ \"a\": "), None);
        assert!(tree.is_some_and(|tree| tree.has_error()));
    }

    #[test]
    fn syntax_needs_a_parse_until_a_tree_comes_and_after_edits() {
        let text = Rope::from_str("select 1;\n");
        let mut syntax = Syntax::new(Grammar::Sql);
        assert!(syntax.needs_parse());
        assert!(syntax.tree().is_none());
        syntax.edit(&[]);
        let Some(tree) = parse(Grammar::Sql, &text, None) else {
            panic!("no tree");
        };
        syntax.set_tree(tree.clone());
        assert!(!syntax.needs_parse());
        assert_eq!(syntax.tree(), Some(&tree));
        assert_eq!(syntax.grammar(), Grammar::Sql);
        syntax.edit(&[]);
        assert!(!syntax.needs_parse());
        let zero = Point::new(0, 0);
        syntax.edit(&[InputEdit {
            start_byte: 0,
            old_end_byte: 0,
            new_end_byte: 1,
            start_position: zero,
            old_end_position: zero,
            new_end_position: Point::new(0, 1),
        }]);
        assert!(syntax.needs_parse());
        assert_ne!(syntax.tree(), Some(&tree));
    }

    fn reparsed(source: &str, at: usize, inserted: &str) -> (Rope, Vec<Range<usize>>) {
        let before = Rope::from_str(source);
        let Some(mut old) = parse(Grammar::Sql, &before, None) else {
            panic!("no tree");
        };
        let mut after = before.clone();
        after.insert(before.byte_to_char(at), inserted);
        let changes = querion_core::ChangeSet::from_edits(
            before.len_chars(),
            [querion_core::Edit::insert(
                before.byte_to_char(at),
                inserted,
            )],
        )
        .unwrap_or_else(|err| panic!("{err}"));
        old.edit(&crate::input_edits(&changes, &before, Some(&old)));
        let Some(new) = parse(Grammar::Sql, &after, Some(&old)) else {
            panic!("no tree");
        };
        (after, changed_bytes(&old, &new))
    }

    #[test]
    fn a_char_typed_in_a_name_changes_that_name_at_most() {
        let (_, changed) = reparsed("select abc;\nselect d;\n", 8, "x");
        assert!(
            changed
                .iter()
                .all(|range| range.start >= 7 && range.end <= 11),
            "{changed:?}"
        );
    }

    #[test]
    fn an_opened_comment_changes_everything_after_it() {
        let source = "select a;\nselect b;\nselect c;\n";
        let (after, changed) = reparsed(source, 10, "'");
        assert!(
            changed
                .iter()
                .any(|range| range.start <= 12 && range.end >= after.len_bytes() - 1),
            "{changed:?}"
        );
    }

    /// The tree of `source` edited by inserting `inserts` at their bytes
    /// and the tree parsed from it.
    fn edited_pair(grammar: Grammar, source: &str, inserts: &[(usize, &str)]) -> (Tree, Tree) {
        let before = Rope::from_str(source);
        let Some(mut old) = parse(grammar, &before, None) else {
            panic!("no tree");
        };
        let edits = inserts
            .iter()
            .map(|&(at, text)| querion_core::Edit::insert(before.byte_to_char(at), text));
        let changes = querion_core::ChangeSet::from_edits(before.len_chars(), edits)
            .unwrap_or_else(|err| panic!("{err}"));
        old.edit(&crate::input_edits(&changes, &before, Some(&old)));
        let mut after = before;
        changes
            .apply(&mut after)
            .unwrap_or_else(|err| panic!("{err}"));
        let Some(new) = parse(grammar, &after, Some(&old)) else {
            panic!("no tree");
        };
        (old, new)
    }

    #[test]
    fn changes_apart_stay_apart() {
        let (old, new) = edited_pair(
            Grammar::Sql,
            "select a;\nselect b;\n",
            &[(7, "1, "), (17, "1, ")],
        );
        let changed = changed_bytes(&old, &new);
        assert_eq!(changed.len(), 2, "{changed:?}");
        assert!(
            changed[0].end <= 13 && changed[1].start >= 13,
            "{changed:?}"
        );
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

        #[test]
        fn changes_come_sorted_apart_and_not_empty(
            at in proptest::sample::select(vec![0_usize, 7, 9, 10, 17, 21, 30, 38]),
            inserted in proptest::sample::select(vec!["1, ", "'", "(", ")", "-- c\n", "/*", " ", ";"]),
            second in proptest::sample::select(vec![3_usize, 12, 25, 40]),
        ) {
            let source = "select a;\nselect b, (c);\ninsert into t values (1);\n";
            let mut inserts = vec![(at, inserted), (second, "x")];
            inserts.sort_unstable();
            let (old, new) = edited_pair(Grammar::Sql, source, &inserts);
            let changed = changed_bytes(&old, &new);
            proptest::prop_assert!(changed.iter().all(|range| range.start < range.end), "{changed:?}");
            proptest::prop_assert!(changed.windows(2).all(|pair| pair[0].end < pair[1].start), "{changed:?}");
        }
    }

    #[test]
    fn changes_kept_from_a_parse_hold_only_against_its_old_tree() {
        let (old, new) = edited_pair(Grammar::Json, "[1,\n2]\n", &[(1, "{\"a\": 3}, ")]);
        assert_ne!(changed_bytes(&old, &new), Vec::<Range<usize>>::new());
        assert_eq!(changed_bytes(&new, &new), Vec::<Range<usize>>::new());
    }

    #[test]
    fn copies_are_equal_and_separate_parses_are_not() {
        let text = Rope::from_str("{}");
        let (Some(a), Some(b)) = (
            parse(Grammar::Json, &text, None),
            parse(Grammar::Json, &text, None),
        ) else {
            panic!("no tree");
        };
        assert_eq!(a, a.clone());
        assert_eq!(a.id(), a.clone().id());
        assert_ne!(a, b);
        assert_ne!(a.id(), b.id());
        assert_eq!(a.to_sexp(), b.to_sexp());
    }

    #[test]
    fn the_fixtures_parse_without_errors() {
        for (grammar, source) in crate::fixtures::SAMPLES {
            let tree = parse(grammar, &Rope::from_str(source), None);
            assert!(
                tree.is_some_and(|tree| !tree.root.root_node().has_error()),
                "{grammar}"
            );
        }
    }
}

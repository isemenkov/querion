use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicU64, Ordering};

use glyph_core::Rope;
use tree_sitter::{InputEdit, ParseOptions, ParseState, Parser, Point};

use crate::grammar::Grammar;

static SERIAL: AtomicU64 = AtomicU64::new(0);

/// A parsed syntax tree. Copies are cheap; two trees are equal when one
/// is an unedited copy of the other.
#[derive(Debug, Clone)]
pub struct Tree {
    pub(crate) tree: tree_sitter::Tree,
    serial: u64,
}

impl Tree {
    fn new(tree: tree_sitter::Tree) -> Self {
        Self {
            tree,
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
        }
    }

    fn edit(&mut self, edit: &InputEdit) {
        self.tree.edit(edit);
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
        self.tree.root_node().has_error()
    }

    /// The tree as an S-expression of its named nodes.
    #[must_use]
    pub fn to_sexp(&self) -> String {
        self.tree.root_node().to_sexp()
    }
}

impl PartialEq for Tree {
    fn eq(&self, other: &Self) -> bool {
        self.serial == other.serial
    }
}

impl Eq for Tree {}

/// The byte ranges of `new` whose syntax differs from `old`, the tree
/// `new` was parsed from after it was edited to `new`'s text; sorted.
/// Tree-sitter compares the node structure, so a token whose text
/// changed but whose kind stayed may be left out.
#[must_use]
pub fn changed_bytes(old: &Tree, new: &Tree) -> Vec<Range<usize>> {
    old.tree
        .changed_ranges(&new.tree)
        .map(|range| range.start_byte..range.end_byte)
        .collect()
}

/// Parses `text` reading it chunk by chunk; `old` is the document's
/// previous tree, edited to the text with `input_edits`, so the parse
/// reuses what did not change. `None` when the parser gives up.
#[must_use]
pub fn parse(grammar: Grammar, text: &Rope, old: Option<&Tree>) -> Option<Tree> {
    run(grammar, text, old, None)
}

/// Parses `text` like `parse` without an old tree, asking `stop` every
/// so often while it runs; `None` once `stop` says true. Tree-sitter asks
/// about every hundred parse steps, so a parse that ends sooner never
/// calls it.
#[must_use]
pub fn parse_until(grammar: Grammar, text: &Rope, mut stop: impl FnMut() -> bool) -> Option<Tree> {
    let mut progress = |_: &ParseState| {
        if stop() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let options = ParseOptions::new().progress_callback(&mut progress);
    run(grammar, text, None, Some(options))
}

fn run(
    grammar: Grammar,
    text: &Rope,
    old: Option<&Tree>,
    options: Option<ParseOptions<'_>>,
) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&grammar.language()).ok()?;
    let mut read = |byte: usize, _: Point| -> &[u8] {
        if byte >= text.len_bytes() {
            return &[];
        }
        let (chunk, start, _, _) = text.chunk_at_byte(byte);
        &chunk.as_bytes()[byte - start..]
    };
    parser
        .parse_with_options(&mut read, old.map(|tree| &tree.tree), options)
        .map(Tree::new)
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
            for edit in edits {
                tree.edit(edit);
            }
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
    use super::*;

    const SAMPLES: [(Grammar, &str); 3] = [
        (
            Grammar::Rust,
            "use std::fmt;\n\n/// Doc.\n#[derive(Debug)]\npub struct Point { x: i32, y: f64 }\n\nfn main() {\n    let p = Point { x: 1, y: 2.0 };\n    println!(\"{p:?} \\n\");\n}\n",
        ),
        (
            Grammar::Toml,
            "# comment\n[package]\nname = \"glyph\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n\n[[bin]]\nname.a = 1979-05-27T07:32:00Z\n",
        ),
        (
            Grammar::Json,
            "{\n  \"name\": \"glyph\",\n  \"list\": [1, 2.5, true, false, null],\n  \"nested\": { \"a\": \"b\\n\" }\n}\n",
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
            parse(Grammar::Rust, &Rope::from_str("fn f() {}\n"), None).map(|tree| tree.to_sexp());
        assert_eq!(
            tree.as_deref(),
            Some(
                "(source_file (function_item name: (identifier) parameters: (parameters) body: (block)))"
            )
        );
    }

    #[test]
    fn broken_input_still_gives_a_tree_with_errors() {
        let tree = parse(Grammar::Json, &Rope::from_str("{ \"a\": "), None);
        assert!(tree.is_some_and(|tree| tree.has_error()));
    }

    #[test]
    fn syntax_needs_a_parse_until_a_tree_comes_and_after_edits() {
        let text = Rope::from_str("fn a() {}\n");
        let mut syntax = Syntax::new(Grammar::Rust);
        assert!(syntax.needs_parse());
        assert!(syntax.tree().is_none());
        syntax.edit(&[]);
        let Some(tree) = parse(Grammar::Rust, &text, None) else {
            panic!("no tree");
        };
        syntax.set_tree(tree.clone());
        assert!(!syntax.needs_parse());
        assert_eq!(syntax.tree(), Some(&tree));
        assert_eq!(syntax.grammar(), Grammar::Rust);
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

    #[test]
    fn parse_until_a_stop_that_never_fires_gives_the_same_tree() {
        let text = Rope::from_str(&SAMPLES[0].1.repeat(200));
        let full = parse(Grammar::Rust, &text, None).map(|tree| tree.to_sexp());
        let mut asked = 0;
        let until = parse_until(Grammar::Rust, &text, || {
            asked += 1;
            false
        })
        .map(|tree| tree.to_sexp());
        assert!(full.is_some());
        assert_eq!(until, full);
        assert!(asked > 0);
    }

    #[test]
    fn parse_until_a_stop_at_once_gives_no_tree() {
        let text = Rope::from_str(&SAMPLES[2].1.repeat(200));
        assert!(parse_until(Grammar::Json, &text, || true).is_none());
    }

    #[test]
    fn parse_until_a_stop_after_some_checks_ends_big_parses_only() {
        let after = |limit: usize| {
            let mut asked = 0;
            move || {
                asked += 1;
                asked > limit
            }
        };
        let big = Rope::from_str(&SAMPLES[1].1.repeat(500));
        assert!(parse_until(Grammar::Toml, &big, after(3)).is_none());
        let tiny = Rope::from_str("{}");
        assert!(parse_until(Grammar::Json, &tiny, after(3)).is_some());
    }

    fn reparsed(source: &str, at: usize, inserted: &str) -> (Rope, Vec<Range<usize>>) {
        let before = Rope::from_str(source);
        let Some(mut old) = parse(Grammar::Rust, &before, None) else {
            panic!("no tree");
        };
        let mut after = before.clone();
        after.insert(before.byte_to_char(at), inserted);
        let changes = glyph_core::ChangeSet::from_edits(
            before.len_chars(),
            [glyph_core::Edit::insert(before.byte_to_char(at), inserted)],
        )
        .unwrap_or_else(|err| panic!("{err}"));
        for edit in crate::input_edits(&changes, &before) {
            old.edit(&edit);
        }
        let Some(new) = parse(Grammar::Rust, &after, Some(&old)) else {
            panic!("no tree");
        };
        (after, changed_bytes(&old, &new))
    }

    #[test]
    fn a_char_typed_in_a_name_changes_that_name_at_most() {
        let (_, changed) = reparsed(
            "fn abc() {}
fn d() {}
",
            4,
            "x",
        );
        assert!(
            changed
                .iter()
                .all(|range| range.start >= 3 && range.end <= 7),
            "{changed:?}"
        );
    }

    #[test]
    fn an_opened_comment_changes_everything_after_it() {
        let source = "fn a() {}
fn b() {}
fn c() {}
";
        let (after, changed) = reparsed(source, 10, "/*");
        assert!(
            changed
                .iter()
                .any(|range| range.start <= 12 && range.end >= after.len_bytes() - 1),
            "{changed:?}"
        );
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
                tree.is_some_and(|tree| !tree.tree.root_node().has_error()),
                "{grammar}"
            );
        }
    }
}

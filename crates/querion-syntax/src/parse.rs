use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use querion_core::Rope;
use tree_sitter::{InputEdit, Node, Parser};

use crate::grammar::Grammar;
use crate::inject::{LanguageNames, Layer, Old, Parse};
use crate::layers::Layers;

static SERIAL: AtomicU64 = AtomicU64::new(0);

/// A parsed syntax tree with the trees of the languages injected into
/// it. Copies are cheap; two trees are equal when one is an unedited
/// copy of the other.
#[derive(Debug, Clone)]
pub struct Tree {
    pub(crate) root: tree_sitter::Tree,
    grammar: Grammar,
    layers: Layers,
    /// The id of the tree this one was parsed from and the byte ranges
    /// of the document's own tree that changed against it.
    changed: Option<(u64, Vec<Range<usize>>)>,
    /// What the injected languages' names resolved through.
    names: LanguageNames,
    /// The bytes the edits since the parse wrote and one either side,
    /// in the edited text.
    edits: Vec<Range<usize>>,
    serial: u64,
}

/// One tree of a `Tree`: its own or an injected one.
#[derive(Clone, Copy)]
pub(crate) struct LayerRef<'a> {
    pub(crate) grammar: Grammar,
    pub(crate) root: Node<'a>,
    /// `None` for the document's own tree.
    pub(crate) layer: Option<&'a Layer>,
}

impl LayerRef<'_> {
    pub(crate) const fn depth(&self) -> u8 {
        match self.layer {
            Some(layer) => layer.depth,
            None => 0,
        }
    }

    /// The parts of `bytes` the tree covers.
    pub(crate) fn clips(&self, bytes: &Range<usize>) -> Vec<Range<usize>> {
        self.layer
            .map_or_else(|| vec![bytes.clone()], |layer| layer.clips(bytes))
    }
}

impl Tree {
    fn new(
        root: tree_sitter::Tree,
        grammar: Grammar,
        layers: Vec<Arc<Layer>>,
        names: LanguageNames,
        changed: Option<(u64, Vec<Range<usize>>)>,
    ) -> Self {
        Self {
            root,
            grammar,
            layers: Layers::new(layers),
            changed,
            names,
            edits: Vec::new(),
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
        }
    }

    fn edit(&mut self, edits: &[InputEdit]) {
        for edit in edits {
            self.root.edit(edit);
            for range in &mut self.edits {
                crate::inject::shift(range, edit);
            }
            self.edits
                .push(edit.start_byte.saturating_sub(1)..edit.new_end_byte + 1);
        }
        self.layers.edit(edits);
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

    /// The tree as an S-expression of its named nodes, without the
    /// injected ones.
    #[must_use]
    pub fn to_sexp(&self) -> String {
        self.root.root_node().to_sexp()
    }

    /// The grammars injected into the tree, one per layer, shallow ones
    /// first.
    #[must_use]
    pub fn injected(&self) -> Vec<Grammar> {
        (0..self.layers.len())
            .map(|slot| self.layers.parsed(slot).grammar)
            .collect()
    }

    fn own(&self) -> LayerRef<'_> {
        LayerRef {
            grammar: self.grammar,
            root: self.root.root_node(),
            layer: None,
        }
    }

    fn layer(&self, slot: usize) -> LayerRef<'_> {
        let layer = self.layers.get(slot);
        LayerRef {
            grammar: layer.grammar,
            root: layer.tree.root_node(),
            layer: Some(&**layer),
        }
    }

    /// The tree itself, then its layers, shallow ones first; brings every
    /// layer up to the edits, so for workers.
    pub(crate) fn all(&self) -> impl Iterator<Item = LayerRef<'_>> {
        std::iter::once(self.own()).chain((0..self.layers.len()).map(|slot| self.layer(slot)))
    }

    /// The tree itself, then the layers with a range sharing a byte with
    /// `bytes` and maybe a few next to them, shallow ones first.
    pub(crate) fn over(&self, bytes: &Range<usize>) -> impl Iterator<Item = LayerRef<'_>> {
        let slots = self.layers.over(bytes.end, bytes.start);
        std::iter::once(self.own()).chain(slots.into_iter().map(|slot| self.layer(slot)))
    }

    /// The trees one of whose ranges holds all of `bytes`, the innermost
    /// first and the document's own last.
    pub(crate) fn at(&self, bytes: &Range<usize>) -> Vec<LayerRef<'_>> {
        let mut found: Vec<LayerRef<'_>> = std::iter::once(self.own())
            .chain(
                self.layers
                    .over(bytes.start.saturating_add(1), bytes.end)
                    .into_iter()
                    .map(|slot| self.layer(slot))
                    .filter(|layer| layer.layer.is_some_and(|layer| layer.holds(bytes))),
            )
            .collect();
        found.reverse();
        found
    }

    /// The layers lying inside `bytes`, shallow ones first.
    pub(crate) fn inside(&self, bytes: &Range<usize>) -> impl Iterator<Item = LayerRef<'_>> {
        let slots = self.layers.over(bytes.end.saturating_add(1), bytes.start);
        slots
            .into_iter()
            .map(|slot| self.layer(slot))
            .filter(move |layer| {
                layer.layer.is_some_and(|layer| {
                    let extent = layer.extent();
                    bytes.start <= extent.start && extent.end <= bytes.end
                })
            })
    }

    /// How many layers were brought up or moved since the parse.
    #[cfg(test)]
    pub(crate) fn touched(&self) -> usize {
        self.layers.touched()
    }

    /// Every layer brought up, shallow ones first.
    #[cfg(test)]
    pub(crate) fn settled(&self) -> Vec<Arc<Layer>> {
        self.layers.settled()
    }
}

impl PartialEq for Tree {
    fn eq(&self, other: &Self) -> bool {
        self.serial == other.serial
    }
}

impl Eq for Tree {}

/// The byte ranges of `new` whose syntax differs from `old`, the tree
/// `new` was parsed from after it was edited to `new`'s text; sorted and
/// apart. Tree-sitter compares the node structure, so a token whose text
/// changed but whose kind stayed may be left out. A layer only one of
/// them has changes all its ranges.
#[must_use]
pub fn changed_bytes(old: &Tree, new: &Tree) -> Vec<Range<usize>> {
    let span = |range: tree_sitter::Range| range.start_byte..range.end_byte;
    let mut changed: Vec<Range<usize>> = match &new.changed {
        Some((from, changed)) if *from == old.serial => changed.clone(),
        _ => old.root.changed_ranges(&new.root).map(span).collect(),
    };
    let mut gone: HashMap<u64, &Layer> = old
        .all()
        .filter_map(|layer| layer.layer)
        .map(|layer| (layer.key, layer))
        .collect();
    for layer in new.all().filter_map(|layer| layer.layer) {
        match gone.remove(&layer.key) {
            Some(kept) if std::ptr::eq(kept, layer) => {}
            Some(kept) => changed.extend(kept.tree.changed_ranges(&layer.tree).map(span)),
            None => changed.extend(layer.ranges.iter().copied().map(span)),
        }
    }
    for kept in gone.values() {
        changed.extend(kept.ranges.iter().copied().map(span));
    }
    changed.retain(|range| range.start < range.end);
    changed.sort_unstable_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(changed.len());
    for range in changed {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// Parses `text` reading it chunk by chunk, with the languages its
/// injections name resolved as grammar names; `old` is the document's
/// previous tree, edited to the text with `input_edits`, so the parse
/// reuses what did not change. `None` when the parser gives up.
#[must_use]
pub fn parse(grammar: Grammar, text: &Rope, old: Option<&Tree>) -> Option<Tree> {
    parse_with(grammar, text, old, &LanguageNames::default())
}

/// `parse` with the injected languages' names resolved through `names`.
#[must_use]
pub fn parse_with(
    grammar: Grammar,
    text: &Rope,
    old: Option<&Tree>,
    names: &LanguageNames,
) -> Option<Tree> {
    run(grammar, text, old, names, None)
}

/// Parses `text` like `parse` without an old tree, asking `stop` every
/// so often while it runs; `None` once `stop` says true while the
/// document's own tree parses, that tree without injections when it
/// says so later. Tree-sitter asks about every hundred parse steps, so a
/// parse that ends sooner never calls it.
#[must_use]
pub fn parse_until(grammar: Grammar, text: &Rope, stop: impl FnMut() -> bool) -> Option<Tree> {
    parse_until_with(grammar, text, &LanguageNames::default(), stop)
}

/// `parse_until` with the injected languages' names resolved through
/// `names`.
#[must_use]
pub fn parse_until_with(
    grammar: Grammar,
    text: &Rope,
    names: &LanguageNames,
    mut stop: impl FnMut() -> bool,
) -> Option<Tree> {
    run(grammar, text, None, names, Some(&mut stop))
}

fn run(
    grammar: Grammar,
    text: &Rope,
    old: Option<&Tree>,
    names: &LanguageNames,
    stop: Option<&mut dyn FnMut() -> bool>,
) -> Option<Tree> {
    let mut parse = Parse {
        parser: Parser::new(),
        text,
        names,
        stop,
        stopped: false,
        queries: crate::inject::query,
    };
    let root = parse.tree(grammar, &[], old.map(|old| &old.root))?;
    let injects = (parse.queries)(grammar).is_some();
    let changed: Option<(u64, Vec<Range<usize>>)> = old.filter(|_| injects).map(|old| {
        let changed = old.root.changed_ranges(&root);
        (
            old.serial,
            changed
                .map(|range| range.start_byte..range.end_byte)
                .collect(),
        )
    });
    let settled = old.map_or_default(|old| old.layers.settled());
    let layers = {
        let old = old
            .zip(changed.as_ref())
            .filter(|(old, _)| old.grammar == grammar && old.names == *names)
            .map(|(old, (_, changed))| Old {
                layers: &settled,
                edits: &old.edits,
                changed,
            });
        parse
            .layers(grammar, &root, old.as_ref())
            .unwrap_or_default()
    };
    Some(Tree::new(root, grammar, layers, names.clone(), changed))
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
            Grammar::Rust,
            "use std::fmt;\n\n/// Doc.\n#[derive(Debug)]\npub struct Point { x: i32, y: f64 }\n\nfn main() {\n    let p = Point { x: 1, y: 2.0 };\n    println!(\"{p:?} \\n\");\n}\n",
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
        let changes = querion_core::ChangeSet::from_edits(
            before.len_chars(),
            [querion_core::Edit::insert(
                before.byte_to_char(at),
                inserted,
            )],
        )
        .unwrap_or_else(|err| panic!("{err}"));
        old.edit(&crate::input_edits(&changes, &before, Some(&old)));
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
            Grammar::Rust,
            "fn a() {}\nfn b() {}\n",
            &[(8, "1"), (18, "1")],
        );
        let changed = changed_bytes(&old, &new);
        assert_eq!(changed.len(), 2, "{changed:?}");
        assert!(changed[0].end < 11 && changed[1].start >= 11, "{changed:?}");
    }

    #[test]
    fn changes_kept_from_a_parse_hold_only_against_its_old_tree() {
        let (old, new) = edited_pair(Grammar::Html, "<p>a</p>\n<p>b</p>\n", &[(4, "<i>x</i>")]);
        assert_ne!(changed_bytes(&old, &new), Vec::<Range<usize>>::new());
        assert_eq!(changed_bytes(&new, &new), Vec::<Range<usize>>::new());
    }

    #[test]
    fn the_documents_own_tree_has_depth_zero() {
        let text = Rope::from_str("<script>a;</script>");
        let tree = parse(Grammar::Html, &text, None);
        let depths: Vec<u8> = tree
            .iter()
            .flat_map(Tree::all)
            .map(|layer| layer.depth())
            .collect();
        assert_eq!(depths, [0, 1]);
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

use querion_core::{ChangeSet, Operation, Rope};
use tree_sitter::{InputEdit, Node, Point};

use crate::parse::Tree;

/// One edit per run of deletes and inserts between retains, last run
/// first, every position in `before` (the text the change set applies
/// to): applied in this order, each edit's start lies in text the
/// earlier ones left alone, as `Tree::edit` expects.
///
/// `tree` is the tree of `before`. Points are Tree-sitter's: rows count
/// `\n` only, so a lone `\r` stays inside a row, and columns count bytes.
/// They are taken from the token at or before each position, so they
/// match the tree's own points. Without a tree rows follow the rope's
/// line breaks; nothing reads them then.
#[must_use]
pub fn input_edits(changes: &ChangeSet, before: &Rope, tree: Option<&Tree>) -> Vec<InputEdit> {
    let root = tree.map(|tree| tree.root.root_node());
    let mut edits = Vec::new();
    let mut pos = 0;
    let mut run: Option<Run<'_>> = None;
    for op in changes.ops() {
        match op {
            Operation::Retain(n) => {
                if let Some(run) = run.take() {
                    edits.push(run.edit(before, root));
                }
                pos += n;
            }
            Operation::Delete(n) => {
                run.get_or_insert_with(|| Run::at(pos)).end += n;
                pos += n;
            }
            Operation::Insert(text) => run.get_or_insert_with(|| Run::at(pos)).inserted.push(text),
        }
    }
    if let Some(run) = run {
        edits.push(run.edit(before, root));
    }
    edits.reverse();
    edits
}

/// Chars `start..end` of the old text replaced by `inserted`.
struct Run<'a> {
    start: usize,
    end: usize,
    inserted: Vec<&'a str>,
}

impl Run<'_> {
    const fn at(pos: usize) -> Self {
        Self {
            start: pos,
            end: pos,
            inserted: Vec::new(),
        }
    }

    /// Later runs lie after this one's end and leave the nodes before
    /// them in place, so the tree before any edit gives the same points
    /// as the tree they edited.
    fn edit(&self, before: &Rope, root: Option<Node<'_>>) -> InputEdit {
        let start_byte = before.char_to_byte(self.start);
        let old_end_byte = before.char_to_byte(self.end);
        let point = |byte| {
            root.map_or_else(
                || point_at(before, byte),
                |root| tree_point(root, before, byte),
            )
        };
        let start_position = point(start_byte);
        let mut new_end_position = start_position;
        let mut after_cr = false;
        for text in &self.inserted {
            if root.is_some() {
                advance_rows(&mut new_end_position, text.bytes());
            } else {
                after_cr = advance(&mut new_end_position, text, after_cr);
            }
        }
        InputEdit {
            start_byte,
            old_end_byte,
            new_end_byte: start_byte + self.inserted.iter().map(|text| text.len()).sum::<usize>(),
            start_position,
            old_end_position: point(old_end_byte),
            new_end_position,
        }
    }
}

/// Tree-sitter's point of `byte`: from the start of the node holding it
/// or the end of the one just before it, the deepest such, on over the
/// bytes between, which are whitespace, a comment or part of a token.
fn tree_point(root: Node<'_>, text: &Rope, byte: usize) -> Point {
    let mut from = (0, Point::new(0, 0));
    let mut node = root;
    loop {
        if node.start_byte() > byte {
            break;
        }
        if node.end_byte() <= byte {
            from = (node.end_byte(), node.end_position());
            break;
        }
        from = (node.start_byte(), node.start_position());
        match node.first_child_for_byte(byte) {
            Some(child) if child.start_byte() <= byte => node = child,
            Some(child) => {
                if let Some(earlier) = child.prev_sibling() {
                    from = (earlier.end_byte(), earlier.end_position());
                }
                break;
            }
            None => break,
        }
    }
    let mut point = from.1;
    for chunk in text.byte_slice(from.0..byte).chunks() {
        advance_rows(&mut point, chunk.bytes());
    }
    point
}

/// Moves `point` past `bytes` as Tree-sitter's lexer does: only `\n`
/// starts a row.
fn advance_rows(point: &mut Point, bytes: impl Iterator<Item = u8>) {
    for byte in bytes {
        if byte == b'\n' {
            point.row += 1;
            point.column = 0;
        } else {
            point.column += 1;
        }
    }
}

fn point_at(text: &Rope, byte: usize) -> Point {
    let row = text.byte_to_line(byte);
    Point::new(row, byte - text.line_to_byte(row))
}

/// Moves `point` past `text`; `after_cr` says the text before ended in
/// `\r`, and the return value says the same of `text`.
fn advance(point: &mut Point, text: &str, mut after_cr: bool) -> bool {
    for byte in text.bytes() {
        match byte {
            b'\n' if after_cr => {}
            b'\n' | b'\r' => {
                point.row += 1;
                point.column = 0;
            }
            _ => point.column += 1,
        }
        after_cr = byte == b'\r';
    }
    after_cr
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::Edit;
    use tree_sitter::Node;

    use super::*;
    use crate::grammar::Grammar;
    use crate::parse::{Syntax, Tree, parse};

    fn edits(before: &str, list: Vec<Edit>) -> Vec<InputEdit> {
        let rope = Rope::from_str(before);
        let changes =
            ChangeSet::from_edits(rope.len_chars(), list).unwrap_or_else(|err| panic!("{err}"));
        input_edits(&changes, &rope, None)
    }

    fn edit(
        start: (usize, usize, usize),
        old: (usize, usize, usize),
        new: (usize, usize, usize),
    ) -> InputEdit {
        InputEdit {
            start_byte: start.0,
            old_end_byte: old.0,
            new_end_byte: new.0,
            start_position: Point::new(start.1, start.2),
            old_end_position: Point::new(old.1, old.2),
            new_end_position: Point::new(new.1, new.2),
        }
    }

    #[test]
    fn insert() {
        assert_eq!(
            edits("ab\ncd", vec![Edit::insert(4, "xy")]),
            [edit((4, 1, 1), (4, 1, 1), (6, 1, 3))]
        );
        assert_eq!(
            edits("ab", vec![Edit::insert(2, "\nz")]),
            [edit((2, 0, 2), (2, 0, 2), (4, 1, 1))]
        );
    }

    #[test]
    fn delete_across_lines() {
        assert_eq!(
            edits("ab\ncd\nef", vec![Edit::delete(1, 7)]),
            [edit((1, 0, 1), (7, 2, 1), (1, 0, 1))]
        );
    }

    #[test]
    fn replace_with_multibyte_columns() {
        assert_eq!(
            edits("é\nàb", vec![Edit::replace(3, 4, "ü€")]),
            [edit((5, 1, 2), (6, 1, 3), (10, 1, 7))]
        );
    }

    #[test]
    fn several_edits_come_last_first() {
        assert_eq!(
            edits(
                "one\ntwo\nthree",
                vec![
                    Edit::insert(0, "a\r\n"),
                    Edit::delete(4, 8),
                    Edit::replace(10, 13, "\rx")
                ]
            ),
            [
                edit((10, 2, 2), (13, 2, 5), (12, 3, 1)),
                edit((4, 1, 0), (8, 2, 0), (4, 1, 0)),
                edit((0, 0, 0), (0, 0, 0), (3, 1, 0)),
            ]
        );
    }

    #[test]
    fn identity_has_no_edits() {
        assert_eq!(edits("abc", Vec::new()), []);
    }

    #[test]
    fn line_breaks_advance_as_the_rope_counts_them() {
        for (text, end) in [
            ("a\r\nb", Point::new(1, 1)),
            ("a\rb", Point::new(1, 1)),
            ("\n\n", Point::new(2, 0)),
            ("\r\r\n", Point::new(2, 0)),
        ] {
            let mut point = Point::new(0, 0);
            advance(&mut point, text, false);
            assert_eq!(point, end, "{text:?}");
            let rope = Rope::from_str(text);
            assert_eq!(point_at(&rope, text.len()), end, "{text:?}");
        }
        let mut point = Point::new(0, 0);
        assert!(advance(&mut point, "a\r", false));
        assert!(!advance(&mut point, "\nb", true));
        assert_eq!(point, Point::new(1, 1));
    }

    const ITEMS: [&str; 12] = [
        "fn f() { let x = 1; }\n",
        "fn g(a: u8) -> u8 { a + 1 }\r\n",
        "struct S { a: u8, b: String }\n",
        "struct Point { é: u8 }\n",
        "// comment é\n",
        "/* block */\n",
        "const C: &str = \"é€\";\n",
        "use std::fmt;\n",
        "\r",
        "enum E { A, B(u8) }\n",
        "impl S { fn new() -> Self { Self { a: 0, b: String::new() } } }\n",
        "fn h() { println!(\"{}\", 1); }\n",
    ];

    fn source(items: &[usize]) -> String {
        items.iter().map(|&n| ITEMS[n]).collect()
    }

    /// The smallest edit turning `old` into `new`, at char offset `at`.
    fn diff(at: usize, old: &str, new: &str) -> Edit {
        let prefix = old
            .chars()
            .zip(new.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let (old_rest, new_rest): (Vec<char>, Vec<char>) = (
            old.chars().skip(prefix).collect(),
            new.chars().skip(prefix).collect(),
        );
        let suffix = old_rest
            .iter()
            .rev()
            .zip(new_rest.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let inserted: String = new_rest[..new_rest.len() - suffix].iter().collect();
        Edit::replace(at + prefix, at + old_rest.len() - suffix + prefix, inserted)
    }

    type Spot = (u16, usize, usize, Point, Point);

    fn nodes(tree: &Tree) -> Vec<Spot> {
        fn walk(node: Node<'_>, out: &mut Vec<Spot>) {
            out.push((
                node.kind_id(),
                node.start_byte(),
                node.end_byte(),
                node.start_position(),
                node.end_position(),
            ));
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk(child, out);
            }
        }
        let mut out = Vec::new();
        walk(tree.root.root_node(), &mut out);
        out
    }

    fn parsed(text: &Rope, old: Option<&Tree>) -> Tree {
        parse(Grammar::Rust, text, old).unwrap_or_else(|| panic!("no tree"))
    }

    fn lexer_point(text: &str, byte: usize) -> Point {
        let mut point = Point::new(0, 0);
        advance_rows(&mut point, text[..byte].bytes());
        point
    }

    /// The nodes whose points are not the ones Tree-sitter's lexer gives
    /// their bytes in `text`.
    fn wrong_points(tree: &Tree, text: &Rope) -> Vec<Spot> {
        let text = text.to_string();
        nodes(tree)
            .into_iter()
            .filter(|&(_, start, end, from, to)| {
                lexer_point(&text, start) != from || lexer_point(&text, end) != to
            })
            .collect()
    }

    fn pieces() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop::sample::select(vec![
                "a", "fn ", "x()", " ", "\n", "\r", "\r\n", "\"", "/*", "*/", "{", "}", ";", "//",
                "1", "é",
            ]),
            0..40,
        )
        .prop_map(|pieces| pieces.concat())
    }

    fn changes_of(text: &Rope, seeds: Vec<(usize, usize, Option<String>)>) -> ChangeSet {
        let len = text.len_chars();
        let mut spans: Vec<(usize, usize, Option<String>)> = seeds
            .into_iter()
            .map(|(at, del, text)| {
                let from = at % (len + 1);
                (from, (from + del).min(len), text)
            })
            .collect();
        spans.sort_by_key(|span| span.0);
        let mut list = Vec::new();
        let mut end = 0;
        for (from, to, text) in spans {
            if from < end {
                continue;
            }
            end = to;
            list.push(Edit::replace(from, to, text.unwrap_or_default()));
        }
        ChangeSet::from_edits(len, list).unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn points_after_a_lone_cr_count_newlines_only() {
        let before = Rope::from_str("\r*/\"fn fn */\n\" ");
        let tree = parsed(&before, None);
        let changes = ChangeSet::from_edits(before.len_chars(), [Edit::delete(0, 2)])
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            input_edits(&changes, &before, Some(&tree)),
            [edit((0, 0, 0), (2, 0, 2), (0, 0, 0))]
        );
        let before = Rope::from_str("a\rb\r\nc\rd");
        let tree = parsed(&before, None);
        let changes = ChangeSet::from_edits(
            before.len_chars(),
            [Edit::replace(2, 3, "x\ry\nz"), Edit::insert(8, "\r\n")],
        )
        .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            input_edits(&changes, &before, Some(&tree)),
            [
                edit((8, 1, 3), (8, 1, 3), (10, 2, 0)),
                edit((2, 0, 2), (3, 0, 3), (7, 1, 1)),
            ]
        );
    }

    #[test]
    fn points_before_the_first_token_and_after_the_last_count_from_the_text() {
        let before = Rope::from_str("\r\n\r fn a() {}\r\n\r\n");
        let tree = parsed(&before, None);
        let changes = ChangeSet::from_edits(
            before.len_chars(),
            [Edit::insert(3, "x"), Edit::insert(17, "y")],
        )
        .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            input_edits(&changes, &before, Some(&tree)),
            [
                edit((17, 3, 0), (17, 3, 0), (18, 3, 1)),
                edit((3, 1, 1), (3, 1, 1), (4, 1, 2)),
            ]
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn incremental_parse_equals_a_fresh_parse(
            items in prop::collection::vec(0..ITEMS.len(), 1..12),
            replacements in prop::collection::vec((any::<prop::sample::Index>(), 0..=ITEMS.len()), 1..4),
        ) {
            let mut after_items: Vec<Option<usize>> = items.iter().copied().map(Some).collect();
            for (index, with) in &replacements {
                let slot = index.index(after_items.len());
                after_items[slot] = (*with < ITEMS.len()).then_some(*with);
            }
            let mut list = Vec::new();
            let mut at = 0;
            for (old, new) in items.iter().zip(&after_items) {
                let old_text = ITEMS[*old];
                let new_text = new.map_or("", |n| ITEMS[n]);
                if old_text != new_text {
                    list.push(diff(at, old_text, new_text));
                }
                at += old_text.chars().count();
            }
            let before = Rope::from_str(&source(&items));
            let after_text: String = after_items.iter().flatten().map(|&n| ITEMS[n]).collect();
            let changes = ChangeSet::from_edits(before.len_chars(), list)
                .unwrap_or_else(|err| panic!("{err}"));
            let mut after = before.clone();
            changes.apply(&mut after).unwrap_or_else(|err| panic!("{err}"));
            prop_assert_eq!(after.to_string(), after_text);

            let mut syntax = Syntax::new(Grammar::Rust);
            syntax.set_tree(parsed(&before, None));
            syntax.edit(&input_edits(&changes, &before, syntax.tree()));
            let incremental = parsed(&after, syntax.tree());
            let fresh = parsed(&after, None);
            prop_assert!(!fresh.has_error(), "{}", fresh.to_sexp());
            prop_assert_eq!(incremental.to_sexp(), fresh.to_sexp());
            prop_assert_eq!(nodes(&incremental), nodes(&fresh));
        }

        #[test]
        fn edited_and_reparsed_trees_have_the_lexers_points(
            text in pieces(),
            seeds in prop::collection::vec((0usize..400, 0usize..4, prop::option::of(pieces())), 1..4),
        ) {
            let before = Rope::from_str(&text);
            let changes = changes_of(&before, seeds);
            let mut after = before.clone();
            changes.apply(&mut after).unwrap_or_else(|err| panic!("{err}"));
            let mut syntax = Syntax::new(Grammar::Rust);
            syntax.set_tree(parsed(&before, None));
            syntax.edit(&input_edits(&changes, &before, syntax.tree()));
            let edited = syntax.tree().unwrap_or_else(|| panic!("no tree"));
            prop_assert_eq!(wrong_points(edited, &after), Vec::<Spot>::new(), "{:?}", after.to_string());
            let reparsed = parsed(&after, Some(edited));
            prop_assert_eq!(wrong_points(&reparsed, &after), Vec::<Spot>::new(), "{:?}", after.to_string());
            let fresh = parsed(&after, None);
            if !fresh.has_error() {
                prop_assert_eq!(nodes(&reparsed), nodes(&fresh));
            }
        }
    }
}

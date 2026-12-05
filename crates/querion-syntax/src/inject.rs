use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use querion_core::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Parser, Point, Query, QueryCursor, Range};

use crate::grammar::{Grammar, QueryKind};

/// How deep injections nest: a layer at this depth injects no further.
pub(crate) const MAX_DEPTH: u8 = 4;

static KEY: AtomicU64 = AtomicU64::new(0);

/// Every byte, for a tree parsed without an old one.
const EVERYTHING: ops::Range<usize> = 0..usize::MAX;

/// The bound tree-sitter gives a range an edit deleted: its `u32::MAX`.
const GONE: usize = u32::MAX as usize;

const FULL: Range = Range {
    start_byte: 0,
    end_byte: usize::MAX,
    start_point: Point { row: 0, column: 0 },
    end_point: Point {
        row: usize::MAX,
        column: usize::MAX,
    },
};

/// The language names an injection may give and their grammars: the
/// languages' names first, then their file types; a name none of them
/// has resolves as a grammar's own name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanguageNames {
    names: Arc<[(String, Grammar)]>,
}

impl LanguageNames {
    /// The pairs in the order they are looked up in; names compare
    /// without case.
    #[must_use]
    pub fn new(names: impl IntoIterator<Item = (String, Grammar)>) -> Self {
        Self {
            names: names
                .into_iter()
                .map(|(name, grammar)| (name.to_lowercase(), grammar))
                .collect(),
        }
    }

    /// The grammar of an injection's language name; `None` for an empty
    /// or unknown one. A leading `.` is dropped: a Markdown fence may
    /// name its language as a class (```` ```{.python} ````).
    #[must_use]
    pub fn grammar(&self, name: &str) -> Option<Grammar> {
        let name = name.trim().trim_start_matches('.').to_lowercase();
        if name.is_empty() {
            return None;
        }
        self.names
            .iter()
            .find(|(known, _)| *known == name)
            .map(|&(_, grammar)| grammar)
            .or_else(|| Grammar::from_name(&name))
    }
}

/// A tree of an injected language over some ranges of the text.
#[derive(Debug, Clone)]
pub(crate) struct Layer {
    pub(crate) grammar: Grammar,
    pub(crate) tree: tree_sitter::Tree,
    /// Sorted and apart, kept in step with the text by `edit`.
    pub(crate) ranges: Vec<Range>,
    /// One for an injection into the document's own tree.
    pub(crate) depth: u8,
    /// The same for a layer and the layers reparsed from it.
    pub(crate) key: u64,
    /// The key of the layer it is injected into, `None` for the
    /// document's own tree.
    pub(crate) parent: Option<u64>,
    /// The pattern whose matches all go into this one layer.
    pub(crate) combined: Option<usize>,
    /// The bytes of the nodes its match captured: a change there may
    /// end the match.
    pub(crate) span: ops::Range<usize>,
    /// An edit since the parse deleted one of its ranges whole.
    pub(crate) emptied: bool,
}

impl Layer {
    /// Whether the edit moves it: one wholly before the edit stays.
    pub(crate) fn moves(&self, edit: &tree_sitter::InputEdit) -> bool {
        self.tree.root_node().end_byte().max(self.extent().end) >= edit.start_byte
    }

    pub(crate) fn edit(&mut self, edit: &tree_sitter::InputEdit) {
        self.tree.edit(edit);
        shift(&mut self.span, edit);
        let count = self.ranges.len();
        let from = self
            .ranges
            .partition_point(|range| range.end_byte < edit.start_byte);
        let mut kept = from;
        for at in from..count {
            let mut range = self.ranges[at];
            edit_range(&mut range, edit);
            if range.start_byte < range.end_byte && range.end_byte < GONE {
                self.ranges[kept] = range;
                kept += 1;
            }
        }
        self.ranges.truncate(kept);
        self.emptied |= kept < count;
    }

    /// The bytes from its first range's start to its last one's end.
    pub(crate) fn extent(&self) -> ops::Range<usize> {
        match (self.ranges.first(), self.ranges.last()) {
            (Some(first), Some(last)) => first.start_byte..last.end_byte,
            _ => 0..0,
        }
    }

    /// Whether one of its ranges holds all of `bytes`.
    pub(crate) fn holds(&self, bytes: &ops::Range<usize>) -> bool {
        let at = self
            .ranges
            .partition_point(|range| range.end_byte < bytes.end);
        self.ranges
            .get(at)
            .is_some_and(|range| range.start_byte <= bytes.start && bytes.end <= range.end_byte)
    }

    /// Its ranges that overlap `bytes`, cut to them; an empty `bytes`
    /// inside a range gives that empty range.
    pub(crate) fn clips(&self, bytes: &ops::Range<usize>) -> Vec<ops::Range<usize>> {
        let at = self
            .ranges
            .partition_point(|range| range.end_byte <= bytes.start);
        self.ranges[at..]
            .iter()
            .take_while(|range| range.start_byte < bytes.end)
            .map(|range| range.start_byte.max(bytes.start)..range.end_byte.min(bytes.end))
            .collect()
    }
}

/// Moves an included range with an edit as `Tree::edit` moves the tree's
/// own (`ts_range_edit`), so the two stay equal.
fn edit_range(range: &mut Range, edit: &tree_sitter::InputEdit) {
    let (old, new) = (edit.old_end_position, edit.new_end_position);
    let moved = |point: Point| {
        let past = if point.row > old.row {
            Point::new(point.row - old.row, point.column)
        } else {
            Point::new(0, point.column.saturating_sub(old.column))
        };
        if past.row > 0 {
            Point::new(new.row + past.row, past.column)
        } else {
            Point::new(new.row, new.column + past.column)
        }
    };
    if range.end_byte >= edit.old_end_byte {
        if range.end_byte < GONE {
            range.end_byte = edit.new_end_byte + (range.end_byte - edit.old_end_byte);
            range.end_point = moved(range.end_point);
            if range.end_byte < edit.new_end_byte {
                range.end_byte = GONE;
                range.end_point = FULL.end_point;
            }
        }
    } else if range.end_byte > edit.start_byte {
        range.end_byte = edit.start_byte;
        range.end_point = edit.start_position;
    }
    if range.start_byte >= edit.old_end_byte {
        range.start_byte = edit.new_end_byte + (range.start_byte - edit.old_end_byte);
        range.start_point = moved(range.start_point);
        if range.start_byte < edit.new_end_byte {
            range.start_byte = GONE;
            range.start_point = FULL.end_point;
        }
    } else if range.start_byte > edit.start_byte {
        range.start_byte = edit.start_byte;
        range.start_point = edit.start_position;
    }
}

/// Moves `range` with an edit applied after it was taken; a bound inside
/// the replaced bytes goes to the edge of the inserted ones that keeps
/// them covered.
pub(crate) fn shift(range: &mut ops::Range<usize>, edit: &tree_sitter::InputEdit) {
    let moved = |at: usize, inside: usize| {
        if at >= edit.old_end_byte {
            at - edit.old_end_byte + edit.new_end_byte
        } else if at > edit.start_byte {
            inside
        } else {
            at
        }
    };
    range.start = moved(range.start, edit.start_byte);
    range.end = moved(range.end, edit.new_end_byte);
}

/// The layers of the document's tree before a parse, edited to the
/// text, the bytes the edits wrote and what changed in its own tree.
pub(crate) struct Old<'a> {
    pub(crate) layers: &'a [Arc<Layer>],
    pub(crate) edits: &'a [ops::Range<usize>],
    /// The root's changed ranges against the new root.
    pub(crate) changed: &'a [ops::Range<usize>],
}

/// What a parse needs besides the text to parse one tree.
pub(crate) struct Parse<'a, 's> {
    pub(crate) parser: Parser,
    pub(crate) text: &'a Rope,
    pub(crate) names: &'a LanguageNames,
    pub(crate) stop: Option<&'s mut dyn FnMut() -> bool>,
    /// The stop said true.
    pub(crate) stopped: bool,
    /// The injections query of a grammar.
    pub(crate) queries: fn(Grammar) -> Option<&'static Query>,
}

/// A tree whose injections are still to be found.
struct Host {
    grammar: Grammar,
    tree: tree_sitter::Tree,
    ranges: Vec<Range>,
    depth: u8,
    key: Option<u64>,
    /// Whether the old tree had it, so its old layers may be kept.
    had: bool,
    /// The bytes whose injections may differ from the old tree's.
    dirty: Vec<ops::Range<usize>>,
}

impl Parse<'_, '_> {
    /// `grammar`'s tree of `ranges` (all the text when empty), reusing
    /// `old`; `None` when the parser gives up or the stop says true.
    pub(crate) fn tree(
        &mut self,
        grammar: Grammar,
        ranges: &[Range],
        old: Option<&tree_sitter::Tree>,
    ) -> Option<tree_sitter::Tree> {
        self.parser.set_language(&grammar.language()).ok()?;
        self.parser.set_included_ranges(ranges).ok()?;
        let text = self.text;
        let mut read = |byte: usize, _: Point| -> &[u8] {
            if byte >= text.len_bytes() {
                return &[];
            }
            let (chunk, start, _, _) = text.chunk_at_byte(byte);
            &chunk.as_bytes()[byte - start..]
        };
        let tree = match self.stop.as_deref_mut() {
            Some(stop) => {
                let stopped = &mut self.stopped;
                let mut progress = |_: &tree_sitter::ParseState| {
                    if stop() {
                        *stopped = true;
                        std::ops::ControlFlow::Break(())
                    } else {
                        std::ops::ControlFlow::Continue(())
                    }
                };
                let options = tree_sitter::ParseOptions::new().progress_callback(&mut progress);
                self.parser
                    .parse_with_options(&mut read, old, Some(options))
            }
            None => self.parser.parse_with_options(&mut read, old, None),
        };
        if tree.is_none() {
            self.parser.reset();
        }
        tree
    }

    fn should_stop(&mut self) -> bool {
        if let Some(stop) = self.stop.as_deref_mut()
            && stop()
        {
            self.stopped = true;
        }
        self.stopped
    }

    /// The layers injected into `root`, `grammar`'s tree, and into them
    /// in turn, each after the one it is injected into. With `old`, the
    /// injections query runs only over the bytes whose syntax changed or
    /// that an edit wrote: an old layer away from them is kept with its
    /// own layers, one near them is reparsed from its old tree when an
    /// injection of its grammar overlaps it, and a combined layer keeps
    /// its ranges away from them. `None` once the stop says true.
    pub(crate) fn layers(
        &mut self,
        grammar: Grammar,
        root: &tree_sitter::Tree,
        old: Option<&Old<'_>>,
    ) -> Option<Vec<Arc<Layer>>> {
        let (old_layers, edits) = old.map_or((&[][..], &[][..]), |old| (old.layers, old.edits));
        let family = Family::new(old_layers);
        let mut layers: Vec<Arc<Layer>> = Vec::new();
        let mut hosts = VecDeque::from([Host {
            grammar,
            tree: root.clone(),
            ranges: vec![FULL],
            depth: 0,
            key: None,
            had: old.is_some(),
            dirty: old.map_or_else(
                || vec![EVERYTHING],
                |old| dirty(old.changed.iter().cloned(), edits),
            ),
        }]);
        while let Some(host) = hosts.pop_front() {
            let kids = family.kids(&host);
            if host.depth >= MAX_DEPTH {
                continue;
            }
            let Some(query) = (self.queries)(host.grammar) else {
                continue;
            };
            let found = search(query, &host, &family, kids, self.text, self.names);
            for (injected, content, combined, span, previous) in
                family.sort(&host, kids, found, &mut layers)
            {
                if self.should_stop() {
                    return None;
                }
                let reused = previous;
                let base = reused.map(|layer| touched_before_new_ranges(layer, &content));
                let Some(parsed) = self.tree(injected, &content, base.as_ref()) else {
                    if self.stopped {
                        return None;
                    }
                    continue;
                };
                let key =
                    previous.map_or_else(|| KEY.fetch_add(1, Ordering::Relaxed), |layer| layer.key);
                let dirty = reused.map_or_else(
                    || vec![EVERYTHING],
                    |layer| {
                        let changed = layer.tree.changed_ranges(&parsed);
                        dirty(changed.map(|range| range.start_byte..range.end_byte), edits)
                    },
                );
                hosts.push_back(Host {
                    grammar: injected,
                    tree: parsed.clone(),
                    ranges: content.clone(),
                    depth: host.depth + 1,
                    key: Some(key),
                    had: previous.is_some(),
                    dirty,
                });
                layers.push(Arc::new(Layer {
                    grammar: injected,
                    tree: parsed,
                    ranges: content,
                    depth: host.depth + 1,
                    key,
                    parent: host.key,
                    combined,
                    span,
                    emptied: false,
                }));
            }
        }
        layers.sort_by_key(|layer| layer.depth);
        Some(layers)
    }
}

impl Host {
    /// Whether one of its ranges holds all of `range`.
    fn holds(&self, range: &Range) -> bool {
        let at = self
            .ranges
            .partition_point(|outer| outer.end_byte < range.end_byte);
        self.ranges.get(at).is_some_and(|outer| {
            outer.start_byte <= range.start_byte && range.end_byte <= outer.end_byte
        })
    }
}

/// The old layers by the key of the layer they are injected into.
struct Family<'a> {
    old: &'a [Arc<Layer>],
    children: HashMap<Option<u64>, Vec<usize>>,
}

impl<'a> Family<'a> {
    fn new(old: &'a [Arc<Layer>]) -> Self {
        let mut children: HashMap<Option<u64>, Vec<usize>> = HashMap::new();
        for (at, layer) in old.iter().enumerate() {
            children.entry(layer.parent).or_default().push(at);
        }
        Self { old, children }
    }

    /// The old layers injected into the host's old tree.
    fn kids(&self, host: &Host) -> &[usize] {
        if host.had {
            self.children.get(&host.key).map_or(&[], Vec::as_slice)
        } else {
            &[]
        }
    }

    /// Keeps an old layer and the layers injected into it as they are,
    /// but for those whose bytes were all deleted.
    fn keep(&self, layer: &Arc<Layer>, out: &mut Vec<Arc<Layer>>) {
        if layer.ranges.is_empty() {
            return;
        }
        out.push(Arc::clone(layer));
        for &at in self
            .children
            .get(&Some(layer.key))
            .map_or(&[][..], Vec::as_slice)
        {
            self.keep(&self.old[at], out);
        }
    }

    /// Keeps the host's old layers the injections found leave alone and
    /// gives the layers to parse: combined ones with their kept and new
    /// ranges, single ones with the old layer each reparses.
    fn sort(
        &self,
        host: &Host,
        kids: &[usize],
        found: Injections,
        out: &mut Vec<Arc<Layer>>,
    ) -> Vec<Pending<'a>> {
        let mut candidates: Vec<&'a Layer> = Vec::new();
        let mut pending: Vec<Pending<'a>> = Vec::new();
        let mut handled: Vec<(usize, Grammar)> = Vec::new();
        for &at in kids {
            let kid = &self.old[at];
            if kid.ranges.is_empty() {
                continue;
            }
            let Some(pattern) = kid.combined else {
                if kid.emptied
                    || found.claims_any(&kid.ranges)
                    || found.touches(&kid.span)
                    || !kid.ranges.iter().all(|range| host.holds(range))
                {
                    candidates.push(kid);
                } else {
                    self.keep(kid, out);
                }
                continue;
            };
            handled.push((pattern, kid.grammar));
            let added = found
                .combined
                .iter()
                .find(|(other, grammar, _)| *other == pattern && *grammar == kid.grammar);
            let mut ranges: Vec<Range> = kid
                .ranges
                .iter()
                .copied()
                .filter(|range| host.holds(range) && !found.claims_any(std::slice::from_ref(range)))
                .collect();
            if added.is_none() && ranges.len() == kid.ranges.len() && !kid.emptied {
                self.keep(kid, out);
                continue;
            }
            if let Some((_, _, more)) = added {
                ranges.extend(more);
                ranges.sort_by_key(|range| range.start_byte);
            }
            if !ranges.is_empty() {
                let span = span_of(&ranges);
                pending.push((kid.grammar, ranges, Some(pattern), span, Some(kid)));
            }
        }
        for (pattern, injected, ranges) in &found.combined {
            if !handled.contains(&(*pattern, *injected)) {
                pending.push((
                    *injected,
                    ranges.clone(),
                    Some(*pattern),
                    span_of(ranges),
                    None,
                ));
            }
        }
        for (injected, content, span) in found.single {
            let reused = candidates
                .iter()
                .position(|kid| kid.grammar == injected && overlap(&kid.ranges, &content))
                .map(|at| candidates.swap_remove(at));
            pending.push((injected, content, None, span, reused));
        }
        pending
    }
}

/// The host's injections over its dirty bytes, grown by the ranges of
/// its old layers the matches touch until nothing more is found.
fn search(
    query: &Query,
    host: &Host,
    family: &Family<'_>,
    kids: &[usize],
    text: &Rope,
    names: &LanguageNames,
) -> Injections {
    let mut area = host.dirty.clone();
    loop {
        if area.is_empty() {
            return Injections::default();
        }
        let found = injections(
            query,
            host.tree.root_node(),
            &host.ranges,
            &area,
            text,
            names,
        );
        let grow: Vec<ops::Range<usize>> = kids
            .iter()
            .flat_map(|&at| {
                let kid = &family.old[at];
                let whole = kid.combined.is_none()
                    && (found.touches(&kid.span)
                        || found.claims_any(&kid.ranges)
                        || !kid.ranges.iter().all(|range| host.holds(range)));
                let found = &found;
                kid.ranges
                    .iter()
                    .filter(move |range| {
                        whole
                            || found.touches(&(range.start_byte..range.end_byte))
                            || !host.holds(range)
                    })
                    .map(|range| range.start_byte..range.end_byte)
                    .chain(whole.then(|| kid.span.clone()))
            })
            .filter(|range| {
                !range.is_empty()
                    && !area
                        .iter()
                        .any(|done| done.start <= range.start && range.end <= done.end)
            })
            .collect();
        if grow.is_empty() {
            return found;
        }
        area = dirty(std::iter::empty(), &[area, grow].concat());
    }
}

/// A layer to parse: its grammar, ranges, combined pattern, match span
/// and the old layer it reparses.
type Pending<'a> = (
    Grammar,
    Vec<Range>,
    Option<usize>,
    ops::Range<usize>,
    Option<&'a Layer>,
);

fn span_of(ranges: &[Range]) -> ops::Range<usize> {
    match (ranges.first(), ranges.last()) {
        (Some(first), Some(last)) => first.start_byte..last.end_byte,
        _ => 0..0,
    }
}

/// The old layer's tree to reparse `ranges` from. Tree-sitter neither
/// lexes again a token just before a range the old tree lacked, though
/// it may now run on into that range, nor drops a token of a range the
/// new ranges lack when the edits left it empty; an edit over the gap
/// before each such range that changes no byte makes it do both.
fn touched_before_new_ranges(layer: &Layer, ranges: &[Range]) -> tree_sitter::Tree {
    let mut tree = layer.tree.clone();
    if layer.ranges == ranges && !layer.emptied {
        return tree;
    }
    let old = layer.tree.included_ranges();
    let has = |list: &[Range], range: &Range| {
        list.binary_search_by_key(&range.start_byte, |other| other.start_byte)
            .is_ok_and(|at| list[at] == *range)
    };
    let mut touch = |from: (usize, Point), to: (usize, Point)| {
        if from.0 < to.0 {
            tree.edit(&tree_sitter::InputEdit {
                start_byte: from.0,
                old_end_byte: to.0,
                new_end_byte: to.0,
                start_position: from.1,
                old_end_position: to.1,
                new_end_position: to.1,
            });
        }
    };
    for pair in ranges.windows(2) {
        if !has(&old, &pair[1]) {
            touch(
                (pair[0].end_byte, pair[0].end_point),
                (pair[1].start_byte, pair[1].start_point),
            );
        }
    }
    for gone in old
        .iter()
        .filter(|range| range.end_byte < GONE && range.start_byte < GONE && !has(ranges, range))
    {
        let before = ranges[..ranges.partition_point(|range| range.end_byte <= gone.start_byte)]
            .last()
            .map_or((gone.start_byte, gone.start_point), |range| {
                (range.end_byte, range.end_point)
            });
        let end = gone.end_byte.max(gone.start_byte + 1);
        touch(before, (end, gone.end_point));
    }
    tree
}

/// The changed ranges and the bytes the edits wrote, sorted and apart.
fn dirty(
    changed: impl Iterator<Item = ops::Range<usize>>,
    edits: &[ops::Range<usize>],
) -> Vec<ops::Range<usize>> {
    let mut all: Vec<ops::Range<usize>> = changed.chain(edits.iter().cloned()).collect();
    all.sort_unstable_by_key(|range| (range.start, range.end));
    let mut merged: Vec<ops::Range<usize>> = Vec::with_capacity(all.len());
    for range in all {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// Whether two sorted lists of ranges share a byte.
fn overlap(a: &[Range], b: &[Range]) -> bool {
    let (mut i, mut j) = (0, 0);
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        if x.start_byte < y.end_byte && y.start_byte < x.end_byte {
            return true;
        }
        if x.end_byte <= y.end_byte {
            i += 1;
        } else {
            j += 1;
        }
    }
    false
}

/// One injection a query found before its ranges are cut.
struct Found<'tree> {
    pattern: usize,
    grammar: Option<Grammar>,
    nodes: Vec<Node<'tree>>,
    children: Children,
    /// The bytes of every node the match captured.
    span: ops::Range<usize>,
}

impl<'tree> Found<'tree> {
    /// The injection of one match and whether its pattern is combined;
    /// `None` without a content node.
    fn of(
        query: &Query,
        found: &tree_sitter::QueryMatch<'_, 'tree>,
        content: u32,
        language: Option<u32>,
        text: &Rope,
        names: &LanguageNames,
    ) -> Option<(Self, bool)> {
        let settings = query.property_settings(found.pattern_index);
        let setting = |key: &str| settings.iter().find(|property| &*property.key == key);
        let nodes: Vec<Node<'tree>> = found
            .captures()
            .iter()
            .filter(|capture| capture.index == content)
            .map(|capture| capture.node)
            .collect();
        if nodes.is_empty() {
            return None;
        }
        let name = found
            .captures()
            .iter()
            .find(|capture| Some(capture.index) == language)
            .and_then(|capture| text.get_byte_slice(capture.node.byte_range()))
            .map(|slice| slice.to_string())
            .or_else(|| {
                setting("injection.language")
                    .map(|property| property.value.as_deref().unwrap_or_default().to_owned())
            })
            .unwrap_or_default();
        let span = found
            .captures()
            .iter()
            .map(|capture| capture.node.byte_range())
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
            .unwrap_or_default();
        let one = Self {
            pattern: found.pattern_index,
            grammar: names.grammar(&name),
            nodes,
            children: if setting("injection.include-children").is_some() {
                Children::All
            } else if setting("injection.include-unnamed-children").is_some() {
                Children::Unnamed
            } else {
                Children::None
            },
            span,
        };
        Some((one, setting("injection.combined").is_some()))
    }
}

/// Which children of a content node its injection keeps.
#[derive(Clone, Copy)]
enum Children {
    All,
    /// The anonymous ones: tokens of the host's grammar inside the text,
    /// such as the words of a Markdown paragraph.
    Unnamed,
    None,
}

/// What an injections query found over some bytes of a tree.
#[derive(Default)]
struct Injections {
    /// One layer each with its match's span, sorted by start.
    single: Vec<(Grammar, Vec<Range>, ops::Range<usize>)>,
    /// A combined pattern's grammar and the ranges of its matches here.
    combined: Vec<(usize, Grammar, Vec<Range>)>,
    /// The bytes searched and every content node matched, resolved or
    /// not: an old layer touching them is found again or dropped.
    claims: Vec<ops::Range<usize>>,
}

impl Injections {
    /// Whether a claim shares a byte with `range`.
    fn touches(&self, range: &ops::Range<usize>) -> bool {
        self.claims
            .iter()
            .any(|claim| claim.start < range.end && range.start < claim.end)
    }

    fn claims_any(&self, ranges: &[Range]) -> bool {
        ranges
            .iter()
            .any(|range| self.touches(&(range.start_byte..range.end_byte)))
    }
}

/// The injections query of `grammar`.
pub(crate) fn query(grammar: Grammar) -> Option<&'static Query> {
    grammar
        .query(QueryKind::Injections)
        .ok()
        .filter(|query| query.pattern_count() > 0)
}

/// The languages an injections query puts into the tree at `root`, whose
/// ranges are `host`, from the matches over `bytes`, with the ranges each
/// covers. The matches of one combined pattern are one injection; else
/// for one content node the later pattern wins, and one whose language
/// does not resolve leaves the node out.
fn injections(
    query: &Query,
    root: Node<'_>,
    host: &[Range],
    bytes: &[ops::Range<usize>],
    text: &Rope,
    names: &LanguageNames,
) -> Injections {
    let mut out = Injections::default();
    let Some(content) = query.capture_index_for_name("injection.content") else {
        return out;
    };
    let language = query.capture_index_for_name("injection.language");
    let source = |node: Node<'_>| {
        text.get_byte_slice(node.byte_range())
            .into_iter()
            .flat_map(|slice| slice.chunks())
            .map(str::as_bytes)
    };
    let extent = match (host.first(), host.last()) {
        (Some(first), Some(last)) => first.start_byte..last.end_byte.min(text.len_bytes()),
        _ => return out,
    };
    let mut combined: BTreeMap<usize, Found<'_>> = BTreeMap::new();
    let mut single: Vec<Found<'_>> = Vec::new();
    let mut index: HashMap<usize, usize> = HashMap::new();
    let mut cursor = QueryCursor::new();
    for range in bytes {
        let range = range.start.max(extent.start)..range.end.min(extent.end);
        if range.start > range.end || (range.is_empty() && range.start != extent.end) {
            continue;
        }
        out.claims.push(range.clone());
        cursor.set_byte_range(range);
        let mut matches = cursor.matches(query, root, source);
        while let Some(found) = matches.next() {
            let Some((one, joined)) = Found::of(query, found, content, language, text, names)
            else {
                continue;
            };
            out.claims.extend(one.nodes.iter().map(Node::byte_range));
            if joined {
                if one.grammar.is_some() {
                    combined
                        .entry(one.pattern)
                        .and_modify(|kept| kept.nodes.extend(&one.nodes))
                        .or_insert(one);
                }
            } else {
                match index.entry(one.nodes[0].id()) {
                    Entry::Occupied(at) => {
                        let kept = &mut single[*at.get()];
                        if one.pattern >= kept.pattern {
                            *kept = one;
                        }
                    }
                    Entry::Vacant(free) => {
                        free.insert(single.len());
                        single.push(one);
                    }
                }
            }
        }
    }
    let mut cut = |mut found: Found<'_>| {
        found.nodes.sort_by_key(Node::start_byte);
        found.nodes.dedup_by_key(|node| node.id());
        let ranges = intersect(host, &found.nodes, found.children);
        (!ranges.is_empty()).then_some((found.pattern, found.grammar, ranges, found.span))
    };
    out.single = single
        .into_iter()
        .filter_map(&mut cut)
        .filter_map(|(_, grammar, ranges, span)| Some((grammar?, ranges, span)))
        .collect();
    out.single
        .sort_by_key(|(_, ranges, _)| ranges[0].start_byte);
    out.combined = combined
        .into_values()
        .filter_map(&mut cut)
        .filter_map(|(pattern, grammar, ranges, _)| Some((pattern, grammar?, ranges)))
        .collect();
    out.claims.sort_unstable_by_key(|range| range.start);
    out
}

/// The ranges of `nodes` without the children `keep` leaves out,
/// inside `host`; as `tree-sitter-highlight` cuts them.
fn intersect(host: &[Range], nodes: &[Node<'_>], keep: Children) -> Vec<Range> {
    let mut result = Vec::new();
    let mut hosts = host.iter();
    let Some(mut parent) = hosts.next() else {
        return result;
    };
    for node in nodes {
        let mut cursor = node.walk();
        let mut preceding = Range {
            start_byte: 0,
            start_point: Point::new(0, 0),
            end_byte: node.start_byte(),
            end_point: node.start_position(),
        };
        let following = Range {
            start_byte: node.end_byte(),
            start_point: node.end_position(),
            end_byte: usize::MAX,
            end_point: Point::new(usize::MAX, usize::MAX),
        };
        let children: Vec<Range> = node
            .children(&mut cursor)
            .filter(|child| match keep {
                Children::All => false,
                Children::Unnamed => child.is_named(),
                Children::None => true,
            })
            .map(|child| child.range())
            .collect();
        for excluded in children.into_iter().chain([following]) {
            let mut range = Range {
                start_byte: preceding.end_byte,
                start_point: preceding.end_point,
                end_byte: excluded.start_byte,
                end_point: excluded.start_point,
            };
            preceding = excluded;
            if range.end_byte < range.start_byte {
                continue;
            }
            while parent.start_byte <= range.end_byte {
                if parent.end_byte > range.start_byte {
                    if range.start_byte < parent.start_byte {
                        range.start_byte = parent.start_byte;
                        range.start_point = parent.start_point;
                    }
                    if parent.end_byte < range.end_byte {
                        if range.start_byte < parent.end_byte {
                            result.push(Range {
                                end_byte: parent.end_byte,
                                end_point: parent.end_point,
                                ..range
                            });
                        }
                        range.start_byte = parent.end_byte;
                        range.start_point = parent.end_point;
                    } else {
                        if range.start_byte < range.end_byte {
                            result.push(range);
                        }
                        break;
                    }
                }
                match hosts.next() {
                    Some(next) => parent = next,
                    None => return result,
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_names_go_by_name_then_grammar() {
        let names = LanguageNames::new([
            ("conf".to_owned(), Grammar::Toml),
            ("js".to_owned(), Grammar::Json),
            ("JS".to_owned(), Grammar::Sql),
        ]);
        assert_eq!(names.grammar("Conf"), Some(Grammar::Toml));
        assert_eq!(names.grammar("js"), Some(Grammar::Json));
        assert_eq!(names.grammar(" sql "), Some(Grammar::Sql));
        assert_eq!(names.grammar(""), None);
        assert_eq!(names.grammar("cobol"), None);
        assert_eq!(
            LanguageNames::default().grammar("json"),
            Some(Grammar::Json)
        );
    }

    #[test]
    fn a_leading_dot_in_a_language_name_is_dropped() {
        let names = LanguageNames::default();
        assert_eq!(names.grammar(".sql"), Some(Grammar::Sql));
        assert_eq!(names.grammar(" .Toml "), Some(Grammar::Toml));
        assert_eq!(names.grammar("."), None);
    }
}

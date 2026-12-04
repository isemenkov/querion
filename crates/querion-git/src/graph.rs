use std::collections::{HashMap, HashSet, VecDeque};

use crate::{Commit, ObjectId, RefKind};

/// Lanes a row may use.
pub const LANE_CAP: usize = 12;
/// Rows a lane may pass without a commit before it is cut.
pub const CUT_ROWS: u32 = 64;
/// Color indices: 0 for `HEAD`'s branch, 1 to 7 for the others.
pub const COLORS: u8 = 8;
/// Rows above its commit where a cut line comes back; also the rows
/// `push` holds back, since they may still change.
pub const UP_ROWS: usize = 2;

const JOIN: u32 = 1 << 31;
const NONE: u32 = u32::MAX;

/// One commit's row of the graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Lane of the dot.
    pub lane: u8,
    pub color: u8,
    pub kind: RowKind,
    pub segments: Vec<Segment>,
    pub cuts: Vec<Cut>,
}

impl Row {
    fn shrunk(mut self) -> Self {
        self.segments.shrink_to_fit();
        self.cuts.shrink_to_fit();
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Normal,
    Merge,
    /// `HEAD` points here, merge or not.
    Head,
}

/// A line within a row: straight for equal lanes, an S-curve otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub from_lane: u8,
    pub to_lane: u8,
    pub color: u8,
    pub half: Half,
    pub edge: Edge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    /// From the top of the row at `from_lane` to its middle at `to_lane`.
    Top,
    /// From the middle at `from_lane` to the bottom at `to_lane`.
    Bottom,
    /// Top to bottom; `from_lane == to_lane`.
    Through,
}

/// An arrow where a long line is cut, or the end of a line whose commit
/// is not in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    pub lane: u8,
    pub color: u8,
    pub kind: CutKind,
    pub edge: Edge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutKind {
    /// The line leaves the middle of the row downward and ends in an
    /// arrow within the row.
    Down,
    /// The line starts at an arrow within the row and reaches its middle:
    /// it goes on below, or into the dot when `lane` is the dot's.
    Up,
    /// The line leaving the bottom of the row fades out: its commit is
    /// not in the log.
    Fade,
}

/// The parent edges a line carries, for `RowSet::contains_edge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Edge(u32);

impl Edge {
    fn leaf(row: u32) -> Self {
        Self(row)
    }
}

/// Rows and lines of the ancestry of one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowSet {
    rows: Vec<bool>,
    joins: Vec<bool>,
}

impl RowSet {
    #[must_use]
    pub fn contains(&self, row: u32) -> bool {
        self.rows.get(row as usize).copied().unwrap_or(false)
    }

    /// Whether a line carries an edge from a row of the set.
    #[must_use]
    pub fn contains_edge(&self, edge: Edge) -> bool {
        if edge.0 & JOIN == 0 {
            self.contains(edge.0)
        } else {
            self.joins
                .get((edge.0 & !JOIN) as usize)
                .copied()
                .unwrap_or(false)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trunk {
    Waiting,
    Running,
    Ended,
}

#[derive(Debug, Clone)]
struct Lane {
    target: ObjectId,
    color: u8,
    edge: Edge,
    idle: u32,
}

#[derive(Debug, Clone, Copy)]
struct Parked {
    edge: Edge,
    color: u8,
    cut_row: u32,
    trunk: bool,
}

/// Lays out commits given children before parents, batch by batch.
#[derive(Debug)]
pub struct Graph {
    head_chain: HashSet<ObjectId>,
    trunk: Trunk,
    lanes: Vec<Option<Lane>>,
    parked: HashMap<ObjectId, Vec<Parked>>,
    held: VecDeque<Row>,
    rows: u32,
    parent_start: Vec<u32>,
    parent_rows: Vec<u32>,
    joins: Vec<(Edge, Edge)>,
}

impl Graph {
    /// `head_chain`: the first-parent chain of `HEAD` (`HEAD_CHAIN_ARGS`),
    /// kept in lane 0; it may come later through `extend_head_chain`, but
    /// before the commits it covers. Empty when there is no `HEAD`.
    #[must_use]
    pub fn new(head_chain: impl IntoIterator<Item = ObjectId>) -> Self {
        let mut graph = Self {
            head_chain: HashSet::new(),
            trunk: Trunk::Waiting,
            lanes: Vec::new(),
            parked: HashMap::new(),
            held: VecDeque::new(),
            rows: 0,
            parent_start: vec![0],
            parent_rows: Vec::new(),
            joins: Vec::new(),
        };
        graph.extend_head_chain(head_chain);
        graph
    }

    /// Only the chain's first commit in the log matters: from there lane
    /// 0 follows first parents, so ids after it are dropped.
    pub fn extend_head_chain(&mut self, ids: impl IntoIterator<Item = ObjectId>) {
        if self.trunk == Trunk::Waiting {
            self.head_chain.extend(ids);
        }
    }

    /// The rows of `commits` and of earlier ones, all but the last
    /// `UP_ROWS` laid out so far, which `finish` or a later push returns.
    pub fn push(&mut self, commits: &[Commit]) -> Vec<Row> {
        let mut out = Vec::new();
        for commit in commits {
            self.lay(commit);
            if self.held.len() > UP_ROWS {
                out.extend(self.held.pop_front().map(Row::shrunk));
            }
        }
        out
    }

    /// The rows held back, after the log's last commit; lines still
    /// waiting for a commit fade out below the last row.
    pub fn finish(&mut self) -> Vec<Row> {
        if let Some(last) = self.held.back_mut() {
            for (lane, state) in self.lanes.iter().enumerate() {
                if let Some(state) = state {
                    last.cuts.push(Cut {
                        lane: lane_u8(lane),
                        color: state.color,
                        kind: CutKind::Fade,
                        edge: state.edge,
                    });
                }
            }
        }
        self.lanes.clear();
        self.held.drain(..).map(Row::shrunk).collect()
    }

    /// Rows laid out so far, held ones included.
    #[must_use]
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// `row` and every row it reaches through parents of any order, among
    /// the rows laid out so far; and the lines carrying their edges.
    #[must_use]
    pub fn ancestors(&self, row: u32) -> RowSet {
        let count = self.rows as usize;
        let mut rows = vec![false; count];
        let start = row as usize;
        if start < count {
            rows[start] = true;
            for child in start..count {
                if rows[child] {
                    for &parent in self.parents_of(child) {
                        if parent != NONE {
                            rows[parent as usize] = true;
                        }
                    }
                }
            }
        }
        let mut set = RowSet {
            rows,
            joins: Vec::with_capacity(self.joins.len()),
        };
        for &(first, second) in &self.joins {
            let joined = set.contains_edge(first) || set.contains_edge(second);
            set.joins.push(joined);
        }
        set
    }

    fn parents_of(&self, row: usize) -> &[u32] {
        &self.parent_rows[self.parent_start[row] as usize..self.parent_start[row + 1] as usize]
    }

    fn lay(&mut self, commit: &Commit) {
        let row = self.rows;
        let mut parents: Vec<&ObjectId> = Vec::with_capacity(commit.parents.len());
        for parent in &commit.parents {
            if !parents.contains(&parent) {
                parents.push(parent);
            }
        }
        self.parent_rows
            .extend(std::iter::repeat_n(NONE, parents.len()));
        self.parent_start.push(len_u32(self.parent_rows.len()));

        let mut parked = self.parked.remove(&commit.id).unwrap_or_default();
        parked.sort_by_key(|parked| !parked.trunk);
        let (dot, color) = self.place(commit, &parked, row);
        let active_before: Vec<bool> = (0..LANE_CAP)
            .map(|lane| self.lanes.get(lane).is_some_and(Option::is_some))
            .collect();
        let mut draft = Draft {
            row,
            dot,
            color,
            segments: Vec::new(),
            cuts: Vec::new(),
        };
        let mut ending: Vec<Edge> = parked.iter().map(|parked| parked.edge).collect();
        let just_cut = self.pass_lanes(&commit.id, &mut draft, &mut ending);
        self.add_parents(&parents, &just_cut, &mut draft);
        self.come_back(&parked, &active_before, &mut draft);
        self.resolve(&ending, row);
        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        let kind = if commit.is_head() {
            RowKind::Head
        } else if parents.len() > 1 {
            RowKind::Merge
        } else {
            RowKind::Normal
        };
        self.held.push_back(Row {
            lane: lane_u8(dot),
            color,
            kind,
            segments: draft.segments,
            cuts: draft.cuts,
        });
        self.rows += 1;
    }

    /// The dot's lane and color: lane 0 on the trunk, else the leftmost
    /// lane waiting for it, else a free one.
    fn place(&mut self, commit: &Commit, parked: &[Parked], row: u32) -> (usize, u8) {
        let on_trunk = parked.iter().any(|parked| parked.trunk)
            || (self.trunk == Trunk::Waiting
                && self.head_chain.contains(&commit.id)
                && self.lanes.first().is_none_or(Option::is_none));
        if on_trunk {
            if self.trunk == Trunk::Waiting {
                self.trunk = Trunk::Running;
                self.head_chain = HashSet::new();
            }
            return (0, 0);
        }
        if let Some(&first) = self.lanes_waiting(&commit.id).first() {
            return (
                first,
                self.lanes[first].as_ref().map_or(0, |lane| lane.color),
            );
        }
        let lane = match self.free_lane(&[]) {
            Some(lane) => lane,
            None => self.evict(row),
        };
        let color = parked
            .first()
            .map_or_else(|| tip_color(commit, lane), |parked| parked.color);
        (lane, color)
    }

    /// Top halves of the lanes ending at the dot, through lines for the
    /// others, and cuts of those idle too long; the cut lanes.
    fn pass_lanes(
        &mut self,
        id: &ObjectId,
        draft: &mut Draft,
        ending: &mut Vec<Edge>,
    ) -> Vec<usize> {
        let mut just_cut = Vec::new();
        for lane in 0..self.lanes.len() {
            let Some(state) = self.lanes[lane].as_mut() else {
                continue;
            };
            if &state.target == id {
                draft.segment(lane, draft.dot, state.color, Half::Top, state.edge);
                ending.push(state.edge);
                self.lanes[lane] = None;
                continue;
            }
            state.idle += 1;
            if state.idle < CUT_ROWS {
                draft.segment(lane, lane, state.color, Half::Through, state.edge);
                continue;
            }
            draft.segment(lane, lane, state.color, Half::Top, state.edge);
            draft.cut(lane, state.color, CutKind::Down, state.edge);
            let trunk = lane == 0 && self.trunk == Trunk::Running;
            if let Some(state) = self.lanes[lane].take() {
                self.park(state.target, state.edge, state.color, draft.row, trunk);
            }
            just_cut.push(lane);
        }
        just_cut
    }

    /// The first parent continues the dot's lane; each other one joins
    /// the lane waiting for it, else forks to a free lane, else is cut.
    fn add_parents(&mut self, parents: &[&ObjectId], just_cut: &[usize], draft: &mut Draft) {
        let (row, dot, color) = (draft.row, draft.dot, draft.color);
        let leaf = Edge::leaf(row);
        if let Some(first) = parents.first() {
            self.set_lane(
                dot,
                Lane {
                    target: (*first).clone(),
                    color,
                    edge: leaf,
                    idle: 0,
                },
            );
            draft.segment(dot, dot, color, Half::Bottom, leaf);
        } else if dot == 0 && self.trunk == Trunk::Running {
            self.trunk = Trunk::Ended;
        }
        for &parent in parents.iter().skip(1) {
            if let Some(&lane) = self.lanes_waiting(parent).first() {
                if let Some(state) = self.lanes[lane].as_mut() {
                    draft.segment(dot, lane, state.color, Half::Bottom, leaf);
                    self.joins.push((state.edge, leaf));
                    state.edge = Edge(JOIN | len_u32(self.joins.len() - 1));
                }
                continue;
            }
            let lane = if self.parked.contains_key(parent) {
                None
            } else {
                self.free_lane(just_cut)
            };
            if let Some(lane) = lane {
                let lane_color = lane_color(lane);
                self.set_lane(
                    lane,
                    Lane {
                        target: parent.clone(),
                        color: lane_color,
                        edge: leaf,
                        idle: 0,
                    },
                );
                draft.segment(dot, lane, lane_color, Half::Bottom, leaf);
            } else {
                draft.cut(dot, color, CutKind::Down, leaf);
                self.park(parent.clone(), leaf, color, row, false);
            }
        }
    }

    /// Cut lines of this commit come back `UP_ROWS` rows above it, or
    /// with an arrow into the dot when no lane is free there.
    fn come_back(&mut self, parked: &[Parked], active_before: &[bool], draft: &mut Draft) {
        let mut taken = Vec::new();
        for parked in parked {
            match self.up_lane(draft.row, draft.dot, parked, active_before, &taken) {
                Some(lane) => {
                    taken.push(lane);
                    self.draw_up(lane, parked);
                    draft.segment(lane, draft.dot, parked.color, Half::Top, parked.edge);
                }
                None => draft.cut(draft.dot, parked.color, CutKind::Up, parked.edge),
            }
        }
    }

    fn lanes_waiting(&self, id: &ObjectId) -> Vec<usize> {
        self.lanes
            .iter()
            .enumerate()
            .filter(|(_, lane)| lane.as_ref().is_some_and(|lane| &lane.target == id))
            .map(|(lane, _)| lane)
            .collect()
    }

    fn set_lane(&mut self, lane: usize, state: Lane) {
        if self.lanes.len() <= lane {
            self.lanes.resize(lane + 1, None);
        }
        self.lanes[lane] = Some(state);
    }

    fn park(&mut self, target: ObjectId, edge: Edge, color: u8, cut_row: u32, trunk: bool) {
        self.parked.entry(target).or_default().push(Parked {
            edge,
            color,
            cut_row,
            trunk,
        });
    }

    /// Lane 0 is kept for the trunk from the start, when there is a
    /// `HEAD`, until the trunk's root.
    fn reserved(&self, lane: usize) -> bool {
        lane == 0
            && match self.trunk {
                Trunk::Waiting => !self.head_chain.is_empty(),
                Trunk::Running => true,
                Trunk::Ended => false,
            }
    }

    /// The leftmost free lane, one without a cut arrow just above or
    /// in `avoid` if there is one.
    fn free_lane(&self, avoid: &[usize]) -> Option<usize> {
        let free = |lane: &usize| {
            !self.reserved(*lane) && self.lanes.get(*lane).is_none_or(Option::is_none)
        };
        let calm = |lane: &usize| {
            !avoid.contains(lane)
                && self
                    .held
                    .back()
                    .is_none_or(|row| !row.cuts.iter().any(|cut| usize::from(cut.lane) == *lane))
        };
        (0..LANE_CAP)
            .filter(free)
            .find(calm)
            .or_else(|| (0..LANE_CAP).find(free))
    }

    /// Frees a lane for a new dot when all are taken: cuts the line in
    /// the row above that ends there with the fewest edges and has waited
    /// longest. Lane 0 stays with the trunk.
    fn evict(&mut self, row: u32) -> usize {
        let Some(above) = self.held.back() else {
            return 0;
        };
        let victim = (0..self.lanes.len())
            .filter(|&lane| !self.reserved(lane))
            .filter_map(|lane| self.lanes[lane].as_ref().map(|state| (lane, state.idle)))
            .min_by_key(|&(lane, idle)| {
                let touching = above
                    .segments
                    .iter()
                    .filter(|s| usize::from(s.to_lane) == lane && s.half != Half::Top)
                    .count();
                (touching, std::cmp::Reverse(idle), lane)
            })
            .map(|(lane, _)| lane);
        let Some(lane) = victim else {
            return 0;
        };
        let Some(state) = self.lanes[lane].take() else {
            return lane;
        };
        let mut parked = Vec::new();
        if let Some(above) = self.held.back_mut() {
            let dot = usize::from(above.lane);
            above.segments.retain_mut(|s| {
                if usize::from(s.to_lane) != lane {
                    return true;
                }
                match s.half {
                    Half::Top => true,
                    Half::Through => {
                        s.half = Half::Top;
                        above.cuts.push(cut(lane, s.color, CutKind::Down, s.edge));
                        parked.push((s.edge, s.color));
                        true
                    }
                    Half::Bottom => {
                        above.cuts.push(cut(dot, s.color, CutKind::Down, s.edge));
                        parked.push((s.edge, s.color));
                        false
                    }
                }
            });
        }
        for (edge, color) in parked {
            self.park(state.target.clone(), edge, color, row - 1, false);
        }
        lane
    }

    /// A lane for a cut line to come back on `UP_ROWS` rows above its
    /// commit: unused in those rows and in this row's top half.
    fn up_lane(
        &self,
        row: u32,
        dot: usize,
        parked: &Parked,
        active_before: &[bool],
        taken: &[usize],
    ) -> Option<usize> {
        let up_row = row.checked_sub(len_u32(UP_ROWS))?;
        if up_row <= parked.cut_row {
            return None;
        }
        let usable = |lane: usize| {
            !active_before[lane]
                && !taken.contains(&lane)
                && (lane != 0 || parked.trunk || !self.reserved(0))
                && self.held.iter().all(|held| !uses(held, lane))
        };
        std::iter::once(dot)
            .chain(0..LANE_CAP)
            .find(|&lane| usable(lane))
    }

    fn draw_up(&mut self, lane: usize, parked: &Parked) {
        let start = self.held.len() - UP_ROWS;
        for (offset, held) in self.held.iter_mut().skip(start).enumerate() {
            if offset == 0 {
                held.cuts
                    .push(cut(lane, parked.color, CutKind::Up, parked.edge));
                held.segments
                    .push(segment(lane, lane, parked.color, Half::Bottom, parked.edge));
            } else {
                held.segments.push(segment(
                    lane,
                    lane,
                    parked.color,
                    Half::Through,
                    parked.edge,
                ));
            }
        }
    }

    fn resolve(&mut self, ending: &[Edge], row: u32) {
        let mut stack: Vec<Edge> = ending.to_vec();
        while let Some(edge) = stack.pop() {
            if edge.0 & JOIN == 0 {
                let child = edge.0 as usize;
                let start = self.parent_start[child] as usize;
                let end = self.parent_start[child + 1] as usize;
                if let Some(slot) = self.parent_rows[start..end]
                    .iter_mut()
                    .find(|slot| **slot == NONE)
                {
                    *slot = row;
                }
            } else {
                let (first, second) = self.joins[(edge.0 & !JOIN) as usize];
                stack.extend([first, second]);
            }
        }
    }
}

struct Draft {
    row: u32,
    dot: usize,
    color: u8,
    segments: Vec<Segment>,
    cuts: Vec<Cut>,
}

impl Draft {
    fn segment(&mut self, from: usize, to: usize, color: u8, half: Half, edge: Edge) {
        self.segments.push(segment(from, to, color, half, edge));
    }

    fn cut(&mut self, lane: usize, color: u8, kind: CutKind, edge: Edge) {
        self.cuts.push(cut(lane, color, kind, edge));
    }
}

fn uses(row: &Row, lane: usize) -> bool {
    usize::from(row.lane) == lane
        || row
            .segments
            .iter()
            .any(|s| usize::from(s.from_lane) == lane || usize::from(s.to_lane) == lane)
        || row.cuts.iter().any(|cut| usize::from(cut.lane) == lane)
}

fn segment(from: usize, to: usize, color: u8, half: Half, edge: Edge) -> Segment {
    Segment {
        from_lane: lane_u8(from),
        to_lane: lane_u8(to),
        color,
        half,
        edge,
    }
}

fn cut(lane: usize, color: u8, kind: CutKind, edge: Edge) -> Cut {
    Cut {
        lane: lane_u8(lane),
        color,
        kind,
        edge,
    }
}

fn lane_u8(lane: usize) -> u8 {
    u8::try_from(lane).unwrap_or(u8::MAX)
}

fn len_u32(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

fn lane_color(lane: usize) -> u8 {
    1 + lane_u8(lane % usize::from(COLORS - 1))
}

/// The color of a line starting at `commit`: 0 for `HEAD`, else from
/// the name of its first local branch, else of its first ref, else from
/// the lane, so a branch keeps its color across reloads.
fn tip_color(commit: &Commit, lane: usize) -> u8 {
    if commit.is_head() {
        return 0;
    }
    let named = commit
        .refs
        .iter()
        .find(|r| r.kind == RefKind::Local)
        .or_else(|| commit.refs.first());
    match named {
        Some(named) => {
            let hash = named.name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
                (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
            });
            1 + u8::try_from(hash % u32::from(COLORS - 1)).unwrap_or(0)
        }
        None => lane_color(lane),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fmt::Write as _;

    use proptest::prelude::*;

    use super::*;
    use crate::Ref;

    fn id(n: usize) -> ObjectId {
        ObjectId::parse(&format!("{n:040x}")).unwrap_or_else(|| panic!("{n}"))
    }

    fn commit(n: usize, parents: &[usize], refs: Vec<Ref>) -> Commit {
        Commit {
            id: id(n),
            parents: parents.iter().map(|&p| id(p)).collect(),
            refs,
            author: String::new(),
            time: 0,
            subject: String::new(),
        }
    }

    fn head() -> Vec<Ref> {
        vec![Ref {
            kind: RefKind::Head,
            name: "main".into(),
        }]
    }

    fn lay_all(chain: &[usize], commits: &[Commit]) -> Vec<Row> {
        let mut graph = Graph::new(chain.iter().map(|&n| id(n)));
        let mut rows = graph.push(commits);
        rows.extend(graph.finish());
        rows
    }

    fn draw(row: &Row) -> String {
        let mut text = row.lane.to_string();
        for s in &row.segments {
            let mark = match s.half {
                Half::Top => 't',
                Half::Bottom => 'b',
                Half::Through => '|',
            };
            if s.half == Half::Through {
                let _ = write!(text, " |{}", s.from_lane);
            } else {
                let _ = write!(text, " {mark}{}{}", s.from_lane, s.to_lane);
            }
        }
        for c in &row.cuts {
            let mark = match c.kind {
                CutKind::Down => 'v',
                CutKind::Up => '^',
                CutKind::Fade => '~',
            };
            let _ = write!(text, " {mark}{}", c.lane);
        }
        text
    }

    fn drawn(rows: &[Row]) -> Vec<String> {
        rows.iter().map(draw).collect()
    }

    #[test]
    fn linear_history_stays_in_lane_zero() {
        let rows = lay_all(
            &[0, 1, 2],
            &[
                commit(0, &[1], head()),
                commit(1, &[2], vec![]),
                commit(2, &[], vec![]),
            ],
        );
        assert_eq!(drawn(&rows), ["0 b00", "0 t00 b00", "0 t00"]);
        assert_eq!(rows[0].kind, RowKind::Head);
        assert!(rows.iter().all(|row| row.color == 0));
    }

    #[test]
    fn fork_and_merge() {
        let rows = lay_all(
            &[0, 2, 3],
            &[
                commit(0, &[2, 1], head()),
                commit(1, &[2], vec![]),
                commit(2, &[3], vec![]),
                commit(3, &[], vec![]),
            ],
        );
        assert_eq!(
            drawn(&rows),
            ["0 b00 b01", "1 |0 t11 b11", "0 t00 t10 b00", "0 t00"]
        );
        assert_eq!(rows[1].kind, RowKind::Normal);
        assert_eq!(rows[1].color, lane_color(1));
    }

    #[test]
    fn octopus_merge() {
        let rows = lay_all(
            &[0, 1],
            &[
                commit(0, &[1, 2, 3], vec![]),
                commit(1, &[], vec![]),
                commit(2, &[], vec![]),
                commit(3, &[], vec![]),
            ],
        );
        assert_eq!(
            drawn(&rows),
            ["0 b00 b01 b02", "0 t00 |1 |2", "1 t11 |2", "2 t22"]
        );
        assert_eq!(rows[0].kind, RowKind::Merge);
    }

    #[test]
    fn two_roots_reuse_lane_zero_after_the_trunk() {
        let rows = lay_all(&[0], &[commit(0, &[], head()), commit(1, &[], vec![])]);
        assert_eq!(drawn(&rows), ["0", "0"]);
    }

    #[test]
    fn an_unmerged_branch_keeps_lane_zero_free_for_the_trunk() {
        let feature = vec![Ref {
            kind: RefKind::Local,
            name: "feature".into(),
        }];
        let rows = lay_all(
            &[1, 2],
            &[
                commit(0, &[2], feature.clone()),
                commit(1, &[2], head()),
                commit(2, &[], vec![]),
            ],
        );
        assert_eq!(drawn(&rows), ["1 b11", "0 |1 b00", "0 t00 t10"]);
        let named = commit(9, &[], feature);
        assert_eq!(rows[0].color, tip_color(&named, 5));
        assert_ne!(rows[0].color, 0);
    }

    #[test]
    fn a_far_second_parent_is_cut_and_comes_back() {
        let far = 71;
        let mut commits = vec![commit(0, &[1, far], head())];
        commits.extend(
            (1..far).map(|n| commit(n, &[if n + 1 == far { far + 1 } else { n + 1 }], vec![])),
        );
        commits.push(commit(far, &[far + 1], vec![]));
        commits.push(commit(far + 1, &[], vec![]));
        let chain: Vec<usize> = (0..far).chain([far + 1]).collect();
        let rows = lay_all(&chain, &commits);
        let text = drawn(&rows);
        assert_eq!(text[0], "0 b00 b01");
        assert_eq!(text[63], "0 t00 |1 b00");
        assert_eq!(text[64], "0 t00 t11 b00 v1");
        assert_eq!(text[65], "0 t00 b00");
        assert_eq!(text[69], "0 t00 b00 b11 ^1");
        assert_eq!(text[70], "0 t00 b00 |1");
        assert_eq!(text[71], "1 |0 b11 t11");
        assert_eq!(text[72], "0 t00 t10");
    }

    #[test]
    fn thirteen_branches_stay_within_the_cap() {
        let mut commits: Vec<Commit> = (0..13).map(|n| commit(n, &[13], vec![])).collect();
        commits.push(commit(13, &[], vec![]));
        let rows = lay_all(&[], &commits);
        assert!(rows.iter().all(|row| usize::from(row.lane) < LANE_CAP));
        assert_eq!(rows[12].lane, 0);
        assert_eq!(
            drawn(&rows[11..12]),
            ["11 t00 |1 |2 |3 |4 |5 |6 |7 |8 |9 |10 b1111 v0"]
        );
        assert!(rows[13].cuts.iter().any(|c| c.kind == CutKind::Up));
    }

    #[test]
    fn a_missing_parent_fades() {
        let rows = lay_all(&[0], &[commit(0, &[5], head())]);
        assert_eq!(drawn(&rows), ["0 b00 ~0"]);
    }

    #[test]
    fn ancestry_follows_every_parent_and_its_lines() {
        let mut graph = Graph::new([0, 2, 3].map(id));
        let mut rows = graph.push(&[
            commit(0, &[2, 1], head()),
            commit(1, &[2], vec![]),
            commit(2, &[3], vec![]),
            commit(3, &[], vec![]),
            commit(4, &[3], vec![]),
        ]);
        rows.extend(graph.finish());
        let set = graph.ancestors(1);
        let rows_in: Vec<u32> = (0..5).filter(|&r| set.contains(r)).collect();
        assert_eq!(rows_in, [1, 2, 3]);
        assert!(set.contains_edge(rows[1].segments[2].edge));
        assert!(!set.contains_edge(rows[1].segments[0].edge));
        let all = graph.ancestors(0);
        assert!(
            rows.iter()
                .take(3)
                .all(|row| row.segments.iter().all(|s| all.contains_edge(s.edge)))
        );
        assert!(!graph.ancestors(9).contains(0));
    }

    /// Commits `0..n` in order, each with parents among later ones; ids
    /// past `n` are missing from the log.
    /// Commits `0..n` in order, each with parents among later ones, near
    /// or anywhere; ids past `n` are missing from the log.
    fn dag() -> impl Strategy<Value = (Vec<Vec<usize>>, usize)> {
        (1usize..160, any::<bool>()).prop_flat_map(|(n, near)| {
            let parents = (0..n)
                .map(move |i| {
                    let end = if near { i + 6 } else { n + 2 };
                    proptest::collection::vec((i + 1)..end.min(n + 2).max(i + 2), 0..4)
                        .prop_map(move |mut p| {
                            let mut seen = Vec::new();
                            p.retain(|x| {
                                let new = !seen.contains(x);
                                seen.push(*x);
                                new
                            });
                            if i % 40 == 0 && !p.is_empty() {
                                p[0] = (i + 70).min(n + 1);
                            }
                            p
                        })
                        .boxed()
                })
                .collect::<Vec<_>>();
            (parents, 0..n)
        })
    }

    fn commits_of(parents: &[Vec<usize>], head_at: usize) -> Vec<Commit> {
        parents
            .iter()
            .enumerate()
            .map(|(i, p)| commit(i, p, if i == head_at { head() } else { vec![] }))
            .collect()
    }

    fn chain_of(parents: &[Vec<usize>], head_at: usize) -> Vec<usize> {
        let mut chain = vec![head_at];
        while let Some(&next) = parents
            .get(*chain.last().unwrap_or(&0))
            .and_then(|p| p.first())
        {
            chain.push(next);
        }
        chain
    }

    type Carry = BTreeSet<usize>;

    fn leaves(graph: &Graph, edge: Edge) -> Carry {
        let mut out = Carry::new();
        let mut stack = vec![edge];
        while let Some(edge) = stack.pop() {
            if edge.0 & JOIN == 0 {
                out.insert(edge.0 as usize);
            } else {
                let (a, b) = graph.joins[(edge.0 & !JOIN) as usize];
                stack.extend([a, b]);
            }
        }
        out
    }

    /// Follows every line row by row and checks it ends at a parent of
    /// each child it carries; returns the edges reached.
    fn trace(graph: &Graph, rows: &[Row], parents: &[Vec<usize>]) -> BTreeSet<(usize, usize)> {
        let mut reached = BTreeSet::new();
        let mut carry: HashMap<usize, Carry> = HashMap::new();
        let mut pool: Vec<(Edge, Carry)> = Vec::new();
        let n = rows.len();
        for (i, row) in rows.iter().enumerate() {
            let dot = usize::from(row.lane);
            let mut top: Vec<usize> = Vec::new();
            let mut bottom: HashMap<usize, Carry> = HashMap::new();
            let mut downs = 0;
            for cut in row.cuts.iter().filter(|c| c.kind == CutKind::Up) {
                let lane = usize::from(cut.lane);
                let at = pool.iter().position(|(e, _)| *e == cut.edge);
                let (_, c) =
                    pool.swap_remove(at.unwrap_or_else(|| panic!("row {i}: up without down")));
                if lane == dot {
                    arrive(parents, i, &c, &mut reached);
                } else {
                    bottom.entry(lane).or_default().extend(c);
                }
            }
            for s in &row.segments {
                let (from, to) = (usize::from(s.from_lane), usize::from(s.to_lane));
                assert!(from < LANE_CAP && to < LANE_CAP);
                match s.half {
                    Half::Through => {
                        assert_ne!(from, dot, "row {i}: through the dot");
                        assert!(!top.contains(&from), "row {i}: lane {from} twice");
                        top.push(from);
                        let c = carry
                            .remove(&from)
                            .unwrap_or_else(|| panic!("row {i}: lane {from} from nowhere"));
                        assert_eq!(leaves(graph, s.edge), c);
                        bottom.entry(from).or_default().extend(c);
                    }
                    Half::Top => {
                        assert!(!top.contains(&from), "row {i}: lane {from} twice");
                        top.push(from);
                        let c = carry
                            .remove(&from)
                            .unwrap_or_else(|| panic!("row {i}: lane {from} from nowhere"));
                        assert_eq!(leaves(graph, s.edge), c);
                        let down = row.cuts.iter().find(|c| {
                            c.kind == CutKind::Down
                                && usize::from(c.lane) == from
                                && from == to
                                && from != dot
                        });
                        if let Some(down) = down {
                            downs += 1;
                            pool.push((down.edge, c));
                        } else {
                            assert_eq!(to, dot);
                            arrive(parents, i, &c, &mut reached);
                        }
                    }
                    Half::Bottom if from == dot => {
                        assert_eq!(leaves(graph, s.edge), Carry::from([i]));
                        bottom.entry(to).or_default().insert(i);
                    }
                    Half::Bottom => {
                        assert_eq!(from, to);
                        assert!(
                            row.cuts
                                .iter()
                                .any(|c| c.kind == CutKind::Up && usize::from(c.lane) == from)
                        );
                    }
                }
            }
            for cut in row
                .cuts
                .iter()
                .filter(|c| c.kind == CutKind::Down && usize::from(c.lane) == dot)
            {
                downs += 1;
                assert_eq!(leaves(graph, cut.edge), Carry::from([i]));
                pool.push((cut.edge, Carry::from([i])));
            }
            let all_downs = row.cuts.iter().filter(|c| c.kind == CutKind::Down).count();
            assert_eq!(downs, all_downs, "row {i}: a down arrow on no line");
            assert!(carry.is_empty(), "row {i}: lines end above it: {carry:?}");
            carry = close(row, bottom, i + 1 == n, parents);
        }
        reached
    }

    fn arrive(
        parents: &[Vec<usize>],
        row: usize,
        carry: &Carry,
        reached: &mut BTreeSet<(usize, usize)>,
    ) {
        for &child in carry {
            assert!(parents[child].contains(&row), "{child} -> {row}");
            assert!(reached.insert((child, row)), "{child} -> {row} twice");
        }
    }

    /// Lines leaving the last row fade, and only toward missing parents.
    fn close(
        row: &Row,
        bottom: HashMap<usize, Carry>,
        last: bool,
        parents: &[Vec<usize>],
    ) -> HashMap<usize, Carry> {
        let fades: BTreeSet<usize> = row
            .cuts
            .iter()
            .filter(|c| c.kind == CutKind::Fade)
            .map(|c| usize::from(c.lane))
            .collect();
        if !last {
            assert!(fades.is_empty());
            return bottom;
        }
        assert_eq!(fades, bottom.keys().copied().collect());
        let n = parents.len();
        for c in bottom.values() {
            assert!(
                c.iter()
                    .all(|&child| parents[child].iter().any(|&p| p >= n))
            );
        }
        HashMap::new()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]

        #[test]
        fn random_histories_hold_the_rules((parents, head_at) in dag(), cuts in proptest::collection::vec(any::<prop::sample::Index>(), 0..4)) {
            let n = parents.len();
            let commits = commits_of(&parents, head_at);
            let chain = chain_of(&parents, head_at);
            let mut graph = Graph::new(chain.iter().map(|&c| id(c)));
            let mut rows = graph.push(&commits);
            rows.extend(graph.finish());
            prop_assert_eq!(rows.len(), n);

            let reached = trace(&graph, &rows, &parents);
            let expected: BTreeSet<(usize, usize)> = parents.iter().enumerate()
                .flat_map(|(c, p)| p.iter().filter(|&&p| p < n).map(move |&p| (c, p)))
                .collect();
            prop_assert_eq!(reached, expected);

            for &c in chain.iter().filter(|&&c| c < n) {
                prop_assert_eq!(rows[c].lane, 0);
            }

            let mut cuts: Vec<usize> = cuts.iter().map(|cut| cut.index(n + 1)).collect();
            cuts.sort_unstable();
            let mut split = Graph::new(chain.iter().map(|&c| id(c)));
            let mut split_rows = Vec::new();
            let mut start = 0;
            for cut in cuts.into_iter().chain([n]) {
                split_rows.extend(split.push(&commits[start..cut]));
                start = cut;
            }
            split_rows.extend(split.finish());
            prop_assert_eq!(split_rows, rows);

            for row in 0..n {
                let set = graph.ancestors(len_u32(row));
                let mut want = vec![false; n];
                want[row] = true;
                for c in row..n {
                    if want[c] {
                        for &p in parents[c].iter().filter(|&&p| p < n) {
                            want[p] = true;
                        }
                    }
                }
                for (r, &w) in want.iter().enumerate() {
                    prop_assert_eq!(set.contains(len_u32(r)), w);
                }
            }
        }
    }
}

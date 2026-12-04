use std::cell::RefCell;

use querion_core::RopeSlice;
use querion_editor::{
    Conflict, Diagnostic, Document, DocumentId, Hits, Hunk, HunkKind, RowMap, Severity, ViewId,
};
use querion_render::{Quad, Rect};

use crate::component::{Frame, push_clipped};
use crate::theme::Theme;

pub(crate) const WIDTH: f32 = 6.0;
/// Between the bar and the text area's right edge.
pub(crate) const MARGIN: f32 = 2.0;
pub(crate) const TICK: f32 = 2.0;

/// The thumb's top and height on a track `track` pixels tall, for a view
/// of `rows` rows from row `top` over `lines` rows of text and blocks;
/// `None` when they fit the view or the view is under two rows.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub(crate) fn thumb(
    lines: usize,
    rows: usize,
    top: usize,
    track: f32,
    line_height: f32,
) -> Option<(f32, f32)> {
    if lines <= rows || rows < 2 || track <= 0.0 {
        return None;
    }
    let total = lines.max(top + rows) as f32;
    let height = (rows as f32 / total * track)
        .max(2.0 * line_height)
        .min(track);
    let free = track - height;
    let scrolled = top as f32 / (total - rows as f32);
    Some((free * scrolled.min(1.0), height))
}

/// The bar's left edge over the right of `text`.
pub(crate) fn bar_x(text: Rect) -> f32 {
    text.x + text.width - MARGIN - WIDTH
}

/// The top row that puts the thumb's top `at` pixels down its track,
/// `free` pixels of which the thumb leaves, for `lines` rows shown
/// `rows` at a time: the first row at the track's top, the last place
/// at its bottom. `None` when the thumb fills the track.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub(crate) fn top_at(lines: usize, rows: usize, free: f32, at: f32) -> Option<usize> {
    if free <= 0.0 {
        return None;
    }
    let most = lines.saturating_sub(rows);
    let share = f64::from((at / free).clamp(0.0, 1.0));
    Some(((share * most as f64).round() as usize).min(most))
}

/// The horizontal track under `text`, left of the vertical bar.
pub(crate) fn h_track(text: Rect) -> Rect {
    let right = bar_x(text) - MARGIN;
    Rect::new(
        text.x,
        text.y + text.height - MARGIN - WIDTH,
        (right - text.x).max(0.0),
        WIDTH,
    )
}

/// What the horizontal thumb stands for: the text `extent` pixels wide
/// seen `width` at a time; `None` when the drawn lines fit the area and
/// the view is not scrolled.
#[must_use]
pub(crate) fn h_extent(widest: f32, width: f32, left: f32, cell: f32) -> Option<f32> {
    (width > 0.0 && (widest > width || left > 0.0)).then(|| (widest + cell).max(left + width))
}

/// The horizontal thumb's left and width on a track `track` pixels
/// wide, for a view `width` wide scrolled `left` over `extent` pixels;
/// at least `least` wide, `None` when the extent fits.
#[must_use]
pub(crate) fn h_thumb(
    extent: f32,
    width: f32,
    left: f32,
    track: f32,
    least: f32,
) -> Option<(f32, f32)> {
    if extent <= width || width <= 0.0 || track <= 0.0 {
        return None;
    }
    let length = (width / extent * track).max(least).min(track);
    let free = track - length;
    let scrolled = (left / (extent - width)).clamp(0.0, 1.0);
    Some((free * scrolled, length))
}

/// The `left` that puts the horizontal thumb's left `at` pixels along
/// its track, `free` pixels of which the thumb leaves; `None` when the
/// thumb fills the track.
#[must_use]
pub(crate) fn left_at(extent: f32, width: f32, free: f32, at: f32) -> Option<f32> {
    if free <= 0.0 {
        return None;
    }
    Some((at / free).clamp(0.0, 1.0) * (extent - width).max(0.0))
}

/// The horizontal thumb over `text`, drawn in its color.
pub(crate) fn draw_h(
    thumb: Rect,
    focused: bool,
    text: Rect,
    frame: &Frame<'_>,
    quads: &mut Vec<Quad>,
) {
    let color = if focused {
        frame.theme.scrollbar_focused
    } else {
        frame.theme.scrollbar
    };
    push_clipped(quads, thumb, color, text);
}

/// What a tick on the scrollbar marks; the first is the most important.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tick {
    Diagnostic(Severity),
    Hit,
    Conflict,
    Diff(HunkKind),
}

/// The pixel row on a track `track` pixels tall of view row `row` among
/// `total`.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn pixel_of(row: usize, total: usize, track: u32) -> u32 {
    let last = track.saturating_sub(TICK as u32);
    let at = (row as f64 / total.max(1) as f64 * f64::from(track)).floor() as u32;
    at.min(last)
}

/// One tick per pixel row of a track `track` pixels tall, the most
/// important of the lines there winning, in row order; lines sit at
/// their rows among the view's `rows`. A conflict or a hunk ticks every
/// pixel row its lines fall on.
pub(crate) fn ticks(
    text: RopeSlice<'_>,
    (rows, total): (&RowMap, usize),
    track: u32,
    diagnostics: &[Diagnostic],
    hits: &[querion_core::Range],
    (conflicts, hunks): (&[Conflict], &[Hunk]),
) -> Vec<(u32, Tick)> {
    let len = text.len_chars();
    let lines = text.len_lines();
    let row_of =
        |line: usize, total: usize, track: u32| pixel_of(rows.row_of(line, lines), total, track);
    let line = |pos: usize| text.char_to_line(pos.min(len));
    let mut out: Vec<(u32, Tick)> = diagnostics
        .iter()
        .map(|item| {
            (
                row_of(line(item.start), total, track),
                Tick::Diagnostic(item.severity),
            )
        })
        .collect();
    let mut last = None;
    for hit in hits {
        let row = row_of(line(hit.from()), total, track);
        if last != Some(row) {
            out.push((row, Tick::Hit));
            last = Some(row);
        }
    }
    for conflict in conflicts {
        let first = row_of(conflict.whole.start, total, track);
        let last = row_of(conflict.whole.end - 1, total, track);
        out.extend((first..=last).map(|row| (row, Tick::Conflict)));
    }
    for hunk in hunks {
        let first = row_of(hunk.current.start, total, track);
        let last = row_of(
            hunk.current.end.saturating_sub(1).max(hunk.current.start),
            total,
            track,
        );
        out.extend((first..=last).map(|row| (row, Tick::Diff(hunk.kind))));
    }
    out.sort_unstable();
    out.dedup_by_key(|(row, _)| *row);
    out
}

/// Ticks of one kind whose 2 px boxes touch, as one `(row, height,
/// tick)` each, so a dense hit set draws a few quads, not one per row.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn runs(ticks: &[(u32, Tick)]) -> Vec<(u32, u32, Tick)> {
    let tick = TICK as u32;
    let mut out: Vec<(u32, u32, Tick)> = Vec::new();
    for &(row, kind) in ticks {
        match out.last_mut() {
            Some((start, height, last)) if *last == kind && row <= *start + *height => {
                *height = row + tick - *start;
            }
            _ => out.push((row, tick, kind)),
        }
    }
    out
}

/// What a tick list was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    document: DocumentId,
    version: u64,
    hits: Option<u64>,
    conflicts: u64,
    changes: u64,
    blocks: u64,
    total: usize,
    track: u32,
}

/// A view's ticks with what they were built from.
type Entry = (ViewId, Key, Vec<(u32, u32, Tick)>);

/// Every pane's ticks, rebuilt only when what they come from changes.
#[derive(Debug, Default)]
pub(crate) struct TickCache {
    entries: RefCell<Vec<Entry>>,
    #[cfg(test)]
    builds: std::cell::Cell<usize>,
}

impl TickCache {
    /// Drops the entries of views not in `views`.
    pub(crate) fn keep(&self, views: &[ViewId]) {
        self.entries
            .borrow_mut()
            .retain(|(view, _, _)| views.contains(view));
    }

    /// Calls `f` with the view's ticks for these inputs.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn with(
        &self,
        view: ViewId,
        id: DocumentId,
        document: &Document,
        hits: Option<&Hits>,
        rows: &RowMap,
        total: usize,
        track: u32,
        f: impl FnOnce(&[(u32, u32, Tick)]),
    ) {
        let key = Key {
            document: id,
            version: document.version(),
            hits: hits.map(Hits::serial),
            conflicts: document.git_conflicts_serial(),
            changes: document.git_changes_serial(),
            blocks: rows.generation(),
            total,
            track,
        };
        let mut entries = self.entries.borrow_mut();
        let at = entries.iter().position(|(v, _, _)| *v == view);
        let fresh = at.is_some_and(|at| entries[at].1 == key);
        if !fresh {
            #[cfg(test)]
            self.builds.set(self.builds.get() + 1);
            let list = runs(&ticks(
                document.text().slice(..),
                (rows, total),
                track,
                document.diagnostics(),
                hits.map_or(&[], Hits::ranges),
                (
                    document.git_conflicts(),
                    document
                        .git_changes()
                        .map_or(&[], |changes| changes.hunks.as_slice()),
                ),
            ));
            match at {
                Some(at) => entries[at] = (view, key, list),
                None => entries.push((view, key, list)),
            }
        }
        let at = at.unwrap_or(entries.len() - 1);
        f(&entries[at].2);
    }
}

/// The bar over the right edge of `text`, a view `rows` rows tall from
/// row `top` with blocks `map`: ticks, then the thumb over them.
#[allow(clippy::too_many_arguments, clippy::cast_precision_loss)]
pub(crate) fn draw(
    cache: &TickCache,
    view: ViewId,
    id: DocumentId,
    document: &Document,
    hits: Option<&Hits>,
    (rows, top): (usize, usize),
    map: &RowMap,
    focused: bool,
    text: Rect,
    frame: &Frame<'_>,
    quads: &mut Vec<Quad>,
) {
    let all = map.total(document.text().len_lines());
    let Some((thumb_top, height)) = thumb(all, rows, top, text.height, frame.line_height) else {
        return;
    };
    let x = bar_x(text);
    let total = all.max(top + rows);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let track = text.height.max(0.0).floor() as u32;
    let theme: &Theme = frame.theme;
    let hits = hits.filter(|hits| !hits.provisional());
    cache.with(view, id, document, hits, map, total, track, |ticks| {
        for &(row, height, tick) in ticks {
            let color = match tick {
                Tick::Diagnostic(severity) => theme.severity(severity),
                Tick::Hit => theme.scrollbar_hit,
                Tick::Conflict => theme.conflict,
                Tick::Diff(kind) => theme.diff(kind),
            };
            let rect = Rect::new(x, text.y + row as f32, WIDTH, height as f32);
            push_clipped(quads, rect, color, text);
        }
    });
    let color = if focused {
        theme.scrollbar_focused
    } else {
        theme.scrollbar
    };
    let rect = Rect::new(x, text.y + thumb_top, WIDTH, height);
    push_clipped(quads, rect, color, text);
}

#[cfg(test)]
mod tests {
    use querion_core::{Range, Rope};

    use super::*;

    fn close(a: Option<(f32, f32)>, b: (f32, f32)) -> bool {
        a.is_some_and(|a| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3)
    }

    #[test]
    fn the_thumb_follows_the_view() {
        assert_eq!(thumb(10, 10, 0, 200.0, 20.0), None);
        assert_eq!(thumb(5, 10, 0, 200.0, 20.0), None);
        assert_eq!(thumb(100, 1, 0, 200.0, 20.0), None);
        assert_eq!(thumb(100, 10, 0, 0.0, 20.0), None);
        assert!(close(thumb(100, 10, 0, 200.0, 5.0), (0.0, 20.0)));
        assert!(close(thumb(100, 10, 45, 200.0, 5.0), (90.0, 20.0)));
        assert!(close(thumb(100, 10, 90, 200.0, 5.0), (180.0, 20.0)));
        assert!(close(thumb(1000, 10, 0, 200.0, 20.0), (0.0, 40.0)));
        assert!(close(thumb(1000, 10, 990, 200.0, 20.0), (160.0, 40.0)));
        assert!(close(thumb(100, 10, 95, 200.0, 5.0), (180.952, 19.048)));
        assert!(close(thumb(11, 10, 0, 30.0, 20.0), (0.0, 30.0)));
    }

    #[test]
    fn the_horizontal_thumb_shows_only_for_long_or_scrolled_lines() {
        assert_eq!(h_extent(100.0, 200.0, 0.0, 10.0), None);
        assert_eq!(h_extent(200.0, 200.0, 0.0, 10.0), None);
        assert_eq!(h_extent(201.0, 200.0, 0.0, 10.0), Some(211.0));
        assert_eq!(h_extent(100.0, 200.0, 50.0, 10.0), Some(250.0));
        assert_eq!(h_extent(900.0, 200.0, 0.0, 10.0), Some(910.0));
        assert_eq!(h_extent(900.0, 0.0, 0.0, 10.0), None);
    }

    #[test]
    fn the_horizontal_thumb_follows_the_view_and_maps_back() {
        assert_eq!(h_thumb(200.0, 200.0, 0.0, 100.0, 20.0), None);
        assert!(close(h_thumb(1000.0, 200.0, 0.0, 100.0, 10.0), (0.0, 20.0)));
        assert!(close(
            h_thumb(1000.0, 200.0, 400.0, 100.0, 10.0),
            (40.0, 20.0)
        ));
        assert!(close(
            h_thumb(1000.0, 200.0, 800.0, 100.0, 10.0),
            (80.0, 20.0)
        ));
        assert!(close(
            h_thumb(10_000.0, 200.0, 0.0, 100.0, 20.0),
            (0.0, 20.0)
        ));
        assert!(close(h_thumb(250.0, 200.0, 0.0, 100.0, 20.0), (0.0, 80.0)));
        assert_eq!(left_at(1000.0, 200.0, 80.0, 40.0), Some(400.0));
        assert_eq!(left_at(1000.0, 200.0, 80.0, -5.0), Some(0.0));
        assert_eq!(left_at(1000.0, 200.0, 80.0, 500.0), Some(800.0));
        assert_eq!(left_at(1000.0, 200.0, 0.0, 5.0), None);
        let track = h_track(Rect::new(10.0, 20.0, 300.0, 100.0));
        assert_eq!(track, Rect::new(10.0, 112.0, 290.0, WIDTH));
    }

    #[test]
    fn the_thumb_maps_back_to_the_top_line() {
        assert_eq!(top_at(100, 10, 180.0, 0.0), Some(0));
        assert_eq!(top_at(100, 10, 180.0, -30.0), Some(0));
        assert_eq!(top_at(100, 10, 180.0, 90.0), Some(45));
        assert_eq!(top_at(100, 10, 180.0, 180.0), Some(90));
        assert_eq!(top_at(100, 10, 180.0, 500.0), Some(90));
        assert_eq!(top_at(100, 10, 0.0, 50.0), None);
        let huge = 10_000_000;
        assert_eq!(top_at(huge, 40, 600.0, 600.0), Some(huge - 40));
        assert_eq!(top_at(huge, 40, 600.0, 0.4), Some(6667));
        for top in [0, 17, 45, 90] {
            let Some((at, height)) = thumb(100, 10, top, 200.0, 5.0) else {
                panic!("no thumb");
            };
            assert_eq!(top_at(100, 10, 200.0 - height, at), Some(top));
        }
    }

    fn diagnostic(start: usize, severity: Severity) -> Diagnostic {
        Diagnostic {
            start,
            end: start + 1,
            severity,
            message: String::new(),
            source: None,
            code: None,
            docs: None,
            server: 0,
        }
    }

    fn lines(n: usize) -> Rope {
        Rope::from_str(&"x\n".repeat(n))
    }

    #[test]
    fn ticks_keep_the_most_important_per_row() {
        let rope = lines(100);
        let text = rope.slice(..);
        let at = |line: usize| text.line_to_char(line);
        let diagnostics = [
            diagnostic(at(10), Severity::Hint),
            diagnostic(at(10), Severity::Error),
            diagnostic(at(50), Severity::Warning),
        ];
        let hits = [
            Range::new(at(10), at(10) + 1),
            Range::new(at(30), at(30) + 1),
            Range::new(at(31), at(31) + 1),
            Range::new(at(99), at(99) + 1),
        ];
        assert_eq!(
            ticks(
                text,
                (&RowMap::default(), 101),
                101,
                &diagnostics,
                &hits,
                (&[], &[])
            ),
            [
                (10, Tick::Diagnostic(Severity::Error)),
                (30, Tick::Hit),
                (31, Tick::Hit),
                (50, Tick::Diagnostic(Severity::Warning)),
                (99, Tick::Hit),
            ]
        );
        assert_eq!(
            ticks(text, (&RowMap::default(), 101), 50, &[], &hits, (&[], &[])),
            [
                (4, Tick::Hit),
                (14, Tick::Hit),
                (15, Tick::Hit),
                (48, Tick::Hit)
            ]
        );
        assert_eq!(
            ticks(
                text,
                (&RowMap::default(), 101),
                0,
                &diagnostics,
                &[],
                (&[], &[])
            )
            .len(),
            1
        );
    }

    fn hunk(current: std::ops::Range<usize>, kind: HunkKind) -> Hunk {
        Hunk {
            base: 0..0,
            current,
            kind,
            stage: querion_editor::Stage::Unstaged,
            words: None,
        }
    }

    #[test]
    fn hunks_tick_their_rows_under_diagnostics_and_hits() {
        let rope = lines(100);
        let text = rope.slice(..);
        let at = |line: usize| text.line_to_char(line);
        let diagnostics = [diagnostic(at(20), Severity::Hint)];
        let hits = [Range::new(at(22), at(22) + 1)];
        let hunks = [
            hunk(5..6, HunkKind::Added),
            hunk(10..10, HunkKind::Deleted),
            hunk(19..24, HunkKind::Changed),
        ];
        let added = Tick::Diff(HunkKind::Added);
        let changed = Tick::Diff(HunkKind::Changed);
        assert_eq!(
            ticks(
                text,
                (&RowMap::default(), 101),
                101,
                &diagnostics,
                &hits,
                (&[], &hunks)
            ),
            [
                (5, added),
                (10, Tick::Diff(HunkKind::Deleted)),
                (19, changed),
                (20, Tick::Diagnostic(Severity::Hint)),
                (21, changed),
                (22, Tick::Hit),
                (23, changed),
            ]
        );
        assert_eq!(
            ticks(
                text,
                (&RowMap::default(), 101),
                50,
                &[],
                &[],
                (&[], &hunks[2..])
            ),
            [(9, changed), (10, changed), (11, changed)]
        );
    }

    #[test]
    fn touching_ticks_of_one_kind_merge() {
        let error = Tick::Diagnostic(Severity::Error);
        assert_eq!(
            runs(&[
                (0, Tick::Hit),
                (1, Tick::Hit),
                (2, Tick::Hit),
                (3, error),
                (4, Tick::Hit),
                (7, Tick::Hit),
                (9, Tick::Hit),
                (12, Tick::Hit),
            ]),
            [
                (0, 4, Tick::Hit),
                (3, 2, error),
                (4, 2, Tick::Hit),
                (7, 4, Tick::Hit),
                (12, 2, Tick::Hit),
            ]
        );
        assert_eq!(runs(&[]), []);
    }

    #[test]
    fn conflicts_tick_over_hunks() {
        let rope = lines(100);
        let text = rope.slice(..);
        let conflicts = querion_editor::parse_conflicts(
            Rope::from_str(&format!(
                "{}<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n",
                "x\n".repeat(10)
            ))
            .slice(..),
        );
        let hunks = [hunk(9..12, HunkKind::Changed)];
        let changed = Tick::Diff(HunkKind::Changed);
        assert_eq!(
            ticks(
                text,
                (&RowMap::default(), 101),
                101,
                &[],
                &[],
                (&conflicts, &hunks)
            ),
            [
                (9, changed),
                (10, Tick::Conflict),
                (11, Tick::Conflict),
                (12, Tick::Conflict),
                (13, Tick::Conflict),
                (14, Tick::Conflict),
            ]
        );
    }

    #[test]
    fn the_cache_rebuilds_only_when_its_inputs_change() {
        use querion_editor::Editor;

        let mut editor = Editor::new();
        let id = editor.open_document(lines(100), None);
        editor
            .show_document(id)
            .unwrap_or_else(|err| panic!("{err}"));
        let view = editor.focused();
        let cache = TickCache::default();
        let build = |editor: &Editor, total, track| {
            let document = editor.document(id).unwrap_or_else(|err| panic!("{err}"));
            cache.with(
                view,
                id,
                document,
                None,
                &RowMap::default(),
                total,
                track,
                |_| {},
            );
            cache.builds.get()
        };
        assert_eq!(build(&editor, 101, 100), 1);
        assert_eq!(build(&editor, 101, 100), 1);
        assert_eq!(build(&editor, 101, 90), 2);
        assert_eq!(build(&editor, 110, 90), 3);
        editor.set_mode(querion_editor::Mode::Insert);
        editor
            .insert_text("y", std::time::Instant::now())
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(build(&editor, 110, 90), 4);
        cache.keep(&[]);
        assert_eq!(build(&editor, 110, 90), 5);
        assert_eq!(build(&editor, 110, 90), 5);
        let version = editor
            .document(id)
            .unwrap_or_else(|err| panic!("{err}"))
            .version();
        let changes = querion_editor::Changes {
            hunks: vec![hunk(1..2, HunkKind::Added)],
            unstaged: Vec::new(),
            staged: Vec::new(),
            version,
        };
        assert!(editor.set_git_changes(id, version, 0, Some(changes)));
        assert_eq!(build(&editor, 110, 90), 6);
        assert_eq!(build(&editor, 110, 90), 6);
    }
}

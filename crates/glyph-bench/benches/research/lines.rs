//! Change 105: stand-ins for how `TextPass::prepare` hands the shaped
//! lines of the line cache to `glyphon`; none of this is product code.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use cosmic_text::{
    Attrs, AttrsList, Buffer, BufferLine, Ellipsize, Family, FontSystem, Hinting, LineEnding,
    Metrics, Shaping, Wrap,
};

#[derive(Debug)]
struct Entry {
    line: Option<BufferLine>,
    kept: Buffer,
    at: Option<usize>,
}

/// A line cache holding `visible` shaped lines, keyed by their text, and
/// the runs of a frame over them.
#[derive(Debug)]
pub(crate) struct Lines {
    entries: HashMap<u64, Entry>,
    visible: Vec<(usize, u64)>,
    runs: Vec<Range<usize>>,
    buffers: Vec<Buffer>,
    metrics: Metrics,
}

fn key(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn empty_line() -> BufferLine {
    BufferLine::new(
        "",
        LineEnding::None,
        AttrsList::new(&Attrs::new()),
        Shaping::Advanced,
    )
}

impl Lines {
    /// `visible` in screen order, each shaped once per distinct text.
    pub(crate) fn new(visible: &[String], runs: Vec<Range<usize>>, metrics: Metrics) -> Self {
        let mut fonts = FontSystem::new();
        let mut entries = HashMap::new();
        let mut keys = Vec::with_capacity(visible.len());
        for (n, text) in visible.iter().enumerate() {
            let key = key(text);
            entries.entry(key).or_insert_with(|| {
                let attrs = Attrs::new().family(Family::Monospace);
                let mut line = BufferLine::new(
                    text,
                    LineEnding::None,
                    AttrsList::new(&attrs),
                    Shaping::Advanced,
                );
                line.layout(
                    &mut fonts,
                    metrics.font_size,
                    None,
                    Wrap::None,
                    Ellipsize::None,
                    None,
                    4,
                    Hinting::Disabled,
                );
                let mut kept = Buffer::new_empty(metrics);
                kept.lines.push(line.clone());
                Entry {
                    line: Some(line),
                    kept,
                    at: None,
                }
            });
            keys.push((n, key));
        }
        Self {
            entries,
            visible: keys,
            runs,
            buffers: Vec::new(),
            metrics,
        }
    }

    pub(crate) fn distinct(&self) -> usize {
        self.entries.len()
    }

    /// As now: every visible line moved out of the cache (a per-frame
    /// map finds repeats, each left an empty placeholder), into one
    /// buffer per run, then back, `restore_visible` finding repeats with
    /// `Vec::contains`. The glyphs the buffers hold.
    pub(crate) fn move_now(&mut self) -> usize {
        let mut taken: Vec<BufferLine> = Vec::with_capacity(self.visible.len());
        let mut first: HashMap<u64, usize> = HashMap::new();
        for &(_, key) in &self.visible {
            if let Some(&at) = first.get(&key) {
                taken.push(taken[at].clone());
            } else if let Some(entry) = self.entries.get_mut(&key) {
                first.insert(key, taken.len());
                taken.push(entry.line.replace(empty_line()).unwrap_or_else(empty_line));
            }
        }
        let mut slots: Vec<Option<BufferLine>> = taken.into_iter().map(Some).collect();
        let glyphs = self.through_buffers(&mut slots);
        let lines: Vec<BufferLine> = slots
            .into_iter()
            .map(|line| line.unwrap_or_else(empty_line))
            .collect();
        let mut restored: Vec<u64> = Vec::new();
        for (&(_, key), line) in self.visible.iter().zip(lines) {
            if restored.contains(&key) {
                continue;
            }
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.line = Some(line);
                restored.push(key);
            }
        }
        glyphs
    }

    /// The same moves without the per-frame map, the placeholders or the
    /// quadratic restore: each entry notes the slot its line went to.
    pub(crate) fn move_cheap(&mut self) -> usize {
        let mut slots: Vec<Option<BufferLine>> = Vec::with_capacity(self.visible.len());
        for (n, &(_, key)) in self.visible.iter().enumerate() {
            let line = match self.entries.get_mut(&key) {
                Some(entry) => {
                    if let Some(at) = entry.at {
                        slots[at].clone()
                    } else {
                        entry.at = Some(n);
                        entry.line.take()
                    }
                }
                None => None,
            };
            slots.push(line);
        }
        let glyphs = self.through_buffers(&mut slots);
        for (n, &(_, key)) in self.visible.iter().enumerate() {
            if let Some(entry) = self.entries.get_mut(&key)
                && entry.at == Some(n)
            {
                entry.line = slots[n].take();
                entry.at = None;
            }
        }
        glyphs
    }

    /// Nothing moved: each entry keeps its line in a one-line buffer and
    /// a frame borrows one buffer per visible line, one text area each.
    pub(crate) fn borrow_kept(&self) -> usize {
        let buffers: Vec<&Buffer> = self
            .visible
            .iter()
            .filter_map(|(_, key)| self.entries.get(key).map(|entry| &entry.kept))
            .collect();
        buffers
            .iter()
            .flat_map(|buffer| &buffer.lines)
            .filter_map(BufferLine::layout_opt)
            .flatten()
            .map(|layout| layout.glyphs.len())
            .sum()
    }

    /// `fill_buffers`, the glyph count and the move back of
    /// `TextPass::prepare`.
    fn through_buffers(&mut self, slots: &mut [Option<BufferLine>]) -> usize {
        while self.buffers.len() < self.runs.len() {
            self.buffers.push(Buffer::new_empty(self.metrics));
        }
        let mut homes: Vec<Option<(usize, usize)>> = vec![None; slots.len()];
        for (b, run) in self.runs.iter().enumerate() {
            let (before, rest) = self.buffers.split_at_mut(b);
            let buffer = &mut rest[0];
            buffer.set_metrics(self.metrics);
            buffer.lines.clear();
            for index in run.clone() {
                let line = match slots[index].take() {
                    Some(line) => {
                        homes[index] = Some((b, buffer.lines.len()));
                        line
                    }
                    None => match homes[index] {
                        Some((home, at)) if home < b => before[home].lines[at].clone(),
                        Some((_, at)) => buffer.lines[at].clone(),
                        None => empty_line(),
                    },
                };
                buffer.lines.push(line);
            }
        }
        let glyphs = self.buffers[..self.runs.len()]
            .iter()
            .flat_map(|buffer| &buffer.lines)
            .filter_map(BufferLine::layout_opt)
            .flatten()
            .map(|layout| layout.glyphs.len())
            .sum();
        for (b, run) in self.runs.iter().enumerate() {
            let lines = std::mem::take(&mut self.buffers[b].lines);
            for (k, line) in lines.into_iter().enumerate() {
                let index = run.start + k;
                if homes[index] == Some((b, k)) {
                    slots[index] = Some(line);
                }
            }
        }
        glyphs
    }
}

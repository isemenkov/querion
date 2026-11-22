//! Bench-only stand-ins for the candidates of change 165; none of
//! this is product code. The product's text pass is crate-private, so
//! these models draw the frame's text runs through `glyphon` over one-
//! line buffers of their own, shaped as `TextSystem` shapes them but in
//! the run's color only.

#![allow(
    clippy::expect_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use std::collections::HashMap;
use std::mem;

use cosmic_text::{
    Attrs, Buffer, BufferLine, Ellipsize, Family, FontSystem, Hinting, LineEnding, Metrics,
    Shaping, SwashCache, Wrap,
};
use glyph_render::{Gpu, TextRun, TextSystem};
use glyphon::{Cache, Color, Resolution, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport};
use wgpu::{BufferDescriptor, BufferUsages, MultisampleState, RenderPass, TextureFormat};

/// Bytes of one `glyphon` glyph instance.
pub(crate) const INSTANCE: usize = 28;

/// The frame's lines, each shaped once on first sight into a buffer of
/// its own that never changes: its index is its cache entry and
/// generation in one.
pub(crate) struct Lines {
    fonts: FontSystem,
    metrics: Metrics,
    family: String,
    tab_width: u16,
    buffers: Vec<Buffer>,
    ids: HashMap<String, usize>,
    visible: Vec<usize>,
}

impl std::fmt::Debug for Lines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lines")
            .field("buffers", &self.buffers.len())
            .field("visible", &self.visible.len())
            .finish_non_exhaustive()
    }
}

impl Lines {
    pub(crate) fn new(text: &TextSystem) -> Self {
        let source = text.font_system();
        let settings = text.settings();
        Self {
            fonts: FontSystem::new_with_locale_and_db(
                source.locale().to_owned(),
                source.db().clone(),
            ),
            metrics: text.metrics(),
            family: text.family().unwrap_or(&settings.family).to_owned(),
            tab_width: settings.tab_width,
            buffers: Vec::new(),
            ids: HashMap::new(),
            visible: Vec::new(),
        }
    }

    /// Takes the lines of `text`'s last `shape_visible`; returns how many
    /// were new here.
    pub(crate) fn sync(&mut self, text: &TextSystem) -> usize {
        let mut shaped = 0;
        self.visible.clear();
        for line in text.visible_lines() {
            let id = if let Some(&id) = self.ids.get(line.text()) {
                id
            } else {
                shaped += 1;
                self.shape(line.text())
            };
            self.visible.push(id);
        }
        shaped
    }

    fn shape(&mut self, text: &str) -> usize {
        let attrs = Attrs::new().family(Family::Name(&self.family));
        let mut line = BufferLine::new(
            text,
            LineEnding::None,
            cosmic_text::AttrsList::new(&attrs),
            Shaping::Advanced,
        );
        line.layout(
            &mut self.fonts,
            self.metrics.font_size,
            None,
            Wrap::None,
            Ellipsize::None,
            None,
            self.tab_width,
            Hinting::Disabled,
        );
        let mut buffer = Buffer::new_empty(self.metrics);
        buffer.lines.push(line);
        let id = self.buffers.len();
        self.buffers.push(buffer);
        self.ids.insert(text.to_owned(), id);
        id
    }

    pub(crate) fn visible_len(&self) -> usize {
        self.visible.len()
    }

    fn id(&self, n: usize) -> Option<usize> {
        self.visible.get(n).copied()
    }
}

/// What `glyphon` reads of one text area, the buffer by its line id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AreaKey {
    pub(crate) line: usize,
    left: u32,
    top: u32,
    bounds: [i32; 4],
    color: u32,
    scale: u32,
}

/// One area per line of each run, stacked from the run's origin as
/// the product's text pass places them.
fn keys<'a>(
    runs: impl IntoIterator<Item = &'a TextRun>,
    lines: &'a Lines,
    scale: f32,
) -> impl Iterator<Item = AreaKey> {
    runs.into_iter().flat_map(move |run| {
        let bounds = run.clip.to_physical(scale);
        let [r, g, b, a] = run.color.0;
        let color = Color::rgba(r, g, b, a).0;
        let mut offset = 0.0;
        run.lines
            .clone()
            .filter_map(|n| lines.id(n))
            .map(move |line| {
                let key = AreaKey {
                    line,
                    left: (run.origin.0 * scale).to_bits(),
                    top: (run.origin.1 * scale + offset * scale).to_bits(),
                    bounds,
                    color,
                    scale: scale.to_bits(),
                };
                offset += height(&lines.buffers[line]);
                key
            })
    })
}

fn height(buffer: &Buffer) -> f32 {
    let line_height = buffer.metrics().line_height;
    buffer
        .lines
        .iter()
        .filter_map(BufferLine::layout_opt)
        .flatten()
        .map(|layout| layout.line_height_opt.unwrap_or(line_height))
        .sum()
}

fn area<'a>(key: &AreaKey, buffers: &'a [Buffer]) -> TextArea<'a> {
    let [left, top, right, bottom] = key.bounds;
    TextArea {
        buffer: &buffers[key.line],
        left: f32::from_bits(key.left),
        top: f32::from_bits(key.top),
        scale: f32::from_bits(key.scale),
        bounds: TextBounds {
            left,
            top,
            right,
            bottom,
        },
        default_color: Color(key.color),
        custom_glyphs: &[],
    }
}

fn glyph_count(buffer: &Buffer) -> usize {
    buffer
        .lines
        .iter()
        .filter_map(BufferLine::layout_opt)
        .flatten()
        .map(|layout| layout.glyphs.len())
        .sum()
}

/// The frame's areas per layer, for counting what changed.
pub(crate) fn layer_keys(layers: &[&[TextRun]], lines: &Lines, scale: f32) -> Vec<Vec<AreaKey>> {
    layers
        .iter()
        .map(|runs| keys(runs.iter(), lines, scale).collect())
        .collect()
}

/// Areas of `next` equal to one of `previous`, the same line elsewhere
/// or in another clip or color, and a line `previous` did not show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub(crate) equal: usize,
    pub(crate) moved: usize,
    pub(crate) changed: usize,
}

pub(crate) fn changes(previous: &[AreaKey], next: &[AreaKey]) -> Changes {
    let mut exact: HashMap<AreaKey, usize> = HashMap::new();
    let mut by_line: HashMap<usize, usize> = HashMap::new();
    for key in previous {
        *exact.entry(*key).or_default() += 1;
        *by_line.entry(key.line).or_default() += 1;
    }
    let mut out = Changes::default();
    let mut rest = Vec::new();
    for key in next {
        match exact.get_mut(key) {
            Some(n) if *n > 0 => {
                *n -= 1;
                if let Some(n) = by_line.get_mut(&key.line) {
                    *n -= 1;
                }
                out.equal += 1;
            }
            _ => rest.push(key),
        }
    }
    for key in rest {
        match by_line.get_mut(&key.line) {
            Some(n) if *n > 0 => {
                *n -= 1;
                out.moved += 1;
            }
            _ => out.changed += 1,
        }
    }
    out
}

/// (a) every renderer prepared every frame; (b) a layer's renderer
/// skipped when its areas equal its last prepare's; (c) as (b) with one
/// renderer per clip rectangle of a layer (a pane's text, its gutter,
/// each chrome part) instead of per layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Now,
    SkipLayer,
    SkipGroup,
}

/// When the atlas forgets which glyphs are in use: after every frame,
/// as the product does, or every `n`th frame with the next frame
/// preparing every renderer, so a kept instance's glyph is always
/// marked in use when a prepare may evict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trim {
    EveryFrame,
    Every(u32),
}

struct Slot {
    renderer: TextRenderer,
    layer: usize,
    keys: Vec<AreaKey>,
    size: (u32, u32),
    glyphs: usize,
}

/// What one `prepare` did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Prepared {
    pub(crate) renderers: usize,
    pub(crate) skipped: usize,
    pub(crate) glyphs: usize,
    pub(crate) fresh: usize,
}

pub(crate) struct TextModel {
    way: Way,
    trim: Trim,
    swash: SwashCache,
    atlas: TextAtlas,
    viewport: Viewport,
    slots: Vec<Slot>,
    active: usize,
    scratch: Vec<AreaKey>,
    frames: u32,
    full_next: bool,
}

impl std::fmt::Debug for TextModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextModel")
            .field("way", &self.way)
            .field("trim", &self.trim)
            .field("slots", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl TextModel {
    pub(crate) fn new(gpu: &Gpu, format: TextureFormat, way: Way, trim: Trim) -> Self {
        let cache = Cache::new(gpu.device());
        let viewport = Viewport::new(gpu.device(), &cache);
        let atlas = TextAtlas::new(gpu.device(), gpu.queue(), &cache, format);
        Self {
            way,
            trim,
            swash: SwashCache::new(),
            atlas,
            viewport,
            slots: Vec::new(),
            active: 0,
            scratch: Vec::new(),
            frames: 0,
            full_next: false,
        }
    }

    /// Prepares `layers[n]` for drawing in layer `n`.
    ///
    /// # Panics
    ///
    /// The glyph texture is full.
    pub(crate) fn prepare(
        &mut self,
        gpu: &Gpu,
        lines: &mut Lines,
        layers: &[&[TextRun]],
        size: (u32, u32),
        scale: f32,
    ) -> Prepared {
        let (width, height) = size;
        self.viewport
            .update(gpu.queue(), Resolution { width, height });
        let full = mem::take(&mut self.full_next) || self.way == Way::Now;
        let mut out = Prepared::default();
        let mut n = 0;
        for (layer, runs) in layers.iter().enumerate() {
            for group in groups(self.way, runs) {
                if self.slots.len() <= n {
                    self.slots.push(Slot {
                        renderer: TextRenderer::new(
                            &mut self.atlas,
                            gpu.device(),
                            MultisampleState::default(),
                            None,
                        ),
                        layer,
                        keys: Vec::new(),
                        size: (0, 0),
                        glyphs: 0,
                    });
                }
                self.scratch.clear();
                self.scratch.extend(keys(group, lines, scale));
                let slot = &mut self.slots[n];
                n += 1;
                if !full && slot.layer == layer && slot.size == size && slot.keys == self.scratch {
                    out.skipped += 1;
                    out.glyphs += slot.glyphs;
                    continue;
                }
                let Lines { fonts, buffers, .. } = &mut *lines;
                let buffers: &[Buffer] = buffers;
                slot.renderer
                    .prepare(
                        gpu.device(),
                        gpu.queue(),
                        fonts,
                        &mut self.atlas,
                        &self.viewport,
                        self.scratch.iter().map(|key| area(key, buffers)),
                        &mut self.swash,
                    )
                    .expect("the glyph texture holds the frame");
                slot.glyphs = self
                    .scratch
                    .iter()
                    .map(|key| glyph_count(&buffers[key.line]))
                    .sum();
                slot.layer = layer;
                slot.size = size;
                mem::swap(&mut slot.keys, &mut self.scratch);
                out.glyphs += slot.glyphs;
                out.fresh += slot.glyphs;
            }
        }
        self.active = n;
        out.renderers = n;
        out
    }

    /// Draws what the last `prepare` left, layer by layer.
    ///
    /// # Panics
    ///
    /// A glyph was dropped from the glyph texture.
    pub(crate) fn render(&self, pass: &mut RenderPass<'_>) {
        let layers = self.slots[..self.active]
            .iter()
            .map(|slot| slot.layer + 1)
            .max()
            .unwrap_or(0);
        for layer in 0..layers {
            for slot in self.slots[..self.active]
                .iter()
                .filter(|slot| slot.layer == layer)
            {
                slot.renderer
                    .render(&self.atlas, &self.viewport, pass)
                    .expect("glyphs in the texture");
            }
        }
    }

    /// Call after each drawn frame.
    pub(crate) fn trim(&mut self) {
        self.frames += 1;
        match self.trim {
            Trim::EveryFrame => self.atlas.trim(),
            Trim::Every(n) => {
                if self.frames.is_multiple_of(n) {
                    self.atlas.trim();
                    self.full_next = true;
                }
            }
        }
    }

    /// Bytes of the vertex buffers the renderers hold, as `glyphon`
    /// sizes them, and of the kept area keys.
    pub(crate) fn kept_bytes(&self) -> usize {
        self.slots
            .iter()
            .map(|slot| {
                (slot.glyphs * INSTANCE).next_power_of_two().max(4096)
                    + slot.keys.capacity() * mem::size_of::<AreaKey>()
            })
            .sum()
    }
}

/// A layer's runs grouped by renderer: the whole layer, or one group
/// per clip rectangle in the order they first appear.
fn groups(way: Way, runs: &[TextRun]) -> Vec<Vec<&TextRun>> {
    if way != Way::SkipGroup {
        return vec![runs.iter().collect()];
    }
    let mut clips: Vec<[u32; 4]> = Vec::new();
    let mut out: Vec<Vec<&TextRun>> = Vec::new();
    for run in runs {
        let clip = [run.clip.x, run.clip.y, run.clip.width, run.clip.height].map(f32::to_bits);
        if let Some(n) = clips.iter().position(|c| *c == clip) {
            out[n].push(run);
        } else {
            clips.push(clip);
            out.push(vec![run]);
        }
    }
    out
}

/// One glyph instance relative to its line's origin.
#[derive(Clone, Copy, Debug)]
struct Relative {
    x: i32,
    y: i32,
    width: u16,
    height: u16,
    color: Option<u32>,
}

/// (d) an own text pass, timed without its atlas: each line keeps its
/// glyph instances relative to its origin, a frame copies the visible
/// lines' instances into place, clips them as `glyphon` does, and
/// writes only the range of the vertex buffer that differs from the
/// last frame.
pub(crate) struct KeptModel {
    swash: SwashCache,
    relative: Vec<Option<Vec<Relative>>>,
    frame: Vec<u8>,
    last: Vec<u8>,
    buffer: wgpu::Buffer,
    capacity: usize,
    pub(crate) written: usize,
}

impl std::fmt::Debug for KeptModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptModel")
            .field("lines", &self.relative.len())
            .field("written", &self.written)
            .finish_non_exhaustive()
    }
}

impl KeptModel {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        let capacity = 4096;
        Self {
            swash: SwashCache::new(),
            relative: Vec::new(),
            frame: Vec::new(),
            last: Vec::new(),
            buffer: vertex_buffer(gpu, capacity),
            capacity,
            written: 0,
        }
    }

    /// Instances of the frame; lines seen for the first time get
    /// theirs from the glyph images' placements.
    pub(crate) fn prepare(
        &mut self,
        gpu: &Gpu,
        lines: &mut Lines,
        layers: &[&[TextRun]],
        size: (u32, u32),
        scale: f32,
    ) {
        let mut frame = mem::take(&mut self.frame);
        frame.clear();
        let areas: Vec<AreaKey> = layers
            .iter()
            .flat_map(|runs| keys(runs.iter(), lines, scale))
            .collect();
        for key in &areas {
            self.place(lines, key, size, &mut frame);
        }
        self.write(gpu, &frame);
        self.frame = mem::replace(&mut self.last, frame);
    }

    fn place(&mut self, lines: &mut Lines, key: &AreaKey, size: (u32, u32), out: &mut Vec<u8>) {
        if self.relative.len() <= key.line {
            self.relative.resize(key.line + 1, None);
        }
        let scale = f32::from_bits(key.scale);
        let relative = self.relative[key.line].get_or_insert_with(|| {
            let Lines { fonts, buffers, .. } = &mut *lines;
            let mut glyphs = Vec::new();
            for run in buffers[key.line].layout_runs() {
                let line_y = (run.line_y * scale).round() as i32;
                for glyph in run.glyphs {
                    let physical = glyph.physical((0.0, 0.0), scale);
                    let Some(image) = self.swash.get_image(fonts, physical.cache_key) else {
                        continue;
                    };
                    let placement = image.placement;
                    if placement.width == 0 || placement.height == 0 {
                        continue;
                    }
                    glyphs.push(Relative {
                        x: physical.x + placement.left,
                        y: line_y + physical.y - placement.top,
                        width: u16::try_from(placement.width).unwrap_or(u16::MAX),
                        height: u16::try_from(placement.height).unwrap_or(u16::MAX),
                        color: glyph.color_opt.map(|color| color.0),
                    });
                }
            }
            glyphs
        });
        let [clip_left, clip_top, clip_right, clip_bottom] = key.bounds;
        let (screen_width, screen_height) = (
            i32::try_from(size.0).unwrap_or(i32::MAX),
            i32::try_from(size.1).unwrap_or(i32::MAX),
        );
        let (x_min, y_min) = (clip_left.max(0), clip_top.max(0));
        let (x_max, y_max) = (
            clip_right.min(screen_width).max(x_min),
            clip_bottom.min(screen_height).max(y_min),
        );
        let dx = f32::from_bits(key.left) as i32;
        let dy = f32::from_bits(key.top) as i32;
        for glyph in relative.iter() {
            let (mut left, mut top) = (glyph.x + dx, glyph.y + dy);
            let (mut width, mut height) = (i32::from(glyph.width), i32::from(glyph.height));
            let (mut atlas_x, mut atlas_y) = (0i32, 0i32);
            if left > x_max || left + width < x_min || top > y_max || top + height < y_min {
                continue;
            }
            if left < x_min {
                atlas_x += x_min - left;
                width -= x_min - left;
                left = x_min;
            }
            width = width.min(x_max - left);
            if top < y_min {
                atlas_y += y_min - top;
                height -= y_min - top;
                top = y_min;
            }
            height = height.min(y_max - top);
            out.extend_from_slice(&left.to_le_bytes());
            out.extend_from_slice(&top.to_le_bytes());
            out.extend_from_slice(&(width as u16).to_le_bytes());
            out.extend_from_slice(&(height as u16).to_le_bytes());
            out.extend_from_slice(&(atlas_x as u16).to_le_bytes());
            out.extend_from_slice(&(atlas_y as u16).to_le_bytes());
            out.extend_from_slice(&glyph.color.unwrap_or(key.color).to_le_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&0f32.to_le_bytes());
        }
    }

    /// Writes the bytes from the first to the last instance that differ
    /// from the last frame's.
    fn write(&mut self, gpu: &Gpu, frame: &[u8]) {
        if frame.len() > self.capacity {
            self.capacity = frame.len().next_power_of_two();
            self.buffer = vertex_buffer(gpu, self.capacity);
            gpu.queue().write_buffer(&self.buffer, 0, frame);
            self.written = frame.len();
            return;
        }
        let common = frame.len().min(self.last.len());
        let first = frame[..common]
            .chunks(INSTANCE)
            .zip(self.last[..common].chunks(INSTANCE))
            .position(|(a, b)| a != b)
            .map_or(common, |n| n * INSTANCE);
        let end = if frame.len() == self.last.len() {
            frame
                .chunks(INSTANCE)
                .zip(self.last.chunks(INSTANCE))
                .rposition(|(a, b)| a != b)
                .map_or(first, |n| (n + 1) * INSTANCE)
        } else {
            frame.len()
        };
        self.written = end.saturating_sub(first);
        if end > first {
            gpu.queue()
                .write_buffer(&self.buffer, first as u64, &frame[first..end]);
        }
    }

    /// Bytes of the kept instances and the vertex buffer.
    pub(crate) fn kept_bytes(&self) -> usize {
        self.relative
            .iter()
            .flatten()
            .map(|line| line.capacity() * mem::size_of::<Relative>())
            .sum::<usize>()
            + self.capacity
            + self.last.capacity()
    }
}

fn vertex_buffer(gpu: &Gpu, bytes: usize) -> wgpu::Buffer {
    gpu.device().create_buffer(&BufferDescriptor {
        label: Some("kept instances"),
        size: bytes as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

use std::borrow::Cow;
use std::fmt;
use std::num::NonZeroU64;
use std::ops::Range;

use cosmic_text::{Buffer, BufferLine, CacheKey, Color};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingType, BlendState, BufferBindingType, BufferDescriptor,
    BufferUsages, ColorTargetState, ColorWrites, FragmentState, MultisampleState,
    PipelineCompilationOptions, PipelineLayout, PipelineLayoutDescriptor, PrimitiveState,
    PrimitiveTopology, RenderPass, RenderPipeline, RenderPipelineDescriptor,
    ShaderModuleDescriptor, ShaderSource, ShaderStages, TextureFormat, VertexAttribute,
    VertexBufferLayout, VertexFormat, VertexState, VertexStepMode,
};

use crate::convert;
use crate::glyph_atlas::{Full, GlyphAtlas, Placed, Sizes};
use crate::gpu::Gpu;
use crate::scene::TextRun;
use crate::text::{TextSystem, VisibleLines};

pub(crate) const INSTANCE_BYTES: usize = 24;
const UNIFORM_BYTES: u64 = 16;
const MIN_BYTES: usize = 4096;
/// Changed byte ranges closer than this are written as one.
const WRITE_GAP: usize = 4096;
/// Instance sets kept per line: scales and pixel fractions it is drawn
/// at, and atlases it is drawn with.
const VARIANTS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextDrawError {
    AtlasFull,
    /// A run names lines past the end of the last `shape_visible`.
    LinesOutOfRange {
        lines: Range<usize>,
        visible: usize,
    },
}

impl fmt::Display for TextDrawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AtlasFull => f.write_str("the glyph texture is full"),
            Self::LinesOutOfRange { lines, visible } => write!(
                f,
                "text run asks for lines {}..{} of {visible} shaped lines",
                lines.start, lines.end
            ),
        }
    }
}

impl std::error::Error for TextDrawError {}

/// One glyph of a line placed for an origin whose whole pixels are
/// zero: its quad, its place in the atlas and its own color if it has
/// one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    x: i32,
    y: i32,
    size: [u16; 2],
    atlas: [u16; 2],
    color: Option<u32>,
    mask: bool,
}

/// A layout run of a line: what decides whether it is drawn, and its
/// glyphs.
#[derive(Clone, Debug, PartialEq)]
struct KeptRun {
    line_top: f32,
    line_height: f32,
    glyphs: Range<usize>,
}

/// A line's glyphs placed at one scale and pixel fraction of the origin,
/// with one atlas epoch.
#[derive(Clone, Debug, PartialEq)]
struct Variant {
    scale: u32,
    fraction: [u32; 2],
    epoch: u64,
    runs: Vec<KeptRun>,
    glyphs: Vec<Kept>,
}

/// The glyph instances of a shaped line, kept with it in the line cache
/// so a frame moves them into place instead of placing every glyph
/// again; the most recently used last.
#[derive(Debug, Default)]
pub(crate) struct LineGlyphs {
    variants: Vec<Variant>,
}

impl LineGlyphs {
    fn get_or_build(
        &mut self,
        scale: u32,
        fraction: [u32; 2],
        epoch: u64,
        build: impl FnOnce() -> Result<Variant, Full>,
    ) -> Result<&Variant, Full> {
        let found = self
            .variants
            .iter()
            .position(|v| v.scale == scale && v.fraction == fraction && v.epoch == epoch);
        if let Some(n) = found {
            let variant = self.variants.remove(n);
            self.variants.push(variant);
        } else {
            let variant = build()?;
            if self.variants.len() >= VARIANTS {
                self.variants.remove(0);
            }
            self.variants.push(variant);
        }
        self.variants.last().ok_or(Full)
    }
}

/// Places `buffer`'s glyphs at `scale` for an origin of `fraction`, as
/// `glyphon` 0.12 places them, with `glyph` giving each glyph's raster.
fn build(
    buffer: &Buffer,
    scale: f32,
    fraction: (f32, f32),
    epoch: u64,
    mut glyph: impl FnMut(CacheKey) -> Result<Option<Placed>, Full>,
) -> Result<Variant, Full> {
    let mut runs = Vec::new();
    let mut glyphs = Vec::new();
    for run in buffer.layout_runs() {
        let start = glyphs.len();
        let line_y = convert::i32_from_f32((run.line_y * scale).round());
        for layout in run.glyphs {
            let physical = layout.physical(fraction, scale);
            let Some(placed) = glyph(physical.cache_key)? else {
                continue;
            };
            glyphs.push(Kept {
                x: physical.x + placed.left,
                y: line_y + physical.y - placed.top,
                size: placed.size,
                atlas: placed.atlas,
                color: layout.color_opt.map(|color| color.0),
                mask: !placed.color,
            });
        }
        runs.push(KeptRun {
            line_top: run.line_top,
            line_height: run.line_height,
            glyphs: start..glyphs.len(),
        });
    }
    Ok(Variant {
        scale: scale.to_bits(),
        fraction: [fraction.0.to_bits(), fraction.1.to_bits()],
        epoch,
        runs,
        glyphs,
    })
}

/// One line of a run as drawn: the visible line, its origin in physical
/// pixels, its clip and default color.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    line: usize,
    id: (u64, u64),
    left: f32,
    top: f32,
    bounds: [i32; 4],
    color: u32,
}

impl Area {
    /// The origin split into whole pixels, towards zero, and the
    /// fraction left, so the whole pixels move the glyphs as they would
    /// have been placed.
    fn split(&self) -> ((i32, i32), (f32, f32)) {
        let whole = (self.left.trunc(), self.top.trunc());
        let fraction = (self.left - whole.0 + 0.0, self.top - whole.1 + 0.0);
        let whole = (
            convert::i32_from_f32(whole.0),
            convert::i32_from_f32(whole.1),
        );
        (whole, fraction)
    }
}

/// What the bytes of an area depend on besides the frame's size, scale
/// and atlas epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AreaKey {
    line: (u64, u64),
    left: u32,
    top: u32,
    bounds: [i32; 4],
    color: u32,
}

impl AreaKey {
    fn new(area: &Area) -> Self {
        Self {
            line: area.id,
            left: area.left.to_bits(),
            top: area.top.to_bits(),
            bounds: area.bounds,
            color: area.color,
        }
    }
}

/// An area drawn last frame: its key and where its bytes lay.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Drawn {
    key: AreaKey,
    bytes: Range<usize>,
    glyphs: usize,
}

#[derive(Clone, Debug, Default)]
struct LayerFrame {
    areas: Vec<Drawn>,
    instances: Range<u32>,
}

/// What every area of a frame shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameKey {
    size: (u32, u32),
    scale: u32,
    epoch: u64,
}

/// Draws text runs as one instanced quad per glyph from a glyph atlas
/// of its own. Each line keeps its glyph instances in the line cache;
/// a frame moves them into place, copies the areas that equal the last
/// frame's, and writes only the bytes that changed.
pub(crate) struct TextPass {
    atlas: GlyphAtlas,
    pipeline: RenderPipeline,
    uniform: wgpu::Buffer,
    bind_group: BindGroup,
    vertices: wgpu::Buffer,
    capacity: usize,
    srgb: bool,
    size: (u32, u32),
    frame: Option<FrameKey>,
    last: Vec<u8>,
    next: Vec<u8>,
    layers: Vec<LayerFrame>,
    next_layers: Vec<LayerFrame>,
    areas: Vec<Area>,
    keys: Vec<AreaKey>,
    dirty: Vec<Range<usize>>,
    glyphs: usize,
}

impl fmt::Debug for TextPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextPass")
            .field("atlas", &self.atlas)
            .field("layers", &self.layers.len())
            .field("glyphs", &self.glyphs)
            .finish_non_exhaustive()
    }
}

impl TextPass {
    pub(crate) fn new(gpu: &Gpu, format: TextureFormat) -> Self {
        Self::with_sizes(gpu, format, Sizes::default())
    }

    pub(crate) fn with_sizes(gpu: &Gpu, format: TextureFormat, sizes: Sizes) -> Self {
        let device = gpu.device();
        let atlas = GlyphAtlas::new(gpu, sizes);
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("text"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(UNIFORM_BYTES),
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("text"),
            bind_group_layouts: &[Some(&layout), Some(atlas.layout())],
            ..PipelineLayoutDescriptor::default()
        });
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some("text viewport"),
            size: UNIFORM_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("text"),
            layout: &layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            pipeline: pipeline(gpu, format, &pipeline_layout),
            atlas,
            uniform,
            bind_group,
            vertices: vertex_buffer(gpu, MIN_BYTES),
            capacity: MIN_BYTES,
            srgb: format.is_srgb(),
            size: (0, 0),
            frame: None,
            last: Vec::new(),
            next: Vec::new(),
            layers: Vec::new(),
            next_layers: Vec::new(),
            areas: Vec::new(),
            keys: Vec::new(),
            dirty: Vec::new(),
            glyphs: 0,
        }
    }

    pub(crate) fn glyphs(&self) -> usize {
        self.glyphs
    }

    /// Places the glyphs of each layer's runs; `layers[n]` is drawn by
    /// `render(pass, n)`. When the atlas cannot take the frame's new
    /// glyphs it starts over empty once.
    pub(crate) fn prepare(
        &mut self,
        gpu: &Gpu,
        text: &mut TextSystem,
        layers: &[&[TextRun]],
        size: (u32, u32),
        scale: f32,
    ) -> Result<(), TextDrawError> {
        self.glyphs = 0;
        check_runs(
            layers.iter().flat_map(|runs| runs.iter()),
            text.visible_len(),
        )?;
        if size != self.size {
            self.size = size;
            let floats = [
                convert::f32_from_u32(size.0),
                convert::f32_from_u32(size.1),
                f32::from(u8::from(self.srgb)),
                0.0,
            ];
            let mut bytes = [0; 16];
            for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(floats) {
                *chunk = value.to_ne_bytes();
            }
            gpu.queue().write_buffer(&self.uniform, 0, &bytes);
        }
        let assembled = match self.assemble(gpu, text, layers, size, scale) {
            Err(Full) => {
                self.atlas.reset();
                self.assemble(gpu, text, layers, size, scale)
            }
            done => done,
        };
        if assembled.is_err() {
            self.frame = None;
            self.layers.clear();
            self.glyphs = 0;
            return Err(TextDrawError::AtlasFull);
        }
        self.write(gpu);
        Ok(())
    }

    /// Builds the frame's instances in `next`, the ranges that differ
    /// from `last` in `dirty`, and the layers in `next_layers`; on
    /// success swaps them in as the last frame's layers.
    fn assemble(
        &mut self,
        gpu: &Gpu,
        text: &mut TextSystem,
        layers: &[&[TextRun]],
        size: (u32, u32),
        scale: f32,
    ) -> Result<(), Full> {
        let frame = FrameKey {
            size,
            scale: scale.to_bits(),
            epoch: self.atlas.epoch(),
        };
        let reuse = self.frame == Some(frame);
        let Self {
            atlas,
            last,
            next,
            layers: old_layers,
            next_layers,
            areas: area_list,
            keys,
            dirty,
            glyphs,
            ..
        } = self;
        next.clear();
        dirty.clear();
        *glyphs = 0;
        if next_layers.len() < layers.len() {
            next_layers.resize_with(layers.len(), LayerFrame::default);
        }
        let (fonts, lines) = text.fonts_and_visible();
        let mut placer = Placer {
            gpu,
            atlas,
            fonts,
            lines,
            frame,
            scale,
            clip: Clip::screen(size),
        };
        let mut unchanged = Some(0);
        for ((n, runs), layer) in layers.iter().enumerate().zip(next_layers.iter_mut()) {
            area_list.clear();
            area_list.extend(areas(runs, &placer.lines, scale));
            keys.clear();
            keys.extend(area_list.iter().map(AreaKey::new));
            let old = old_layers.get(n).filter(|_| reuse);
            layer.areas.clear();
            let same = old.is_some_and(|old| {
                old.areas.len() == keys.len()
                    && old.areas.iter().zip(keys.iter()).all(|(d, k)| d.key == *k)
            });
            if let (Some(at), Some(old)) = (unchanged, old.filter(|_| same))
                && byte(old.instances.start) == at
            {
                layer.areas.extend(old.areas.iter().cloned());
                layer.instances = old.instances.clone();
                *glyphs += old.areas.iter().map(|d| d.glyphs).sum::<usize>();
                unchanged = Some(byte(old.instances.end));
                continue;
            }
            if let Some(at) = unchanged.take() {
                next.extend_from_slice(&last[..at]);
            }
            let first = next.len();
            for (k, (area, key)) in area_list.iter().zip(keys.iter()).enumerate() {
                let start = next.len();
                let kept = old
                    .and_then(|old| old.areas.get(k))
                    .filter(|d| d.key == *key);
                let count = if let Some(drawn) = kept {
                    next.extend_from_slice(&last[drawn.bytes.clone()]);
                    if drawn.bytes.start != start {
                        mark(dirty, start..next.len());
                    }
                    drawn.glyphs
                } else {
                    let Some(count) = placer.place(area, next)? else {
                        continue;
                    };
                    mark(dirty, start..next.len());
                    count
                };
                *glyphs += count;
                layer.areas.push(Drawn {
                    key: *key,
                    bytes: start..next.len(),
                    glyphs: count,
                });
            }
            layer.instances = instance(first)..instance(next.len());
        }
        if let Some(at) = unchanged {
            last.truncate(at);
            std::mem::swap(next, last);
        }
        std::mem::swap(old_layers, next_layers);
        old_layers.truncate(layers.len());
        self.frame = Some(frame);
        Ok(())
    }

    /// Writes the changed ranges of the frame, or all of it into a larger
    /// buffer, then keeps it as the last frame.
    fn write(&mut self, gpu: &Gpu) {
        if self.next.len() > self.capacity {
            self.capacity = self.next.len().next_power_of_two();
            self.vertices = vertex_buffer(gpu, self.capacity);
            self.dirty.clear();
            self.dirty.push(0..self.next.len());
        }
        for range in &self.dirty {
            gpu.queue().write_buffer(
                &self.vertices,
                range.start as u64,
                &self.next[range.clone()],
            );
        }
        std::mem::swap(&mut self.last, &mut self.next);
    }

    /// Draws the glyphs prepared for layer `layer` into `pass`.
    pub(crate) fn render(&self, pass: &mut RenderPass<'_>, layer: usize) {
        let Some(range) = self.layers.get(layer).map(|layer| &layer.instances) else {
            return;
        };
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_bind_group(1, self.atlas.bind_group(), &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..4, range.clone());
    }
}

fn pipeline(gpu: &Gpu, format: TextureFormat, layout: &PipelineLayout) -> RenderPipeline {
    let device = gpu.device();
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("text"),
        source: ShaderSource::Wgsl(Cow::Borrowed(include_str!("text.wgsl"))),
    });
    let attributes = [
        (VertexFormat::Sint32x2, 0),
        (VertexFormat::Uint32, 8),
        (VertexFormat::Uint32, 12),
        (VertexFormat::Uint32, 16),
        (VertexFormat::Uint32, 20),
    ];
    let attributes = attributes
        .iter()
        .zip(0..)
        .map(|(&(format, offset), shader_location)| VertexAttribute {
            format,
            offset,
            shader_location,
        })
        .collect::<Vec<_>>();
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("text"),
        layout: Some(layout),
        vertex: VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(VertexBufferLayout {
                array_stride: INSTANCE_BYTES as u64,
                step_mode: VertexStepMode::Instance,
                attributes: &attributes,
            })],
            compilation_options: PipelineCompilationOptions::default(),
        },
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(ColorTargetState {
                format,
                blend: Some(BlendState::ALPHA_BLENDING),
                write_mask: ColorWrites::ALL,
            })],
            compilation_options: PipelineCompilationOptions::default(),
        }),
        primitive: PrimitiveState {
            topology: PrimitiveTopology::TriangleStrip,
            ..PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: MultisampleState::default(),
        cache: None,
        multiview_mask: None,
    })
}

fn byte(instance: u32) -> usize {
    instance as usize * INSTANCE_BYTES
}

fn instance(bytes: usize) -> u32 {
    u32::try_from(bytes / INSTANCE_BYTES).unwrap_or(u32::MAX)
}

fn vertex_buffer(gpu: &Gpu, bytes: usize) -> wgpu::Buffer {
    gpu.device().create_buffer(&BufferDescriptor {
        label: Some("text instances"),
        size: bytes as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Adds `range` to the ranges to write, joined to the last one when the
/// gap between them is small.
fn mark(dirty: &mut Vec<Range<usize>>, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    match dirty.last_mut() {
        Some(last) if range.start <= last.end + WRITE_GAP => last.end = last.end.max(range.end),
        _ => dirty.push(range),
    }
}

/// What placing a line's glyphs for an area needs.
struct Placer<'a, 'l> {
    gpu: &'a Gpu,
    atlas: &'a mut GlyphAtlas,
    fonts: &'a mut cosmic_text::FontSystem,
    lines: VisibleLines<'l>,
    frame: FrameKey,
    scale: f32,
    clip: Clip,
}

impl Placer<'_, '_> {
    /// Appends `area`'s instances from its line's kept ones, placing
    /// them first if none are kept for this frame; the line's glyph
    /// count, `None` for a line no longer shaped.
    fn place(&mut self, area: &Area, out: &mut Vec<u8>) -> Result<Option<usize>, Full> {
        let Some((buffer, line)) = self.lines.glyphs_mut(area.line) else {
            return Ok(None);
        };
        let (whole, fraction) = area.split();
        let fraction_bits = [fraction.0.to_bits(), fraction.1.to_bits()];
        let (scale, epoch) = (self.scale, self.frame.epoch);
        let (gpu, atlas, fonts) = (self.gpu, &mut *self.atlas, &mut *self.fonts);
        let variant = line.get_or_build(self.frame.scale, fraction_bits, epoch, || {
            build(buffer, scale, fraction, epoch, |key| {
                atlas.glyph(gpu, fonts, key)
            })
        })?;
        place(variant, area, whole, scale, self.clip, out);
        Ok(Some(glyph_count(buffer)))
    }
}

/// The screen's size in physical pixels, for clipping.
#[derive(Clone, Copy, Debug)]
struct Clip {
    width: i32,
    height: i32,
}

impl Clip {
    fn screen((width, height): (u32, u32)) -> Self {
        Self {
            width: i32::try_from(width).unwrap_or(i32::MAX),
            height: i32::try_from(height).unwrap_or(i32::MAX),
        }
    }
}

/// Appends the instances of `variant` moved by `whole` pixels, its runs
/// outside the area's bounds left out and its glyphs cut to the bounds
/// within the screen, as `glyphon` 0.12 does.
fn place(
    variant: &Variant,
    area: &Area,
    whole: (i32, i32),
    scale: f32,
    clip: Clip,
    out: &mut Vec<u8>,
) {
    let [left, top, right, bottom] = area.bounds;
    let x_min = left.max(0);
    let x_max = right.min(clip.width).max(x_min);
    let y_min = top.max(0);
    let y_max = bottom.min(clip.height).max(y_min);
    let visible = |run: &&KeptRun| {
        let start = convert::i32_from_f32(area.top + run.line_top * scale);
        let end = start + convert::i32_from_f32(run.line_height * scale);
        start <= bottom && top <= end
    };
    let runs = variant
        .runs
        .iter()
        .skip_while(|run| !visible(run))
        .take_while(visible);
    for run in runs {
        for glyph in &variant.glyphs[run.glyphs.clone()] {
            let mut x = glyph.x + whole.0;
            let mut y = glyph.y + whole.1;
            let mut width = i32::from(glyph.size[0]);
            let mut height = i32::from(glyph.size[1]);
            let [mut atlas_x, mut atlas_y] = glyph.atlas.map(i32::from);
            if x > x_max || x + width < x_min || y > y_max || y + height < y_min {
                continue;
            }
            if x < x_min {
                atlas_x += x_min - x;
                width -= x_min - x;
                x = x_min;
            }
            width = width.min(x_max - x);
            if y < y_min {
                atlas_y += y_min - y;
                height -= y_min - y;
                y = y_min;
            }
            height = height.min(y_max - y);
            let pack = |low: i32, high: i32| {
                let [low, high] = [low, high].map(|v| u32::from(u16::try_from(v).unwrap_or(0)));
                low | high << 16
            };
            let words = [
                x.to_ne_bytes(),
                y.to_ne_bytes(),
                pack(width, height).to_ne_bytes(),
                pack(atlas_x, atlas_y).to_ne_bytes(),
                glyph.color.unwrap_or(area.color).to_ne_bytes(),
                u32::from(glyph.mask).to_ne_bytes(),
            ];
            out.extend(words.iter().flatten());
        }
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

/// One area per line of each run, in physical pixels: line `k` of a run
/// sits below the run's origin by the heights of its lines before it,
/// as they would stack in one buffer.
fn areas<'a>(
    runs: &'a [TextRun],
    lines: &'a VisibleLines<'_>,
    scale: f32,
) -> impl Iterator<Item = Area> + 'a {
    runs.iter().flat_map(move |run| {
        let bounds = run.clip.to_physical(scale);
        let [r, g, b, a] = run.color.0;
        let color = Color::rgba(r, g, b, a).0;
        let mut offset = 0.0;
        run.lines.clone().filter_map(move |n| {
            let (buffer, id) = lines.line(n)?;
            let area = Area {
                line: n,
                id,
                left: run.origin.0 * scale,
                top: run.origin.1 * scale + offset * scale,
                bounds,
                color,
            };
            offset += height(buffer);
            Some(area)
        })
    })
}

/// The height `Buffer::layout_runs` gives the buffer's lines.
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

/// Every run's lines lie within the `visible` lines shaped last.
pub(crate) fn check_runs<'a>(
    runs: impl IntoIterator<Item = &'a TextRun>,
    visible: usize,
) -> Result<(), TextDrawError> {
    match runs
        .into_iter()
        .find(|run| run.lines.start < run.lines.end && run.lines.end > visible)
    {
        Some(run) => Err(TextDrawError::LinesOutOfRange {
            lines: run.lines.clone(),
            visible,
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use cosmic_text::{FontSystem, SwashCache};
    use wgpu::TextureFormat;

    use super::*;
    use crate::gpu::OffscreenTarget;
    use crate::scene::{Rect, Rgba};
    use crate::text::{ColorSpan, Face, TextSettings};

    fn run(lines: Range<usize>) -> TextRun {
        TextRun {
            lines,
            origin: (0.0, 0.0),
            clip: Rect::new(0.0, 0.0, 10.0, 10.0),
            color: Rgba::rgb(255, 255, 255),
        }
    }

    #[test]
    fn runs_inside_the_visible_lines_pass() {
        assert_eq!(check_runs(&[run(0..3), run(1..2), run(3..3)], 3), Ok(()));
        assert_eq!(check_runs(&[run(5..5)], 0), Ok(()));
        assert_eq!(check_runs(&[], 0), Ok(()));
    }

    #[test]
    fn run_past_the_visible_lines_is_an_error() {
        assert_eq!(
            check_runs(&[run(0..1), run(2..4)], 3),
            Err(TextDrawError::LinesOutOfRange {
                lines: 2..4,
                visible: 3
            })
        );
    }

    fn system(line_height: f32) -> TextSystem {
        TextSystem::bundled_only(TextSettings {
            family: "JetBrains Mono".to_owned(),
            font_size: 14.0,
            line_height,
            tab_width: 4,
            ligatures: true,
        })
    }

    fn placed(
        text: &mut TextSystem,
        runs: &[TextRun],
        scale: f32,
    ) -> Vec<(usize, f32, f32, [i32; 4], u32)> {
        let (_, lines) = text.fonts_and_visible();
        areas(runs, &lines, scale)
            .map(|area| (area.line, area.left, area.top, area.bounds, area.color))
            .collect()
    }

    #[test]
    fn each_run_line_gets_an_area_stacked_from_the_run_origin() {
        let mut text = system(20.0);
        text.shape_visible([(0, "a"), (1, "b"), (2, "c")]);
        let runs = [
            TextRun {
                lines: 0..3,
                origin: (2.0, 4.0),
                clip: Rect::new(0.0, 0.0, 100.0, 80.0),
                color: Rgba::rgb(255, 0, 0),
            },
            TextRun {
                lines: 1..2,
                origin: (10.0, 50.0),
                clip: Rect::new(10.0, 50.0, 20.0, 20.0),
                color: Rgba::rgb(0, 0, 255),
            },
            run(3..3),
        ];
        let whole = [0, 0, 150, 120];
        let (red, blue) = (0xffff_0000, 0xff00_00ff);
        assert_eq!(
            placed(&mut text, &runs, 1.5),
            [
                (0, 3.0, 6.0, whole, red),
                (1, 3.0, 36.0, whole, red),
                (2, 3.0, 66.0, whole, red),
                (1, 15.0, 75.0, [15, 75, 45, 105], blue),
            ]
        );
    }

    #[test]
    fn a_line_shown_twice_is_one_cache_entry_in_two_areas() {
        let mut text = system(20.0);
        text.shape_visible([(0, "}"), (1, "x"), (2, "}")]);
        let (_, lines) = text.fonts_and_visible();
        let found: Vec<(Option<(u64, u64)>, f32)> = areas(&[run(0..3)], &lines, 1.0)
            .map(|area| (Some(area.id), area.top))
            .collect();
        assert_eq!(found[0].0, found[2].0);
        assert_ne!(found[0].0, found[1].0);
        assert_eq!(found[0].0, lines.line(0).map(|(_, id)| id));
        let tops: Vec<f32> = found.iter().map(|(_, top)| *top).collect();
        assert_eq!(tops, [0.0, 20.0, 40.0]);
    }

    #[test]
    fn areas_step_by_the_current_line_height() {
        let mut text = system(20.0);
        text.shape_visible([(0, "a"), (1, "b")]);
        let mut settings = text.settings().clone();
        settings.line_height = 30.0;
        text.set_settings(settings);
        text.shape_visible([(0, "a"), (1, "b")]);
        let tops: Vec<f32> = placed(&mut text, &[run(0..2)], 2.0)
            .into_iter()
            .map(|(_, _, top, _, _)| top)
            .collect();
        assert_eq!(tops, [0.0, 60.0]);
    }

    #[test]
    fn a_reshaped_line_gets_a_new_generation() {
        let mut text = system(20.0);
        text.shape_visible([(0, "a")]);
        let first = text.fonts_and_visible().1.line(0).map(|(_, id)| id);
        text.shape_visible([(3, "a")]);
        assert_eq!(text.fonts_and_visible().1.line(0).map(|(_, id)| id), first);
        text.clear_cache();
        text.shape_visible([(0, "a")]);
        let again = text.fonts_and_visible().1.line(0).map(|(_, id)| id);
        assert_eq!(again.map(|id| id.0), first.map(|id| id.0));
        assert_ne!(again, first);
    }

    /// The rasters of a swash cache, every glyph at the atlas origin.
    fn raster(swash: &mut SwashCache, fonts: &mut FontSystem, key: CacheKey) -> Option<Placed> {
        let image = swash.get_image_uncached(fonts, key)?;
        let p = image.placement;
        (p.width > 0 && p.height > 0).then(|| Placed {
            atlas: [3, 5],
            size: [p.width, p.height].map(|v| u16::try_from(v).unwrap_or(0)),
            left: p.left,
            top: p.top,
            color: false,
        })
    }

    /// `glyphon` 0.12's `prepare_glyph` and its run test for one text
    /// area, as instance bytes.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss,
        reason = "glyphon's code as it is, casts included, to compare against"
    )]
    fn glyphon_place(
        buffer: &Buffer,
        area: &Area,
        scale: f32,
        size: (u32, u32),
        mut glyph: impl FnMut(CacheKey) -> Option<Placed>,
    ) -> Vec<u8> {
        let [left, top, right, bottom] = area.bounds;
        let (width, height) = (size.0 as i32, size.1 as i32);
        let x_min = left.max(0);
        let x_max = right.min(width).max(x_min);
        let y_min = top.max(0);
        let y_max = bottom.min(height).max(y_min);
        let visible = |run: &cosmic_text::LayoutRun| {
            let start = (area.top + run.line_top * scale) as i32;
            let end = start + (run.line_height * scale) as i32;
            start <= bottom && top <= end
        };
        let mut out = Vec::new();
        let runs = buffer
            .layout_runs()
            .skip_while(|run| !visible(run))
            .take_while(visible);
        for run in runs {
            for layout in run.glyphs {
                let physical = layout.physical((area.left, area.top), scale);
                let Some(details) = glyph(physical.cache_key) else {
                    continue;
                };
                let mut x = physical.x + details.left;
                let mut y = (run.line_y * scale).round() as i32 + physical.y - details.top;
                let [mut atlas_x, mut atlas_y] = details.atlas;
                let mut w = i32::from(details.size[0]);
                let mut h = i32::from(details.size[1]);
                let max_x = x + w;
                if x > x_max || max_x < x_min {
                    continue;
                }
                let max_y = y + h;
                if y > y_max || max_y < y_min {
                    continue;
                }
                if x < x_min {
                    atlas_x += (x_min - x) as u16;
                    w = max_x - x_min;
                    x = x_min;
                }
                if x + w > x_max {
                    w = x_max - x;
                }
                if y < y_min {
                    atlas_y += (y_min - y) as u16;
                    h = max_y - y_min;
                    y = y_min;
                }
                if y + h > y_max {
                    h = y_max - y;
                }
                let color = layout.color_opt.map_or(area.color, |c| c.0);
                let words = [
                    x.to_ne_bytes(),
                    y.to_ne_bytes(),
                    (u32::from(w as u16) | u32::from(h as u16) << 16).to_ne_bytes(),
                    (u32::from(atlas_x) | u32::from(atlas_y) << 16).to_ne_bytes(),
                    color.to_ne_bytes(),
                    1u32.to_ne_bytes(),
                ];
                out.extend(words.iter().flatten());
            }
        }
        out
    }

    #[test]
    fn kept_instances_moved_into_place_equal_glyphons() {
        let mut text = system(20.0);
        let spans = [ColorSpan {
            bytes: 3..7,
            color: Rgba::rgb(200, 100, 50),
            face: Face::Bold,
        }];
        text.shape_visible([(0, "fn main() -> Hg { é }", &spans[..])]);
        let mut swash = SwashCache::new();
        let size = (150, 60);
        let (fonts, mut lines) = text.fonts_and_visible();
        let id = lines.line(0).map_or_default(|(_, id)| id);
        let origins = [
            (10.0, 4.0),
            (10.3, 4.5),
            (10.6, 7.25),
            (3.85, -3.4),
            (-5.3, 12.75),
            (0.125, 0.875),
        ];
        let clips = [
            [0, 0, 150, 60],
            [14, 8, 60, 20],
            [-10, -10, 400, 400],
            [20, 15, 21, 30],
        ];
        for scale in [1.0, 1.5, 2.0] {
            for (left, top) in origins {
                for bounds in clips {
                    let area = Area {
                        line: 0,
                        id,
                        left: left * scale,
                        top: top * scale,
                        bounds,
                        color: 0xff11_2233,
                    };
                    let Some((buffer, _)) = lines.glyphs_mut(0) else {
                        panic!("a shaped line");
                    };
                    let want = glyphon_place(buffer, &area, scale, size, |key| {
                        raster(&mut swash, fonts, key)
                    });
                    let (whole, fraction) = area.split();
                    let variant = build(buffer, scale, fraction, 1, |key| {
                        Ok(raster(&mut swash, fonts, key))
                    });
                    let mut got = Vec::new();
                    if let Ok(variant) = &variant {
                        place(variant, &area, whole, scale, Clip::screen(size), &mut got);
                    }
                    assert_eq!(
                        got, want,
                        "scale {scale}, origin ({left}, {top}), bounds {bounds:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_line_keeps_its_most_recent_variants() {
        let mut glyphs = LineGlyphs::default();
        let mut built = 0;
        let mut get = |glyphs: &mut LineGlyphs, scale: u32| {
            let found = glyphs.get_or_build(scale, [0, 0], 1, || {
                built += 1;
                Ok(Variant {
                    scale,
                    fraction: [0, 0],
                    epoch: 1,
                    runs: Vec::new(),
                    glyphs: Vec::new(),
                })
            });
            found.map(|variant| variant.scale)
        };
        for scale in [1, 2, 3, 4, 1, 5, 1, 2] {
            assert_eq!(get(&mut glyphs, scale), Ok(scale));
        }
        assert_eq!(built, 6);
        assert_eq!(glyphs.variants.len(), VARIANTS);
        assert!(glyphs.variants.iter().all(|variant| variant.scale != 3));
    }

    #[test]
    fn ranges_close_together_are_written_as_one() {
        let mut dirty = Vec::new();
        mark(&mut dirty, 0..24);
        mark(&mut dirty, 48..72);
        mark(&mut dirty, 72..72);
        mark(&mut dirty, 72 + WRITE_GAP + 1..WRITE_GAP + 120);
        assert_eq!(dirty, [0..72, 72 + WRITE_GAP + 1..WRITE_GAP + 120]);
    }

    const FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
    const SIZE: (u32, u32) = (200, 80);

    fn editor_runs(lines: usize) -> Vec<TextRun> {
        vec![TextRun {
            lines: 0..lines,
            origin: (4.0, 2.0),
            clip: Rect::new(0.0, 0.0, 200.0, 80.0),
            color: Rgba::rgb(230, 230, 230),
        }]
    }

    fn written(pass: &TextPass) -> usize {
        pass.dirty.iter().map(Range::len).sum()
    }

    #[test]
    fn unchanged_areas_and_layers_are_not_written_again() {
        let Ok(gpu) = Gpu::offscreen() else { return };
        let mut text = system(20.0);
        let mut pass = TextPass::new(&gpu, FORMAT);
        let mut lines = vec!["let a = 1;", "let b = 2;", "let c = 3;"];
        let tab: Vec<TextRun> = vec![TextRun {
            lines: 3..4,
            origin: (4.0, 64.0),
            ..editor_runs(0)[0].clone()
        }];
        let mut frame = |pass: &mut TextPass, lines: &[&str]| {
            text.shape_visible(lines.iter().copied().chain(["main.rs"]).enumerate());
            let editor = editor_runs(3);
            let prepared = pass.prepare(&gpu, &mut text, &[&editor, &tab], SIZE, 1.0);
            assert_eq!(prepared, Ok(()));
        };
        frame(&mut pass, &lines);
        let total = pass.last.len();
        assert_eq!(written(&pass), total);
        let glyphs = pass.glyphs();
        assert!(glyphs > 30);
        frame(&mut pass, &lines);
        assert_eq!(written(&pass), 0);
        assert_eq!(pass.glyphs(), glyphs);
        lines[2] = "let c = 34;";
        frame(&mut pass, &lines);
        let third = pass.layers[0].areas[2].bytes.clone();
        assert_eq!(pass.dirty.len(), 1);
        assert_eq!(pass.dirty[0], third.start..pass.last.len());
        assert_eq!(pass.glyphs(), glyphs + 1);
        lines[0] = "let a = 10;";
        frame(&mut pass, &lines);
        assert_eq!(pass.dirty.first().map(|r| r.start), Some(0));
        assert_eq!(
            pass.layers[1].instances.end as usize * INSTANCE_BYTES,
            pass.last.len()
        );
    }

    fn draw(gpu: &Gpu, pass: &TextPass, target: &OffscreenTarget) -> Vec<u8> {
        gpu.draw(target.view(), FORMAT, Rgba::rgb(20, 20, 30), |render| {
            pass.render(render, 0);
        });
        target.read(gpu).unwrap_or_default()
    }

    #[test]
    fn a_full_atlas_starts_over_and_draws_as_a_fresh_pass() {
        let Ok(gpu) = Gpu::offscreen() else { return };
        let mut text = system(20.0);
        let sizes = Sizes {
            start: 64,
            mask_cap: 128,
            color_cap: 64,
        };
        let mut kept = TextPass::with_sizes(&gpu, FORMAT, sizes);
        let target = OffscreenTarget::new(&gpu, SIZE, FORMAT);
        let chars: Vec<char> = ('!'..='~').collect();
        let mut epochs = vec![kept.atlas.epoch()];
        for (frame, chunk) in chars.chunks(10).enumerate() {
            let line: String = chunk.iter().collect();
            text.shape_visible((0..4).map(|n| (n, line.as_str())));
            let runs: Vec<TextRun> = (0..4)
                .map(|n| TextRun {
                    lines: n..n + 1,
                    origin: (
                        4.0 + convert::f32_from_usize(n) * 0.25,
                        2.0 + convert::f32_from_usize(n) * 18.0,
                    ),
                    ..editor_runs(0)[0].clone()
                })
                .collect();
            assert_eq!(kept.prepare(&gpu, &mut text, &[&runs], SIZE, 1.0), Ok(()));
            let long = draw(&gpu, &kept, &target);
            let mut fresh = TextPass::new(&gpu, FORMAT);
            assert_eq!(fresh.prepare(&gpu, &mut text, &[&runs], SIZE, 1.0), Ok(()));
            assert_eq!(long, draw(&gpu, &fresh, &target), "frame {frame}");
            if epochs.last() != Some(&kept.atlas.epoch()) {
                epochs.push(kept.atlas.epoch());
            }
        }
        assert!(epochs.len() > 2, "{epochs:?}");
    }

    #[test]
    fn glyphs_too_big_for_the_atlas_fail_the_frame() {
        let Ok(gpu) = Gpu::offscreen() else { return };
        let mut text = TextSystem::bundled_only(TextSettings {
            family: "JetBrains Mono".to_owned(),
            font_size: 60.0,
            line_height: 80.0,
            tab_width: 4,
            ligatures: true,
        });
        let sizes = Sizes {
            start: 16,
            mask_cap: 16,
            color_cap: 16,
        };
        let mut pass = TextPass::with_sizes(&gpu, FORMAT, sizes);
        text.shape_visible([(0, "W")]);
        let runs = editor_runs(1);
        assert_eq!(
            pass.prepare(&gpu, &mut text, &[&runs], SIZE, 1.0),
            Err(TextDrawError::AtlasFull)
        );
        assert!(pass.layers.is_empty());
    }
}

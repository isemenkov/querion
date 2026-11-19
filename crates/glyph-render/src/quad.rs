use std::borrow::Cow;
use std::num::NonZeroU64;
use std::ops::Range;

use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingType, BlendState, Buffer, BufferBindingType, BufferDescriptor,
    BufferUsages, ColorTargetState, ColorWrites, FragmentState, MultisampleState,
    PipelineCompilationOptions, PipelineLayoutDescriptor, PrimitiveState, PrimitiveTopology,
    RenderPass, RenderPipeline, RenderPipelineDescriptor, ShaderModuleDescriptor, ShaderSource,
    ShaderStages, TextureFormat, VertexAttribute, VertexBufferLayout, VertexFormat, VertexState,
    VertexStepMode,
};

use crate::gpu::Gpu;
use crate::scene::{Base, Corner, CornerAt, Layer, Quad, is_empty};

pub(crate) const INSTANCE_BYTES: usize = 64;
const UNIFORM_BYTES: u64 = 16;
const MIN_CAPACITY: u64 = 64;

/// Rectangles drawn as instanced triangle strips, one instance each,
/// from one buffer filled once per frame: a layer's base flattened and
/// drawn without blending, then its `under` and `over` quads blended.
#[derive(Debug)]
pub(crate) struct QuadPass {
    blended: RenderPipeline,
    opaque: RenderPipeline,
    uniform: Buffer,
    bind_group: BindGroup,
    instances: Buffer,
    capacity: u64,
    bytes: Vec<u8>,
    ranges: Vec<Ranges>,
    flat: Flat,
    srgb: bool,
    size: (u32, u32),
}

/// One layer's instances: its base's opaque pieces and the pieces
/// blended over them, its `under` and its `over` quads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ranges {
    pub(crate) opaque: Range<u32>,
    pub(crate) base: Range<u32>,
    pub(crate) under: Range<u32>,
    pub(crate) over: Range<u32>,
}

/// Which quads of a layer `QuadPass::render` draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Base,
    Under,
    Over,
}

impl QuadPass {
    pub(crate) fn new(gpu: &Gpu, format: TextureFormat) -> Self {
        let device = gpu.device();
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("quads"),
            source: ShaderSource::Wgsl(Cow::Borrowed(include_str!("quad.wgsl"))),
        });
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("quads"),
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
            label: Some("quads"),
            bind_group_layouts: &[Some(&layout)],
            ..PipelineLayoutDescriptor::default()
        });
        let attributes = [0, 16, 32, 48].map(|offset| VertexAttribute {
            format: VertexFormat::Float32x4,
            offset,
            #[allow(clippy::cast_possible_truncation)]
            shader_location: (offset / 16) as u32,
        });
        let pipeline = |blend| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("quads"),
                layout: Some(&pipeline_layout),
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
                        blend,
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
        };
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some("quad viewport"),
            size: UNIFORM_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("quads"),
            layout: &layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            blended: pipeline(Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING)),
            opaque: pipeline(None),
            uniform,
            bind_group,
            instances: instance_buffer(gpu, MIN_CAPACITY),
            capacity: MIN_CAPACITY,
            bytes: Vec::new(),
            ranges: Vec::new(),
            flat: Flat::default(),
            srgb: format.is_srgb(),
            size: (0, 0),
        }
    }

    /// Fills the instance buffer from `layers`; layer `n` is drawn by
    /// `render(pass, n, part)`.
    pub(crate) fn prepare(&mut self, gpu: &Gpu, size: (u32, u32), scale: f32, layers: &[Layer]) {
        encode(
            layers,
            scale,
            self.srgb,
            &mut self.flat,
            &mut self.bytes,
            &mut self.ranges,
        );
        if size != self.size {
            self.size = size;
            #[allow(clippy::cast_precision_loss)]
            let floats = [size.0 as f32, size.1 as f32, 0.0, 0.0];
            gpu.queue()
                .write_buffer(&self.uniform, 0, &floats_bytes(&floats));
        }
        let needed = (self.bytes.len() / INSTANCE_BYTES) as u64;
        let capacity = grown_capacity(self.capacity, needed);
        if capacity != self.capacity {
            self.capacity = capacity;
            self.instances = instance_buffer(gpu, capacity);
        }
        if !self.bytes.is_empty() {
            gpu.queue().write_buffer(&self.instances, 0, &self.bytes);
        }
    }

    fn draw(&self, pass: &mut RenderPass<'_>, pipeline: &RenderPipeline, range: &Range<u32>) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..4, range.clone());
    }

    pub(crate) fn render(&self, pass: &mut RenderPass<'_>, layer: usize, part: Part) {
        let Some(ranges) = self.ranges.get(layer) else {
            return;
        };
        let (pipeline, range) = match part {
            Part::Base => {
                self.draw(pass, &self.opaque, &ranges.opaque);
                (&self.blended, &ranges.base)
            }
            Part::Under => (&self.blended, &ranges.under),
            Part::Over => (&self.blended, &ranges.over),
        };
        self.draw(pass, pipeline, range);
    }
}

fn instance_buffer(gpu: &Gpu, capacity: u64) -> Buffer {
    gpu.device().create_buffer(&BufferDescriptor {
        label: Some("quad instances"),
        size: capacity * INSTANCE_BYTES as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Doubles `capacity` until it holds `needed`; never shrinks.
pub(crate) fn grown_capacity(capacity: u64, needed: u64) -> u64 {
    let mut capacity = capacity.max(MIN_CAPACITY);
    while capacity < needed {
        capacity *= 2;
    }
    capacity
}

/// One quad as the shader takes it: physical `[left, top, right,
/// bottom]`, the premultiplied color, the premultiplied color outside
/// its corner and the corner's arc as `[center x, center y, radius,
/// outward]` (`outward` 0 for none, else 1 to 4 for top left, top right,
/// bottom left, bottom right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Instance {
    pub(crate) edges: [i32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) outside: [f32; 4],
    pub(crate) arc: [f32; 4],
}

impl Instance {
    /// `None` for a quad thinner than half a physical pixel.
    fn of(quad: &Quad, scale: f32, srgb: bool) -> Option<Self> {
        let edges = quad.rect.to_physical(scale);
        if is_empty(edges) {
            return None;
        }
        let (outside, arc) = quad.corner.map_or(([0.0; 4], [0.0; 4]), |corner| {
            (corner.outside.premultiplied(srgb), arc(corner, scale))
        });
        Some(Self {
            edges,
            color: quad.color.premultiplied(srgb),
            outside,
            arc,
        })
    }

    const fn cornered(&self) -> bool {
        self.arc[3] != 0.0
    }

    fn same_look(&self, other: &Self) -> bool {
        let bits = |c: [f32; 4]| c.map(f32::to_bits);
        bits(self.color) == bits(other.color)
            && bits(self.outside) == bits(other.outside)
            && bits(self.arc) == bits(other.arc)
    }

    fn write(&self, bytes: &mut Vec<u8>) {
        #[allow(clippy::cast_precision_loss)]
        let rect = self.edges.map(|edge| edge as f32);
        for floats in [&rect, &self.color, &self.outside, &self.arc] {
            bytes.extend(floats_bytes(floats));
        }
    }
}

/// A base flattened: disjoint opaque pieces, and pieces to blend over
/// them where a cell holds a second corner, which one piece cannot draw.
#[derive(Clone, Debug, Default)]
pub(crate) struct Flat {
    pub(crate) opaque: Vec<Instance>,
    pub(crate) blended: Vec<Instance>,
    items: Vec<Instance>,
    by_top: Vec<usize>,
    ys: Vec<i32>,
    xs: Vec<i32>,
    active: Vec<usize>,
    above: Vec<usize>,
    band: Vec<usize>,
}

/// `src` over `dst`, both premultiplied.
fn over(src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    let keep = 1.0 - src[3];
    [0, 1, 2, 3].map(|n| src[n] + dst[n] * keep)
}

/// Cuts `base`'s quads at every physical edge into cells, composites
/// each cell's quads in order over the base color as a clear stores it,
/// in the target's blend space, and joins cells of one look across,
/// then down. A corner's color and outside are both composited over
/// what lies under it; quads over a corner go over both, since blending
/// is affine in what it covers.
pub(crate) fn flatten(base: &Base, scale: f32, srgb: bool, flat: &mut Flat) {
    flat.opaque.clear();
    flat.blended.clear();
    flat.items.clear();
    flat.items.extend(
        base.quads
            .iter()
            .filter_map(|quad| Instance::of(quad, scale, srgb)),
    );
    if flat.items.is_empty() {
        return;
    }
    let ground = base.color.for_target(srgb);
    let items = &flat.items;
    flat.ys.clear();
    flat.ys
        .extend(items.iter().flat_map(|item| [item.edges[1], item.edges[3]]));
    flat.ys.sort_unstable();
    flat.ys.dedup();
    flat.by_top.clear();
    flat.by_top.extend(0..items.len());
    flat.by_top.sort_by_key(|&n| items[n].edges[1]);
    flat.active.clear();
    flat.above.clear();
    let mut next = 0;
    for band in flat.ys.windows(2) {
        let (top, bottom) = (band[0], band[1]);
        flat.active.retain(|&n| items[n].edges[3] > top);
        while let Some(&n) = flat.by_top.get(next)
            && items[n].edges[1] <= top
        {
            let at = flat.active.partition_point(|&m| m < n);
            flat.active.insert(at, n);
            next += 1;
        }
        flat.band.clear();
        if flat.active.is_empty() {
            std::mem::swap(&mut flat.above, &mut flat.band);
            continue;
        }
        flat.xs.clear();
        flat.xs.extend(
            flat.active
                .iter()
                .flat_map(|&n| [items[n].edges[0], items[n].edges[2]]),
        );
        flat.xs.sort_unstable();
        flat.xs.dedup();
        let mut run: Option<Instance> = None;
        let mut up = 0;
        for column in flat.xs.windows(2) {
            let cell = [column[0], top, column[1], bottom];
            let piece = composite(items, &flat.active, cell, ground, &mut flat.blended);
            match (&mut run, piece) {
                (Some(last), Some(piece)) if last.edges[2] == cell[0] && last.same_look(&piece) => {
                    last.edges[2] = cell[2];
                }
                (_, piece) => {
                    if let Some(done) = run.take() {
                        join_down(done, &flat.above, &mut up, &mut flat.opaque, &mut flat.band);
                    }
                    run = piece;
                }
            }
        }
        if let Some(done) = run {
            join_down(done, &flat.above, &mut up, &mut flat.opaque, &mut flat.band);
        }
        std::mem::swap(&mut flat.above, &mut flat.band);
    }
}

/// The opaque piece of `cell`: the active quads covering it composited
/// in order over `ground`; `None` when none covers it. From a second
/// corner on, the cell's quads go to `blended`, cut to the cell.
fn composite(
    items: &[Instance],
    active: &[usize],
    cell: [i32; 4],
    ground: [f32; 4],
    blended: &mut Vec<Instance>,
) -> Option<Instance> {
    let mut piece: Option<Instance> = None;
    let mut spilled = false;
    let covering = active
        .iter()
        .map(|&n| &items[n])
        .filter(|item| item.edges[0] <= cell[0] && item.edges[2] >= cell[2]);
    for item in covering {
        let piece = piece.get_or_insert(Instance {
            edges: cell,
            color: ground,
            outside: [0.0; 4],
            arc: [0.0; 4],
        });
        spilled |= item.cornered() && piece.cornered();
        if spilled {
            blended.push(Instance {
                edges: cell,
                ..*item
            });
        } else if item.cornered() {
            piece.outside = over(item.outside, piece.color);
            piece.color = over(item.color, piece.color);
            piece.arc = item.arc;
        } else {
            piece.color = over(item.color, piece.color);
            if piece.cornered() {
                piece.outside = over(item.color, piece.outside);
            }
        }
    }
    piece
}

/// Adds `piece` to `opaque`, joined to the piece above it of one look
/// and the same left and right edges when there is one; `above` holds the
/// band above's pieces left to right, `up` the first one not passed yet.
fn join_down(
    piece: Instance,
    above: &[usize],
    up: &mut usize,
    opaque: &mut Vec<Instance>,
    band: &mut Vec<usize>,
) {
    while above
        .get(*up)
        .is_some_and(|&n| opaque[n].edges[0] < piece.edges[0])
    {
        *up += 1;
    }
    if let Some(&n) = above.get(*up) {
        let last = &mut opaque[n];
        if last.edges[0] == piece.edges[0]
            && last.edges[2] == piece.edges[2]
            && last.edges[3] == piece.edges[1]
            && last.same_look(&piece)
        {
            last.edges[3] = piece.edges[3];
            band.push(n);
            return;
        }
    }
    band.push(opaque.len());
    opaque.push(piece);
}

/// Writes each layer's instances, its base flattened then its `under`
/// and `over` quads, as native endian `f32`s, with their ranges.
pub(crate) fn encode(
    layers: &[Layer],
    scale: f32,
    srgb: bool,
    flat: &mut Flat,
    bytes: &mut Vec<u8>,
    ranges: &mut Vec<Ranges>,
) {
    bytes.clear();
    ranges.clear();
    let mut count = 0u32;
    for layer in layers {
        flatten(&layer.base, scale, srgb, flat);
        let opaque = append(flat.opaque.iter().copied(), bytes, &mut count);
        let base = append(flat.blended.iter().copied(), bytes, &mut count);
        let under = append(instances(&layer.under, scale, srgb), bytes, &mut count);
        let over = append(instances(&layer.over, scale, srgb), bytes, &mut count);
        ranges.push(Ranges {
            opaque,
            base,
            under,
            over,
        });
    }
}

fn instances(quads: &[Quad], scale: f32, srgb: bool) -> impl Iterator<Item = Instance> + '_ {
    quads
        .iter()
        .filter_map(move |quad| Instance::of(quad, scale, srgb))
}

fn append(
    instances: impl Iterator<Item = Instance>,
    bytes: &mut Vec<u8>,
    count: &mut u32,
) -> Range<u32> {
    let start = *count;
    for instance in instances {
        instance.write(bytes);
        *count += 1;
    }
    start..*count
}

/// The corner's arc in physical pixels: the square snapped like a rect,
/// its radius the snapped square's shorter side, its center one radius
/// in from the square's corner on both axes, and the corner's code.
fn arc(corner: Corner, scale: f32) -> [f32; 4] {
    #[allow(clippy::cast_precision_loss)]
    let [left, top, right, bottom] = corner.square.to_physical(scale).map(|edge| edge as f32);
    let radius = (right - left).min(bottom - top).max(0.0);
    let (x, y, code) = match corner.at {
        CornerAt::TopLeft => (left + radius, top + radius, 1.0),
        CornerAt::TopRight => (right - radius, top + radius, 2.0),
        CornerAt::BottomLeft => (left + radius, bottom - radius, 3.0),
        CornerAt::BottomRight => (right - radius, bottom - radius, 4.0),
    };
    [x, y, radius, code]
}

fn floats_bytes(floats: &[f32; 4]) -> [u8; 16] {
    let mut out = [0; 16];
    for (chunk, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(floats) {
        *chunk = value.to_ne_bytes();
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::scene::{Rect, Rgba};

    fn floats(quad: Quad, scale: f32, srgb: bool) -> Vec<f32> {
        let mut bytes = Vec::new();
        if let Some(instance) = Instance::of(&quad, scale, srgb) {
            instance.write(&mut bytes);
        }
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_ne_bytes(*chunk))
            .collect()
    }

    #[test]
    fn one_instance_is_rect_then_premultiplied_color() {
        let quad = Quad::new(Rect::new(1.0, 2.0, 3.0, 4.0), Rgba::new(255, 0, 255, 51));
        let floats = floats(quad, 2.0, false);
        assert_eq!(floats.len() * 4, INSTANCE_BYTES);
        assert_eq!(
            floats,
            [
                2.0, 4.0, 8.0, 12.0, 0.2, 0.0, 0.2, 0.2, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0
            ]
        );
    }

    #[test]
    fn a_corner_puts_its_arcs_center_one_radius_in_from_the_corner() {
        let rect = Rect::new(10.0, 20.0, 4.0, 4.0);
        let outside = Rgba::rgb(0, 0, 255);
        let at = |at| {
            let quad = Quad {
                corner: Some(Corner {
                    at,
                    square: rect,
                    outside,
                }),
                ..Quad::new(rect, Rgba::rgb(255, 0, 0))
            };
            floats(quad, 2.0, false)[8..].to_vec()
        };
        assert_eq!(
            at(CornerAt::TopLeft),
            [0.0, 0.0, 1.0, 1.0, 28.0, 48.0, 8.0, 1.0]
        );
        assert_eq!(at(CornerAt::TopRight)[4..], [20.0, 48.0, 8.0, 2.0]);
        assert_eq!(at(CornerAt::BottomLeft)[4..], [28.0, 40.0, 8.0, 3.0]);
        assert_eq!(at(CornerAt::BottomRight)[4..], [20.0, 40.0, 8.0, 4.0]);
    }

    #[test]
    fn a_piece_of_a_square_takes_its_arc_from_the_whole_square() {
        let square = Rect::new(10.0, 20.0, 8.0, 8.0);
        let arc = |rect, at| {
            let quad = Quad {
                corner: Some(Corner {
                    at,
                    square,
                    outside: Rgba::rgb(0, 0, 255),
                }),
                ..Quad::new(rect, Rgba::rgb(255, 0, 0))
            };
            floats(quad, 1.5, false)
        };
        let lower = arc(Rect::new(10.0, 24.0, 8.0, 4.0), CornerAt::TopLeft);
        assert_eq!(lower[..4], [15.0, 36.0, 27.0, 42.0]);
        assert_eq!(lower[12..], [27.0, 42.0, 12.0, 1.0]);
        let left = arc(Rect::new(10.0, 20.0, 3.0, 8.0), CornerAt::BottomRight);
        assert_eq!(left[12..], [15.0, 30.0, 12.0, 4.0]);
    }

    #[test]
    fn layers_get_consecutive_ranges_and_empty_quads_are_dropped() {
        let quad = |width| Quad::new(Rect::new(0.0, 0.0, width, 1.0), Rgba::rgb(1, 2, 3));
        let first = Layer {
            under: vec![quad(1.0), quad(0.1)],
            over: vec![quad(2.0)],
            ..Layer::default()
        };
        let second = Layer {
            base: Base {
                color: Rgba::rgb(0, 0, 0),
                quads: vec![quad(5.0), quad(0.2)],
            },
            over: vec![quad(5.0)],
            ..Layer::default()
        };
        let (mut flat, mut bytes, mut ranges) = (Flat::default(), Vec::new(), Vec::new());
        encode(
            &[first, Layer::default(), second.clone()],
            1.0,
            true,
            &mut flat,
            &mut bytes,
            &mut ranges,
        );
        let at = |opaque, base, under, over| Ranges {
            opaque,
            base,
            under,
            over,
        };
        assert_eq!(
            ranges,
            [
                at(0..0, 0..0, 0..1, 1..2),
                at(2..2, 2..2, 2..2, 2..2),
                at(2..3, 3..3, 3..3, 3..4),
            ]
        );
        assert_eq!(bytes.len(), 4 * INSTANCE_BYTES);
        encode(&[second], 1.0, true, &mut flat, &mut bytes, &mut ranges);
        assert_eq!(ranges, [at(0..1, 1..1, 1..1, 1..2)]);
        assert_eq!(bytes.len(), 2 * INSTANCE_BYTES);
    }

    #[test]
    fn capacity_doubles_and_never_shrinks() {
        assert_eq!(grown_capacity(MIN_CAPACITY, 0), MIN_CAPACITY);
        assert_eq!(grown_capacity(MIN_CAPACITY, MIN_CAPACITY), MIN_CAPACITY);
        assert_eq!(
            grown_capacity(MIN_CAPACITY, MIN_CAPACITY + 1),
            2 * MIN_CAPACITY
        );
        assert_eq!(grown_capacity(MIN_CAPACITY, 1000), 1024);
        assert_eq!(grown_capacity(1024, 10), 1024);
    }

    const GROUND: Rgba = Rgba::rgb(30, 31, 34);

    fn flat(quads: Vec<Quad>) -> Flat {
        let mut flat = Flat::default();
        let base = Base {
            color: GROUND,
            quads,
        };
        flatten(&base, 1.0, false, &mut flat);
        flat
    }

    fn quad(x: f32, y: f32, width: f32, height: f32, color: Rgba) -> Quad {
        Quad::new(Rect::new(x, y, width, height), color)
    }

    fn edges(flat: &Flat) -> Vec<[i32; 4]> {
        flat.opaque.iter().map(|piece| piece.edges).collect()
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
    }

    #[test]
    fn a_base_without_quads_draws_nothing() {
        let flat = flat(Vec::new());
        assert_eq!(flat.opaque, [] as [Instance; 0]);
        assert_eq!(flat.blended, [] as [Instance; 0]);
    }

    #[test]
    fn nested_quads_cut_the_outer_one_around_the_inner() {
        let (outer, inner) = (Rgba::new(255, 0, 0, 40), Rgba::new(0, 255, 0, 40));
        let flat = flat(vec![
            quad(0.0, 0.0, 10.0, 10.0, outer),
            quad(2.0, 2.0, 4.0, 4.0, inner),
        ]);
        assert_eq!(
            edges(&flat),
            [
                [0, 0, 10, 2],
                [0, 2, 2, 6],
                [2, 2, 6, 6],
                [6, 2, 10, 6],
                [0, 6, 10, 10]
            ]
        );
        let ground = GROUND.for_target(false);
        let first = over(outer.premultiplied(false), ground);
        assert!(close(flat.opaque[0].color, first));
        assert!(close(
            flat.opaque[2].color,
            over(inner.premultiplied(false), first)
        ));
        assert_eq!(flat.blended, [] as [Instance; 0]);
    }

    #[test]
    fn touching_quads_of_one_look_join_across_and_down() {
        let color = Rgba::new(10, 20, 30, 50);
        let flat = flat(vec![
            quad(0.0, 0.0, 4.0, 2.0, color),
            quad(4.0, 0.0, 4.0, 2.0, color),
            quad(0.0, 2.0, 8.0, 3.0, color),
            quad(0.0, 5.0, 3.0, 1.0, color),
        ]);
        assert_eq!(edges(&flat), [[0, 0, 8, 5], [0, 5, 3, 6]]);
    }

    #[test]
    fn crossing_quads_blend_where_they_cross() {
        let (wide, tall) = (Rgba::new(255, 0, 0, 100), Rgba::new(0, 0, 255, 100));
        let flat = flat(vec![
            quad(0.0, 4.0, 12.0, 2.0, wide),
            quad(4.0, 0.0, 2.0, 12.0, tall),
        ]);
        assert_eq!(
            edges(&flat),
            [
                [4, 0, 6, 4],
                [0, 4, 4, 6],
                [4, 4, 6, 6],
                [6, 4, 12, 6],
                [4, 6, 6, 12]
            ]
        );
        assert!(flat.opaque[1].same_look(&flat.opaque[3]));
        assert!(!flat.opaque[1].same_look(&flat.opaque[2]));
    }

    fn corner(rect: Rect, color: Rgba, at: CornerAt, outside: Rgba) -> Quad {
        Quad {
            corner: Some(Corner {
                at,
                square: rect,
                outside,
            }),
            ..Quad::new(rect, color)
        }
    }

    #[test]
    fn corner_pieces_keep_their_square_and_composite_both_sides() {
        let (row, tint, outside) = (
            Rgba::new(200, 0, 0, 60),
            Rgba::new(0, 200, 0, 60),
            Rgba::new(0, 0, 200, 30),
        );
        let square = Rect::new(4.0, 0.0, 4.0, 4.0);
        let flat = flat(vec![
            quad(0.0, 2.0, 12.0, 1.0, row),
            corner(square, tint, CornerAt::TopLeft, outside),
        ]);
        let arc = arc(
            Corner {
                at: CornerAt::TopLeft,
                square,
                outside,
            },
            1.0,
        );
        let cornered: Vec<_> = flat.opaque.iter().filter(|p| p.cornered()).collect();
        assert_eq!(cornered.len(), 3);
        let bits = |arc: [f32; 4]| arc.map(f32::to_bits);
        assert!(cornered.iter().all(|piece| bits(piece.arc) == bits(arc)));
        let ground = GROUND.for_target(false);
        let under = over(row.premultiplied(false), ground);
        let middle = cornered
            .iter()
            .find(|piece| piece.edges == [4, 2, 8, 3])
            .expect("the piece over the row");
        assert!(close(middle.color, over(tint.premultiplied(false), under)));
        assert!(close(
            middle.outside,
            over(outside.premultiplied(false), under)
        ));
    }

    #[test]
    fn a_second_corner_over_a_cell_blends_over_the_first() {
        let rect = Rect::new(0.0, 0.0, 4.0, 4.0);
        let (first, second) = (Rgba::new(200, 0, 0, 60), Rgba::new(0, 200, 0, 60));
        let flat = flat(vec![
            corner(rect, first, CornerAt::TopLeft, Rgba::TRANSPARENT),
            corner(rect, second, CornerAt::BottomRight, Rgba::TRANSPARENT),
            quad(0.0, 0.0, 4.0, 4.0, Rgba::new(0, 0, 200, 60)),
        ]);
        assert_eq!(edges(&flat), [[0, 0, 4, 4]]);
        assert_eq!(flat.blended.len(), 2);
        assert!(flat.blended.iter().all(|piece| piece.edges == [0, 0, 4, 4]));
    }

    fn shade(piece: &Instance, x: i32, y: i32) -> [f32; 4] {
        if !piece.cornered() {
            return piece.color;
        }
        let [cx, cy, radius, code] = piece.arc;
        let (ox, oy) = match code {
            1.0 => (-1.0, -1.0),
            2.0 => (1.0, -1.0),
            3.0 => (-1.0, 1.0),
            _ => (1.0, 1.0),
        };
        #[allow(clippy::cast_precision_loss)]
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let (bx, by) = (((px - cx) * ox).max(0.0), ((py - cy) * oy).max(0.0));
        let coverage = (0.5 - (bx.hypot(by) - radius)).clamp(0.0, 1.0);
        [0, 1, 2, 3].map(|n| piece.outside[n] + (piece.color[n] - piece.outside[n]) * coverage)
    }

    fn inside(edges: [i32; 4], x: i32, y: i32) -> bool {
        edges[0] <= x && x < edges[2] && edges[1] <= y && y < edges[3]
    }

    fn arb_quad() -> impl Strategy<Value = Quad> {
        let at = prop_oneof![
            Just(CornerAt::TopLeft),
            Just(CornerAt::TopRight),
            Just(CornerAt::BottomLeft),
            Just(CornerAt::BottomRight),
        ];
        (
            (0u8..14, 0u8..14, 1u8..9, 1u8..9),
            any::<[u8; 3]>(),
            1u8..=255,
            proptest::option::of((at, any::<[u8; 4]>(), 0u8..3, 0u8..3)),
        )
            .prop_map(|((x, y, w, h), [r, g, b], a, corner)| {
                let rect = Rect::new(f32::from(x), f32::from(y), f32::from(w), f32::from(h));
                Quad {
                    corner: corner.map(|(at, outside, grow_w, grow_h)| Corner {
                        at,
                        square: Rect::new(
                            rect.x,
                            rect.y,
                            rect.width + f32::from(grow_w),
                            rect.height + f32::from(grow_h),
                        ),
                        outside: Rgba(outside),
                    }),
                    ..Quad::new(rect, Rgba::new(r, g, b, a))
                }
            })
    }

    proptest! {
        #[test]
        fn flattened_pieces_draw_what_blending_in_order_draws(
            quads in proptest::collection::vec(arb_quad(), 0..8),
            srgb in any::<bool>(),
        ) {
            let base = Base { color: GROUND, quads };
            let mut flat = Flat::default();
            flatten(&base, 1.0, srgb, &mut flat);
            let instances: Vec<Instance> = base
                .quads
                .iter()
                .filter_map(|quad| Instance::of(quad, 1.0, srgb))
                .collect();
            let ground = GROUND.for_target(srgb);
            for y in -1..24 {
                for x in -1..24 {
                    let covered: Vec<&Instance> =
                        instances.iter().filter(|i| inside(i.edges, x, y)).collect();
                    let pieces: Vec<&Instance> =
                        flat.opaque.iter().filter(|p| inside(p.edges, x, y)).collect();
                    prop_assert!(pieces.len() <= 1, "pieces overlap at {x}, {y}");
                    prop_assert_eq!(covered.is_empty(), pieces.is_empty(), "at {}, {}", x, y);
                    let Some(piece) = pieces.first() else {
                        prop_assert!(!flat.blended.iter().any(|p| inside(p.edges, x, y)));
                        continue;
                    };
                    let want = covered
                        .iter()
                        .fold(ground, |dst, item| over(shade(item, x, y), dst));
                    let got = flat
                        .blended
                        .iter()
                        .filter(|p| inside(p.edges, x, y))
                        .fold(shade(piece, x, y), |dst, item| over(shade(item, x, y), dst));
                    prop_assert!(
                        want.iter().zip(got).all(|(a, b)| (a - b).abs() < 1e-4),
                        "at {x}, {y}: {want:?} blended, {got:?} flattened"
                    );
                }
            }
        }
    }
}

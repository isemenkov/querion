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
use crate::scene::{Corner, CornerAt, Quad, is_empty};

pub(crate) const INSTANCE_BYTES: usize = 64;
const UNIFORM_BYTES: u64 = 16;
const MIN_CAPACITY: u64 = 64;

/// Rectangles drawn as instanced triangle strips, one instance each,
/// from one buffer filled once per frame.
#[derive(Debug)]
pub(crate) struct QuadPass {
    pipeline: RenderPipeline,
    uniform: Buffer,
    bind_group: BindGroup,
    instances: Buffer,
    capacity: u64,
    bytes: Vec<u8>,
    ranges: Vec<Range<u32>>,
    srgb: bool,
    size: (u32, u32),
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
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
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
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
        });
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
            pipeline,
            uniform,
            bind_group,
            instances: instance_buffer(gpu, MIN_CAPACITY),
            capacity: MIN_CAPACITY,
            bytes: Vec::new(),
            ranges: Vec::new(),
            srgb: format.is_srgb(),
            size: (0, 0),
        }
    }

    /// Fills the instance buffer from `groups`; group `n` is drawn by
    /// `render(pass, n)`.
    pub(crate) fn prepare<'a>(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        scale: f32,
        groups: impl IntoIterator<Item = &'a [Quad]>,
    ) {
        encode(groups, scale, self.srgb, &mut self.bytes, &mut self.ranges);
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

    pub(crate) fn render(&self, pass: &mut RenderPass<'_>, group: usize) {
        let Some(range) = self.ranges.get(group).filter(|range| !range.is_empty()) else {
            return;
        };
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..4, range.clone());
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

/// Writes one instance per non-empty quad: physical
/// `[left, top, right, bottom]`, the premultiplied color, the
/// premultiplied color outside its corner and the corner's arc as
/// `[center x, center y, radius, outward]` (`outward` 0 for none, else
/// 1 to 4 for top left, top right, bottom left, bottom right), as
/// native endian `f32`s, with the instance range of each group.
pub(crate) fn encode<'a>(
    groups: impl IntoIterator<Item = &'a [Quad]>,
    scale: f32,
    srgb: bool,
    bytes: &mut Vec<u8>,
    ranges: &mut Vec<Range<u32>>,
) {
    bytes.clear();
    ranges.clear();
    let mut count = 0u32;
    for group in groups {
        let start = count;
        for quad in group {
            let edges = quad.rect.to_physical(scale);
            if is_empty(edges) {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let rect = edges.map(|edge| edge as f32);
            bytes.extend(floats_bytes(&rect));
            bytes.extend(floats_bytes(&quad.color.premultiplied(srgb)));
            let (outside, arc) = quad.corner.map_or(([0.0; 4], [0.0; 4]), |corner| {
                (corner.outside.premultiplied(srgb), arc(corner, scale))
            });
            bytes.extend(floats_bytes(&outside));
            bytes.extend(floats_bytes(&arc));
            count += 1;
        }
        ranges.push(start..count);
    }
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
    use super::*;
    use crate::scene::{Rect, Rgba};

    fn floats(bytes: &[u8]) -> Vec<f32> {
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
        let (mut bytes, mut ranges) = (Vec::new(), Vec::new());
        encode([&[quad][..]], 2.0, false, &mut bytes, &mut ranges);
        assert_eq!(bytes.len(), INSTANCE_BYTES);
        assert_eq!(
            floats(&bytes),
            [
                2.0, 4.0, 8.0, 12.0, 0.2, 0.0, 0.2, 0.2, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0
            ]
        );
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], 0..1);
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
            let (mut bytes, mut ranges) = (Vec::new(), Vec::new());
            encode([&[quad][..]], 2.0, false, &mut bytes, &mut ranges);
            floats(&bytes)[8..].to_vec()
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
            let (mut bytes, mut ranges) = (Vec::new(), Vec::new());
            encode([&[quad][..]], 1.5, false, &mut bytes, &mut ranges);
            floats(&bytes)
        };
        let lower = arc(Rect::new(10.0, 24.0, 8.0, 4.0), CornerAt::TopLeft);
        assert_eq!(lower[..4], [15.0, 36.0, 27.0, 42.0]);
        assert_eq!(lower[12..], [27.0, 42.0, 12.0, 1.0]);
        let left = arc(Rect::new(10.0, 20.0, 3.0, 8.0), CornerAt::BottomRight);
        assert_eq!(left[12..], [15.0, 30.0, 12.0, 4.0]);
    }

    #[test]
    fn groups_get_consecutive_ranges_and_empty_quads_are_dropped() {
        let quad = |width| Quad::new(Rect::new(0.0, 0.0, width, 1.0), Rgba::rgb(1, 2, 3));
        let first = [quad(1.0), quad(0.1), quad(2.0)];
        let second: [Quad; 0] = [];
        let third = [quad(5.0)];
        let (mut bytes, mut ranges) = (Vec::new(), Vec::new());
        encode(
            [&first[..], &second[..], &third[..]],
            1.0,
            true,
            &mut bytes,
            &mut ranges,
        );
        assert_eq!(ranges, [0..2, 2..2, 2..3]);
        assert_eq!(bytes.len(), 3 * INSTANCE_BYTES);
        encode([&third[..]], 1.0, true, &mut bytes, &mut ranges);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], 0..1);
        assert_eq!(bytes.len(), INSTANCE_BYTES);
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
}

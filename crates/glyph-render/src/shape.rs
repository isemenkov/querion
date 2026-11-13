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
use crate::quad::grown_capacity;
use crate::scene::Shape;

pub(crate) const INSTANCE_BYTES: usize = 68;
const UNIFORM_BYTES: u64 = 16;
const MIN_CAPACITY: u64 = 64;
/// Physical pixels a cubic may be from the quadratics drawn for it.
pub(crate) const MAX_CURVE_ERROR: f32 = 0.25;
const MIN_PIECES: u32 = 2;
const MAX_PIECES: u32 = 64;
const MIN_STROKE: f32 = 0.5;
/// Past the shape's edge the coverage `0.5 - d` reaches zero at half a
/// pixel; one pixel leaves room for rounding.
const MARGIN: f32 = 1.0;

pub(crate) type Point = [f32; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Segment = 0,
    Quadratic = 1,
    Disc = 2,
    Ring = 3,
    RoundBox = 4,
}

/// One shape as the shader reads it, in physical pixels. `points` are a
/// segment's ends, a quadratic's start, control and end, a circle's
/// center, or a box's center and half size; unused ones are zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Instance {
    pub(crate) kind: Kind,
    pub(crate) bounds: [f32; 4],
    pub(crate) points: [Point; 3],
    pub(crate) half_width: f32,
    pub(crate) radius: f32,
    pub(crate) color: [f32; 4],
}

impl Instance {
    fn new(kind: Kind, points: [Point; 3], half_width: f32, radius: f32, color: [f32; 4]) -> Self {
        let corners: &[Point] = match kind {
            Kind::Segment => &points[..2],
            Kind::Quadratic => &points,
            Kind::Disc | Kind::Ring | Kind::RoundBox => &points[..1],
        };
        let reach = MARGIN
            + match kind {
                Kind::Segment | Kind::Quadratic => half_width,
                Kind::Disc => radius,
                Kind::Ring => radius + half_width,
                Kind::RoundBox => 0.0,
            };
        let (extent_x, extent_y) = match kind {
            Kind::RoundBox => (points[1][0] + reach, points[1][1] + reach),
            _ => (reach, reach),
        };
        let mut bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for &[x, y] in corners {
            bounds[0] = bounds[0].min(x - extent_x);
            bounds[1] = bounds[1].min(y - extent_y);
            bounds[2] = bounds[2].max(x + extent_x);
            bounds[3] = bounds[3].max(y + extent_y);
        }
        Self {
            kind,
            bounds,
            points,
            half_width,
            radius,
            color,
        }
    }

    fn write(&self, bytes: &mut Vec<u8>) {
        let [a, b, c] = self.points;
        let floats = [
            self.bounds[0],
            self.bounds[1],
            self.bounds[2],
            self.bounds[3],
            a[0],
            a[1],
            b[0],
            b[1],
            c[0],
            c[1],
            self.half_width,
            self.radius,
            self.color[0],
            self.color[1],
            self.color[2],
            self.color[3],
        ];
        for value in floats {
            bytes.extend(value.to_ne_bytes());
        }
        bytes.extend((self.kind as u32).to_ne_bytes());
    }
}

fn physical((x, y): (f32, f32), scale: f32) -> Point {
    [x * scale, y * scale]
}

fn half_stroke(width: f32, scale: f32) -> f32 {
    (width * scale).max(MIN_STROKE) / 2.0
}

/// Appends the instances drawing `shape`; none when a value is not
/// finite, a filled circle has no radius or a box no area.
pub(crate) fn instances(shape: &Shape, scale: f32, srgb: bool, out: &mut Vec<Instance>) {
    let sizes = match *shape {
        Shape::Segment { width, .. } | Shape::Curve { width, .. } => [width, 0.0],
        Shape::Circle { radius, ring, .. } => [radius, ring.unwrap_or(0.0)],
        Shape::RoundBox { radius, .. } => [radius, 0.0],
    };
    if !sizes.iter().all(|size| size.is_finite()) {
        return;
    }
    match *shape {
        Shape::Segment {
            from,
            to,
            width,
            color,
        } => {
            let points = [physical(from, scale), physical(to, scale), [0.0; 2]];
            let half_width = half_stroke(width, scale);
            push(
                out,
                Instance::new(
                    Kind::Segment,
                    points,
                    half_width,
                    0.0,
                    color.premultiplied(srgb),
                ),
            );
        }
        Shape::Curve {
            from,
            c1,
            c2,
            to,
            width,
            color,
        } => {
            let cubic = [from, c1, c2, to].map(|point| physical(point, scale));
            if !cubic.iter().flatten().all(|value| value.is_finite()) {
                return;
            }
            let half_width = half_stroke(width, scale);
            let color = color.premultiplied(srgb);
            for quadratic in quadratics(cubic) {
                push(
                    out,
                    Instance::new(Kind::Quadratic, quadratic, half_width, 0.0, color),
                );
            }
        }
        Shape::Circle {
            center,
            radius,
            ring,
            color,
        } => {
            let points = [physical(center, scale), [0.0; 2], [0.0; 2]];
            let radius = (radius * scale).max(0.0);
            let color = color.premultiplied(srgb);
            let instance = match ring {
                Some(width) => {
                    Instance::new(Kind::Ring, points, half_stroke(width, scale), radius, color)
                }
                None if radius > 0.0 => Instance::new(Kind::Disc, points, 0.0, radius, color),
                None => return,
            };
            push(out, instance);
        }
        Shape::RoundBox {
            rect,
            radius,
            color,
        } => {
            let half = [rect.width * scale / 2.0, rect.height * scale / 2.0];
            if !(half[0] > 0.0 && half[1] > 0.0) {
                return;
            }
            let center = [rect.x * scale + half[0], rect.y * scale + half[1]];
            let radius = (radius * scale).clamp(0.0, half[0].min(half[1]));
            push(
                out,
                Instance::new(
                    Kind::RoundBox,
                    [center, half, [0.0; 2]],
                    0.0,
                    radius,
                    color.premultiplied(srgb),
                ),
            );
        }
    }
}

fn push(out: &mut Vec<Instance>, instance: Instance) {
    let finite = instance
        .bounds
        .iter()
        .chain(instance.points.iter().flatten())
        .chain([&instance.half_width, &instance.radius])
        .all(|value| value.is_finite());
    if finite {
        out.push(instance);
    }
}

/// How many equal parameter steps keep each piece's quadratic within
/// `MAX_CURVE_ERROR` of the cubic: a cubic and the quadratic sharing its
/// ends with control `(3 (p1 + p2) - p0 - p3) / 4` differ by at most
/// `√3 / 36 · |p3 - 3 p2 + 3 p1 - p0|`, and that third difference
/// shrinks with the cube of the step.
pub(crate) fn pieces([p0, p1, p2, p3]: [Point; 4]) -> u32 {
    let third = [0, 1].map(|i| p3[i] - 3.0 * p2[i] + 3.0 * p1[i] - p0[i]);
    let error = 3.0f32.sqrt() / 36.0 * third[0].hypot(third[1]);
    let needed = (error / MAX_CURVE_ERROR).cbrt().ceil();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let needed = if needed.is_finite() {
        needed.min(MAX_PIECES as f32) as u32
    } else {
        MAX_PIECES
    };
    needed.clamp(MIN_PIECES, MAX_PIECES)
}

pub(crate) fn cubic_at([p0, p1, p2, p3]: [Point; 4], t: f32) -> Point {
    let s = 1.0 - t;
    let weights = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
    [0, 1]
        .map(|i| weights[0] * p0[i] + weights[1] * p1[i] + weights[2] * p2[i] + weights[3] * p3[i])
}

fn cubic_tangent([p0, p1, p2, p3]: [Point; 4], t: f32) -> Point {
    let s = 1.0 - t;
    [0, 1].map(|i| {
        3.0 * (s * s * (p1[i] - p0[i]) + 2.0 * s * t * (p2[i] - p1[i]) + t * t * (p3[i] - p2[i]))
    })
}

/// The cubic split into `pieces` equal parameter steps, each as the
/// quadratic `[start, control, end]` closest at its middle.
pub(crate) fn quadratics(cubic: [Point; 4]) -> impl Iterator<Item = [Point; 3]> {
    let count = pieces(cubic);
    #[allow(clippy::cast_precision_loss)]
    let step = 1.0 / count as f32;
    (0..count).map(move |n| {
        #[allow(clippy::cast_precision_loss)]
        let (t0, t1) = (n as f32 * step, (n + 1) as f32 * step);
        let start = if n == 0 {
            cubic[0]
        } else {
            cubic_at(cubic, t0)
        };
        let end = if n + 1 == count {
            cubic[3]
        } else {
            cubic_at(cubic, t1)
        };
        let (d0, d1) = (cubic_tangent(cubic, t0), cubic_tangent(cubic, t1));
        let c1 = [0, 1].map(|i| start[i] + d0[i] * step / 3.0);
        let c2 = [0, 1].map(|i| end[i] - d1[i] * step / 3.0);
        let control = [0, 1].map(|i| (3.0 * (c1[i] + c2[i]) - start[i] - end[i]) / 4.0);
        [start, control, end]
    })
}

/// Fills `bytes` with the instances of every shape in `groups`, with the
/// instance range of each group.
pub(crate) fn encode<'a>(
    groups: impl IntoIterator<Item = &'a [Shape]>,
    scale: f32,
    srgb: bool,
    scratch: &mut Vec<Instance>,
    bytes: &mut Vec<u8>,
    ranges: &mut Vec<Range<u32>>,
) {
    bytes.clear();
    ranges.clear();
    let mut count = 0u32;
    for group in groups {
        let start = count;
        for shape in group {
            scratch.clear();
            instances(shape, scale, srgb, scratch);
            for instance in scratch.iter() {
                instance.write(bytes);
                count += 1;
            }
        }
        ranges.push(start..count);
    }
}

/// Shapes drawn from signed distance fields: one instance per piece, a
/// quad over its bounds, from one buffer filled once per frame.
#[derive(Debug)]
pub(crate) struct ShapePass {
    pipeline: RenderPipeline,
    uniform: Buffer,
    bind_group: BindGroup,
    instances: Buffer,
    capacity: u64,
    scratch: Vec<Instance>,
    bytes: Vec<u8>,
    ranges: Vec<Range<u32>>,
    srgb: bool,
    size: (u32, u32),
}

impl ShapePass {
    pub(crate) fn new(gpu: &Gpu, format: TextureFormat) -> Self {
        let device = gpu.device();
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("shapes"),
            source: ShaderSource::Wgsl(Cow::Borrowed(include_str!("shape.wgsl"))),
        });
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("shapes"),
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
            label: Some("shapes"),
            bind_group_layouts: &[Some(&layout)],
            ..PipelineLayoutDescriptor::default()
        });
        let float4 = |n: u32| VertexAttribute {
            format: VertexFormat::Float32x4,
            offset: u64::from(n) * 16,
            shader_location: n,
        };
        let attributes = [
            float4(0),
            float4(1),
            float4(2),
            float4(3),
            VertexAttribute {
                format: VertexFormat::Uint32,
                offset: 64,
                shader_location: 4,
            },
        ];
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("shapes"),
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
            label: Some("shape viewport"),
            size: UNIFORM_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("shapes"),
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
            scratch: Vec::new(),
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
        groups: impl IntoIterator<Item = &'a [Shape]>,
    ) {
        encode(
            groups,
            scale,
            self.srgb,
            &mut self.scratch,
            &mut self.bytes,
            &mut self.ranges,
        );
        if size != self.size {
            self.size = size;
            #[allow(clippy::cast_precision_loss)]
            let floats = [size.0 as f32, size.1 as f32, 0.0, 0.0];
            let bytes: Vec<u8> = floats
                .iter()
                .flat_map(|value| value.to_ne_bytes())
                .collect();
            gpu.queue().write_buffer(&self.uniform, 0, &bytes);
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
        label: Some("shape instances"),
        size: capacity * INSTANCE_BYTES as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::scene::{Rect, Rgba};

    const RED: Rgba = Rgba::new(255, 0, 0, 51);

    fn floats(bytes: &[u8]) -> Vec<f32> {
        bytes[..64]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_ne_bytes(*chunk))
            .collect()
    }

    fn kind(bytes: &[u8]) -> u32 {
        let mut word = [0; 4];
        word.copy_from_slice(&bytes[64..68]);
        u32::from_ne_bytes(word)
    }

    fn of(shape: Shape, scale: f32) -> Vec<Instance> {
        let mut out = Vec::new();
        instances(&shape, scale, false, &mut out);
        out
    }

    fn quadratic_at([start, control, end]: [Point; 3], t: f32) -> Point {
        let s = 1.0 - t;
        [0, 1].map(|i| s * s * start[i] + 2.0 * s * t * control[i] + t * t * end[i])
    }

    fn distance(p: Point, q: Point) -> f32 {
        (p[0] - q[0]).hypot(p[1] - q[1])
    }

    fn inside(bounds: [f32; 4], [x, y]: Point, reach: f32) -> bool {
        bounds[0] <= x - reach
            && bounds[1] <= y - reach
            && x + reach <= bounds[2]
            && y + reach <= bounds[3]
    }

    #[test]
    fn a_segment_is_bounds_points_stroke_color_then_kind() {
        let segment = Shape::Segment {
            from: (1.0, 2.0),
            to: (5.0, 3.0),
            width: 1.0,
            color: RED,
        };
        let (mut scratch, mut bytes, mut ranges) = (Vec::new(), Vec::new(), Vec::new());
        encode(
            [&[segment][..]],
            2.0,
            false,
            &mut scratch,
            &mut bytes,
            &mut ranges,
        );
        assert_eq!(bytes.len(), INSTANCE_BYTES);
        assert_eq!(
            floats(&bytes),
            [
                0.0, 2.0, 12.0, 8.0, 2.0, 4.0, 10.0, 6.0, 0.0, 0.0, 1.0, 0.0, 0.2, 0.0, 0.0, 0.2
            ]
        );
        assert_eq!(kind(&bytes), Kind::Segment as u32);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], 0..1);
    }

    #[test]
    fn circles_rings_and_boxes_in_physical_pixels() {
        let disc = of(
            Shape::Circle {
                center: (10.0, 10.0),
                radius: 3.0,
                ring: None,
                color: RED,
            },
            2.0,
        );
        assert_eq!(disc.len(), 1);
        assert_eq!(disc[0].kind, Kind::Disc);
        assert_eq!(disc[0].points[0], [20.0, 20.0]);
        assert_eq!(disc[0].radius, 6.0);
        assert_eq!(disc[0].bounds, [13.0, 13.0, 27.0, 27.0]);
        let ring = of(
            Shape::Circle {
                center: (10.0, 10.0),
                radius: 3.0,
                ring: Some(2.0),
                color: RED,
            },
            1.0,
        );
        assert_eq!(ring[0].kind, Kind::Ring);
        assert_eq!((ring[0].radius, ring[0].half_width), (3.0, 1.0));
        assert_eq!(ring[0].bounds, [5.0, 5.0, 15.0, 15.0]);
        let round_box = of(
            Shape::RoundBox {
                rect: Rect::new(1.0, 2.0, 10.0, 4.0),
                radius: 5.0,
                color: RED,
            },
            1.5,
        );
        assert_eq!(round_box[0].kind, Kind::RoundBox);
        assert_eq!(round_box[0].points[..2], [[9.0, 6.0], [7.5, 3.0]]);
        assert_eq!(round_box[0].radius, 3.0);
        assert_eq!(round_box[0].bounds, [0.5, 2.0, 17.5, 10.0]);
    }

    #[test]
    fn thin_strokes_are_raised_to_half_a_pixel() {
        let line = |width| Shape::Segment {
            from: (0.0, 0.0),
            to: (4.0, 0.0),
            width,
            color: RED,
        };
        assert_eq!(of(line(0.1), 1.25)[0].half_width, 0.25);
        assert_eq!(of(line(0.0), 1.0)[0].half_width, 0.25);
        assert_eq!(of(line(1.0), 1.25)[0].half_width, 0.625);
        let ring = Shape::Circle {
            center: (0.0, 0.0),
            radius: 4.0,
            ring: Some(0.2),
            color: RED,
        };
        assert_eq!(of(ring, 1.0)[0].half_width, 0.25);
    }

    #[test]
    fn invalid_shapes_are_dropped_and_groups_keep_their_ranges() {
        let dropped = [
            Shape::Segment {
                from: (f32::NAN, 0.0),
                to: (1.0, 1.0),
                width: 1.0,
                color: RED,
            },
            Shape::Segment {
                from: (0.0, 0.0),
                to: (1.0, 1.0),
                width: f32::INFINITY,
                color: RED,
            },
            Shape::Curve {
                from: (0.0, 0.0),
                c1: (f32::INFINITY, 0.0),
                c2: (1.0, 1.0),
                to: (2.0, 2.0),
                width: 1.0,
                color: RED,
            },
            Shape::Circle {
                center: (0.0, 0.0),
                radius: 0.0,
                ring: None,
                color: RED,
            },
            Shape::Circle {
                center: (0.0, 0.0),
                radius: 2.0,
                ring: Some(f32::NAN),
                color: RED,
            },
            Shape::RoundBox {
                rect: Rect::new(0.0, 0.0, 0.0, 4.0),
                radius: 1.0,
                color: RED,
            },
            Shape::RoundBox {
                rect: Rect::new(0.0, 0.0, 4.0, -1.0),
                radius: 1.0,
                color: RED,
            },
        ];
        for shape in dropped {
            assert!(of(shape, 1.0).is_empty(), "{shape:?}");
        }
        let dot = Shape::Circle {
            center: (1.0, 1.0),
            radius: 0.0,
            ring: Some(2.0),
            color: RED,
        };
        let curve = Shape::Curve {
            from: (0.0, 0.0),
            c1: (0.0, 10.0),
            c2: (10.0, 10.0),
            to: (10.0, 20.0),
            width: 1.0,
            color: RED,
        };
        let (mut scratch, mut bytes, mut ranges) = (Vec::new(), Vec::new(), Vec::new());
        encode(
            [&[dot, dropped[0]][..], &[][..], &[curve][..]],
            1.0,
            true,
            &mut scratch,
            &mut bytes,
            &mut ranges,
        );
        assert_eq!(ranges, [0..1, 1..1, 1..3]);
        assert_eq!(bytes.len(), 3 * INSTANCE_BYTES);
        assert_eq!(kind(&bytes[INSTANCE_BYTES..]), Kind::Quadratic as u32);
    }

    #[test]
    fn a_curve_is_two_quadratics_or_more_when_bent_hard() {
        let s_curve = [[0.0, 0.0], [0.0, 10.0], [16.0, 10.0], [16.0, 20.0]];
        let pieces_of = |cubic| quadratics(cubic).count();
        assert_eq!(pieces_of(s_curve), 2);
        assert_eq!(pieces_of([[0.0, 0.0]; 4]), 2);
        let wide = s_curve.map(|[x, y]| [x * 40.0, y * 40.0]);
        assert!(pieces_of(wide) > 2);
        let huge = [[0.0, 0.0], [1e30, 0.0], [-1e30, 0.0], [0.0, 0.0]];
        assert_eq!(pieces_of(huge), MAX_PIECES as usize);
        let first = quadratics(s_curve).next();
        assert_eq!(first.map(|q| q[0]), Some(s_curve[0]));
        assert_eq!(quadratics(s_curve).last().map(|q| q[2]), Some(s_curve[3]));
    }

    fn point() -> impl Strategy<Value = Point> {
        [-4000.0f32..4000.0, -4000.0f32..4000.0]
    }

    proptest! {
        #[test]
        fn quadratics_stay_within_the_error_of_the_cubic(
            cubic in [point(), point(), point(), point()],
        ) {
            let pieces: Vec<[Point; 3]> = quadratics(cubic).collect();
            #[allow(clippy::cast_precision_loss)]
            let count = pieces.len() as f32;
            for window in pieces.windows(2) {
                prop_assert!(distance(window[0][2], window[1][0]) < 1e-6);
            }
            for (n, piece) in (0u8..).zip(&pieces) {
                for k in 0..=16u8 {
                    let local = f32::from(k) / 16.0;
                    let t = (f32::from(n) + local) / count;
                    let gap = distance(cubic_at(cubic, t), quadratic_at(*piece, local));
                    prop_assert!(gap <= MAX_CURVE_ERROR + 0.01, "{gap} at piece {n}, t {local}");
                }
            }
        }

        #[test]
        fn bounds_hold_every_point_of_the_shape_and_its_stroke(
            cubic in [point(), point(), point(), point()],
            center in point(),
            width in 0.0f32..20.0,
            radius in 0.0f32..200.0,
            scale in prop::sample::select(vec![1.0f32, 1.25, 1.5, 2.0]),
        ) {
            let logical = cubic.map(|[x, y]| (x, y));
            let curve = of(
                Shape::Curve {
                    from: logical[0],
                    c1: logical[1],
                    c2: logical[2],
                    to: logical[3],
                    width,
                    color: RED,
                },
                scale,
            );
            let half_width = half_stroke(width, scale);
            let physical = cubic.map(|[x, y]| [x * scale, y * scale]);
            #[allow(clippy::cast_precision_loss)]
            let count = curve.len() as f32;
            for (n, piece) in (0u8..).zip(&curve) {
                for k in 0..=16u8 {
                    let t = (f32::from(n) + f32::from(k) / 16.0) / count;
                    let reach = half_width + 0.5 - MAX_CURVE_ERROR;
                    prop_assert!(inside(piece.bounds, cubic_at(physical, t), reach));
                }
            }
            let segment = of(
                Shape::Segment {
                    from: logical[0],
                    to: logical[1],
                    width,
                    color: RED,
                },
                scale,
            );
            for k in 0..=16u8 {
                let t = f32::from(k) / 16.0;
                let p = [0, 1].map(|i| physical[0][i] + (physical[1][i] - physical[0][i]) * t);
                prop_assert!(inside(segment[0].bounds, p, half_width + 0.5));
            }
            let ring = of(
                Shape::Circle {
                    center: (center[0], center[1]),
                    radius,
                    ring: Some(width),
                    color: RED,
                },
                scale,
            );
            let reach = radius * scale + half_width + 0.5;
            let middle = [center[0] * scale, center[1] * scale];
            for [dx, dy] in [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]] {
                let p = [middle[0] + dx * reach, middle[1] + dy * reach];
                prop_assert!(inside(ring[0].bounds, p, 0.0));
            }
            let round_box = of(
                Shape::RoundBox {
                    rect: Rect::new(center[0], center[1], width + 1.0, radius + 1.0),
                    radius: width,
                    color: RED,
                },
                scale,
            );
            let left_top = [center[0] * scale, center[1] * scale];
            let right_bottom = [
                (center[0] + width + 1.0) * scale,
                (center[1] + radius + 1.0) * scale,
            ];
            prop_assert!(inside(round_box[0].bounds, left_top, 0.5));
            prop_assert!(inside(round_box[0].bounds, right_bottom, 0.5));
        }
    }
}

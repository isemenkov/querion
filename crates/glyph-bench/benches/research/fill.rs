//! Bench-only stand-ins for the candidates of change 164: the code
//! block quads cut out of a scene and drawn by copies of the quad
//! pipeline, blended or opaque; none of this is product code.

use std::borrow::Cow;
use std::num::NonZeroU64;

use glyph_render::{CornerAt, Gpu, Layer, Quad, Rgba, Scene, Shape};
use wgpu::util::{BufferInitDescriptor, DeviceExt};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingType, BlendState, Buffer, BufferBindingType, BufferUsages, Color,
    ColorTargetState, ColorWrites, CommandEncoderDescriptor, FragmentState, LoadOp,
    MultisampleState, Operations, PipelineCompilationOptions, PipelineLayoutDescriptor, PollType,
    PrimitiveState, PrimitiveTopology, RenderPass, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipeline, RenderPipelineDescriptor, ShaderModuleDescriptor, ShaderSource, ShaderStages,
    StoreOp, TextureFormat, TextureView, VertexAttribute, VertexBufferLayout, VertexFormat,
    VertexState, VertexStepMode,
};

const INSTANCE_BYTES: u64 = 64;

/// A quad in physical pixels with its colors as the shader takes them:
/// premultiplied, linear on an sRGB target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fill {
    pub(crate) edges: [i32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) corner: Option<Round>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Round {
    at: CornerAt,
    square: [i32; 4],
    outside: [f32; 4],
}

fn premultiplied(color: Rgba, srgb: bool) -> [f32; 4] {
    let [r, g, b, a] = color.for_target(srgb);
    [r * a, g * a, b * a, a]
}

fn same(a: [f32; 4], b: [f32; 4]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

/// `src` over `dst`, both premultiplied.
fn over(src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    let keep = 1.0 - src[3];
    [0, 1, 2, 3].map(|n| src[n] + dst[n] * keep)
}

impl Fill {
    pub(crate) fn of(quad: &Quad, scale: f32, srgb: bool) -> Option<Self> {
        let edges = quad.rect.to_physical(scale);
        if edges[2] <= edges[0] || edges[3] <= edges[1] {
            return None;
        }
        Some(Self {
            edges,
            color: premultiplied(quad.color, srgb),
            corner: quad.corner.map(|corner| Round {
                at: corner.at,
                square: corner.square.to_physical(scale),
                outside: premultiplied(corner.outside, srgb),
            }),
        })
    }

    fn bytes(&self, out: &mut Vec<u8>) {
        #[allow(clippy::cast_precision_loss)]
        let rect = self.edges.map(|edge| edge as f32);
        let (outside, arc) = self.corner.map_or(([0.0; 4], [0.0; 4]), |corner| {
            #[allow(clippy::cast_precision_loss)]
            let [left, top, right, bottom] = corner.square.map(|edge| edge as f32);
            let radius = (right - left).min(bottom - top).max(0.0);
            let (x, y, code) = match corner.at {
                CornerAt::TopLeft => (left + radius, top + radius, 1.0),
                CornerAt::TopRight => (right - radius, top + radius, 2.0),
                CornerAt::BottomLeft => (left + radius, bottom - radius, 3.0),
                CornerAt::BottomRight => (right - radius, bottom - radius, 4.0),
            };
            (corner.outside, [x, y, radius, code])
        });
        for floats in [rect, self.color, outside, arc] {
            for value in floats {
                out.extend(value.to_ne_bytes());
            }
        }
    }
}

/// The scene cut around its code block tints: what is drawn before
/// them, the tints, and what is drawn after them.
#[derive(Clone, Debug)]
pub(crate) struct Split {
    pub(crate) before: Scene,
    pub(crate) blocks: Vec<Quad>,
    pub(crate) after: Scene,
}

/// Cuts `scene` at the one run of quads of `tints` colors; `None` when
/// the scene has none, panics when they are not one run.
pub(crate) fn split(scene: &Scene, tints: &[Rgba]) -> Option<Split> {
    let tinted = |quad: &Quad| tints.contains(&quad.color);
    let at = scene
        .layers
        .iter()
        .position(|layer| layer.under.iter().any(tinted))?;
    for (n, layer) in scene.layers.iter().enumerate() {
        assert!(
            !layer.over.iter().any(tinted) && (n == at || !layer.under.iter().any(tinted)),
            "code block tints outside the under quads of layer {at}"
        );
    }
    let layer = &scene.layers[at];
    let start = layer.under.iter().position(tinted)?;
    let end = start
        + layer.under[start..]
            .iter()
            .take_while(|q| tinted(q))
            .count();
    assert!(
        !layer.under[end..].iter().any(tinted),
        "code block tints are not one run"
    );
    let mut before = Scene {
        background: scene.background,
        layers: scene.layers[..at].to_vec(),
    };
    before.layers.push(Layer {
        under: layer.under[..start].to_vec(),
        ..Layer::default()
    });
    let mut after = Scene {
        background: scene.background,
        layers: vec![Layer {
            under: layer.under[end..].to_vec(),
            ..layer.clone()
        }],
    };
    after.layers.extend(scene.layers[at + 1..].iter().cloned());
    Some(Split {
        before,
        blocks: layer.under[start..end].to_vec(),
        after,
    })
}

/// What lies under a pixel before the tints: a plain quad, or something
/// that is not one color over its rectangle.
#[derive(Clone, Copy, Debug)]
enum Below {
    Plain([i32; 4], [f32; 4]),
    Mixed([i32; 4]),
}

fn shape_bounds(shape: &Shape, scale: f32) -> [i32; 4] {
    let (points, pad): (Vec<(f32, f32)>, f32) = match *shape {
        Shape::Segment {
            from, to, width, ..
        } => (vec![from, to], width),
        Shape::Curve {
            from,
            c1,
            c2,
            to,
            width,
            ..
        } => (vec![from, c1, c2, to], width),
        Shape::Circle {
            center,
            radius,
            ring,
            ..
        } => (vec![center], radius + ring.unwrap_or(0.0)),
        Shape::RoundBox { rect, .. } => (
            vec![
                (rect.x, rect.y),
                (rect.x + rect.width, rect.y + rect.height),
            ],
            0.0,
        ),
    };
    let pad = pad + 2.0 / scale;
    let fold = |pick: fn(f32, f32) -> f32, axis: fn(&(f32, f32)) -> f32, start: f32| {
        points.iter().map(axis).fold(start, pick)
    };
    let left = fold(f32::min, |p| p.0, f32::MAX) - pad;
    let top = fold(f32::min, |p| p.1, f32::MAX) - pad;
    let right = fold(f32::max, |p| p.0, f32::MIN) + pad;
    let bottom = fold(f32::max, |p| p.1, f32::MIN) + pad;
    #[allow(clippy::cast_possible_truncation)]
    [left, top, right, bottom].map(|v| (v * scale).round() as i32)
}

/// Everything `before` draws, in order.
fn below(before: &Scene, scale: f32, srgb: bool) -> Vec<Below> {
    let mut out = Vec::new();
    let quads = |quads: &[Quad], out: &mut Vec<Below>| {
        for quad in quads {
            if let Some(fill) = Fill::of(quad, scale, srgb) {
                out.push(match fill.corner {
                    None => Below::Plain(fill.edges, fill.color),
                    Some(_) => Below::Mixed(fill.edges),
                });
            }
        }
    };
    for layer in &before.layers {
        quads(&layer.under, &mut out);
        for image in &layer.images {
            out.push(Below::Mixed(image.rect.to_physical(scale)));
        }
        for shape in &layer.shapes {
            out.push(Below::Mixed(shape_bounds(shape, scale)));
        }
        for run in &layer.text {
            out.push(Below::Mixed(run.clip.to_physical(scale)));
        }
        quads(&layer.over, &mut out);
    }
    out
}

fn overlaps(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

fn contains(outer: [i32; 4], inner: [i32; 4]) -> bool {
    outer[0] <= inner[0] && outer[1] <= inner[1] && outer[2] >= inner[2] && outer[3] >= inner[3]
}

/// Candidate (b): the tints with what lies under them composited in, to
/// draw without blending, and those over something not one color, kept
/// to blend.
#[derive(Clone, Debug, Default)]
pub(crate) struct Flat {
    pub(crate) opaque: Vec<Fill>,
    pub(crate) blended: Vec<Fill>,
}

/// Each tint cut at the edges of the plain quads under it, each piece
/// composited over the background and those quads in draw order, pieces
/// of one color on a band joined again.
pub(crate) fn flatten(split: &Split, scale: f32, srgb: bool) -> Flat {
    let below = below(&split.before, scale, srgb);
    let background = premultiplied(split.before.background, srgb);
    let mut flat = Flat::default();
    let mut under: Vec<([i32; 4], [f32; 4])> = Vec::new();
    for quad in &split.blocks {
        let Some(fill) = Fill::of(quad, scale, srgb) else {
            continue;
        };
        under.clear();
        let mut mixed = false;
        for item in &below {
            match *item {
                Below::Plain(edges, color) if overlaps(edges, fill.edges) => {
                    under.push((edges, color));
                }
                Below::Mixed(edges) if overlaps(edges, fill.edges) => mixed = true,
                _ => {}
            }
        }
        if mixed {
            flat.blended.push(fill);
            continue;
        }
        let cuts = |lo: usize, hi: usize| {
            let mut cuts = vec![fill.edges[lo], fill.edges[hi]];
            for (edges, _) in &under {
                for edge in [edges[lo], edges[hi]] {
                    if edge > fill.edges[lo] && edge < fill.edges[hi] {
                        cuts.push(edge);
                    }
                }
            }
            cuts.sort_unstable();
            cuts.dedup();
            cuts
        };
        let (xs, ys) = (cuts(0, 2), cuts(1, 3));
        for band in ys.windows(2) {
            let mut run: Option<([i32; 4], [f32; 4])> = None;
            for column in xs.windows(2) {
                let cell = [column[0], band[0], column[1], band[1]];
                let dst = under
                    .iter()
                    .filter(|(edges, _)| contains(*edges, cell))
                    .fold(background, |dst, (_, color)| over(*color, dst));
                match &mut run {
                    Some((edges, color)) if same(*color, dst) => edges[2] = cell[2],
                    _ => {
                        if let Some((edges, color)) = run.take() {
                            flat.opaque.push(composited(&fill, edges, color));
                        }
                        run = Some((cell, dst));
                    }
                }
            }
            if let Some((edges, color)) = run {
                flat.opaque.push(composited(&fill, edges, color));
            }
        }
    }
    flat
}

fn composited(fill: &Fill, edges: [i32; 4], dst: [f32; 4]) -> Fill {
    Fill {
        edges,
        color: over(fill.color, dst),
        corner: fill.corner.map(|corner| Round {
            outside: over(corner.outside, dst),
            ..corner
        }),
    }
}

/// Candidates (d) and (e): fills of one look stacked edge to edge joined
/// into one, plain ones when `plain`, corner pieces of one corner when
/// `corners`.
pub(crate) fn merged(fills: &[Fill], plain: bool, corners: bool) -> Vec<Fill> {
    let key = |fill: &Fill| {
        let bits = |c: [f32; 4]| c.map(f32::to_bits);
        (
            fill.edges[0],
            fill.edges[2],
            bits(fill.color),
            fill.corner.map(|c| (c.at as u8, c.square, bits(c.outside))),
            fill.edges[1],
        )
    };
    let mut order: Vec<Fill> = fills.to_vec();
    order.sort_by_key(key);
    let mut out: Vec<Fill> = Vec::with_capacity(order.len());
    for fill in order {
        let joins = match fill.corner {
            None => plain,
            Some(_) => corners,
        };
        if joins
            && let Some(last) = out.last_mut()
            && last.edges[0] == fill.edges[0]
            && last.edges[2] == fill.edges[2]
            && last.edges[3] == fill.edges[1]
            && same(last.color, fill.color)
            && last.corner == fill.corner
        {
            last.edges[3] = fill.edges[3];
            continue;
        }
        out.push(fill);
    }
    out
}

/// Candidate (c): the target less `covered`, disjoint rectangles, as
/// background fills, bands of one cut joined over rows.
pub(crate) fn complement(covered: &[Fill], size: (u32, u32), color: [f32; 4]) -> Vec<Fill> {
    #[allow(clippy::cast_possible_wrap)]
    let (width, height) = (size.0 as i32, size.1 as i32);
    let mut ys: Vec<i32> = vec![0, height];
    for fill in covered {
        ys.extend([
            fill.edges[1].clamp(0, height),
            fill.edges[3].clamp(0, height),
        ]);
    }
    ys.sort_unstable();
    ys.dedup();
    let mut out = Vec::new();
    let mut spans: Vec<(i32, i32)> = Vec::new();
    for band in ys.windows(2) {
        spans.clear();
        spans.extend(
            covered
                .iter()
                .filter(|fill| fill.edges[1] <= band[0] && fill.edges[3] >= band[1])
                .map(|fill| (fill.edges[0].max(0), fill.edges[2].min(width))),
        );
        spans.sort_unstable();
        let mut x = 0;
        for &(left, right) in &spans {
            if left > x {
                out.push([x, band[0], left, band[1]]);
            }
            x = x.max(right);
        }
        if x < width {
            out.push([x, band[0], width, band[1]]);
        }
    }
    let fills: Vec<Fill> = out
        .into_iter()
        .map(|edges| Fill {
            edges,
            color,
            corner: None,
        })
        .collect();
    merged(&fills, true, false)
}

/// Candidate (f): the fills cut at `right`.
pub(crate) fn capped(fills: &[Fill], right: i32) -> Vec<Fill> {
    fills
        .iter()
        .filter(|fill| fill.edges[0] < right)
        .map(|fill| {
            let mut fill = *fill;
            fill.edges[2] = fill.edges[2].min(right);
            fill
        })
        .collect()
}

pub(crate) fn premultiplied_background(scene: &Scene, srgb: bool) -> [f32; 4] {
    premultiplied(scene.background, srgb)
}

/// Copies of the product's quad pipeline, blending and not.
#[derive(Debug)]
pub(crate) struct Pipelines {
    blended: RenderPipeline,
    opaque: RenderPipeline,
    bind_group: BindGroup,
}

/// Fills uploaded for one draw.
#[derive(Debug)]
pub(crate) struct Batch {
    buffer: Option<Buffer>,
    count: u32,
    opaque: bool,
}

impl Pipelines {
    pub(crate) fn new(gpu: &Gpu, format: TextureFormat, size: (u32, u32)) -> Self {
        let device = gpu.device();
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("research quads"),
            source: ShaderSource::Wgsl(Cow::Borrowed(include_str!(
                "../../../glyph-render/src/quad.wgsl"
            ))),
        });
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("research quads"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(16),
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("research quads"),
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
                label: Some("research quads"),
                layout: Some(&pipeline_layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(VertexBufferLayout {
                        array_stride: INSTANCE_BYTES,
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
        #[allow(clippy::cast_precision_loss)]
        let viewport = [size.0 as f32, size.1 as f32, 0.0, 0.0];
        let bytes: Vec<u8> = viewport.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let uniform = device.create_buffer_init(&BufferInitDescriptor {
            label: Some("research viewport"),
            contents: &bytes,
            usage: BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("research quads"),
            layout: &layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            blended: pipeline(Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING)),
            opaque: pipeline(None),
            bind_group,
        }
    }

    pub(crate) fn upload(gpu: &Gpu, fills: &[Fill], opaque: bool) -> Batch {
        if fills.is_empty() {
            return Batch {
                buffer: None,
                count: 0,
                opaque,
            };
        }
        let mut bytes = Vec::with_capacity(fills.len() * 64);
        for fill in fills {
            fill.bytes(&mut bytes);
        }
        let buffer = gpu.device().create_buffer_init(&BufferInitDescriptor {
            label: Some("research instances"),
            contents: &bytes,
            usage: BufferUsages::VERTEX,
        });
        Batch {
            buffer: Some(buffer),
            #[allow(clippy::cast_possible_truncation)]
            count: fills.len() as u32,
            opaque,
        }
    }

    pub(crate) fn draw(&self, pass: &mut RenderPass<'_>, batch: &Batch) {
        let Some(buffer) = &batch.buffer else {
            return;
        };
        pass.set_pipeline(if batch.opaque {
            &self.opaque
        } else {
            &self.blended
        });
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..4, 0..batch.count);
    }
}

/// One render pass into `target`, cleared to `clear` or loaded when
/// `None`, submitted and waited for.
pub(crate) fn pass(
    gpu: &Gpu,
    target: &TextureView,
    clear: Option<Rgba>,
    srgb: bool,
    draw: impl FnOnce(&mut RenderPass<'_>),
) {
    let mut encoder = gpu
        .device()
        .create_command_encoder(&CommandEncoderDescriptor {
            label: Some("research"),
        });
    let load = clear.map_or(LoadOp::Load, |color| {
        let [r, g, b, a] = color.for_target(srgb).map(f64::from);
        LoadOp::Clear(Color { r, g, b, a })
    });
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("research"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load,
                store: StoreOp::Store,
            },
        })],
        ..RenderPassDescriptor::default()
    });
    draw(&mut pass);
    drop(pass);
    gpu.queue().submit([encoder.finish()]);
    gpu.device()
        .poll(PollType::wait_indefinitely())
        .expect("poll");
}

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::ops::Range;

use wgpu::{
    AddressMode, BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout,
    BindGroupLayoutDescriptor, BindGroupLayoutEntry, BindingResource, BindingType, BlendState,
    Buffer, BufferBindingType, BufferDescriptor, BufferUsages, ColorTargetState, ColorWrites,
    Extent3d, FilterMode, FragmentState, MipmapFilterMode, MultisampleState, Origin3d,
    PipelineCompilationOptions, PipelineLayoutDescriptor, PrimitiveState, PrimitiveTopology,
    RenderPass, RenderPipeline, RenderPipelineDescriptor, Sampler, SamplerBindingType,
    SamplerDescriptor, ShaderModuleDescriptor, ShaderSource, ShaderStages, TexelCopyBufferLayout,
    TexelCopyTextureInfo, TextureAspect, TextureDescriptor, TextureDimension, TextureFormat,
    TextureSampleType, TextureUsages, TextureViewDescriptor, TextureViewDimension, VertexAttribute,
    VertexBufferLayout, VertexFormat, VertexState, VertexStepMode,
};

use crate::gpu::Gpu;
use crate::quad::grown_capacity;
use crate::scene::{ImageDraw, is_empty, srgb_to_linear};

const INSTANCE_BYTES: usize = 16;
const UNIFORM_BYTES: u64 = 16;
const MIN_CAPACITY: u64 = 64;

/// Pixels in sRGB with straight alpha, four bytes each, row by row.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Image {
    /// `None` when a side is zero or `pixels` is not `width * height * 4`
    /// bytes.
    #[must_use]
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let len = u64::from(width) * u64::from(height) * 4;
        (width > 0 && height > 0 && u64::try_from(pixels.len()) == Ok(len)).then_some(Self {
            width,
            height,
            pixels,
        })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

/// An image the renderer holds, with its size in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageId {
    id: u64,
    width: u32,
    height: u32,
}

impl ImageId {
    #[must_use]
    pub const fn size(self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// One mip level: premultiplied RGBA in `f32`, row by row.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Level {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) texels: Vec<[f32; 4]>,
}

/// The image premultiplied, in linear light when `linear`, else in its
/// sRGB values, with every mip level down to 1 × 1, each a box filter
/// of the one above weighted by how much of each texel it covers.
pub(crate) fn mip_chain(image: &Image, linear: bool) -> Vec<Level> {
    let decode = |c: u8| {
        let c = f32::from(c) / 255.0;
        if linear { srgb_to_linear(c) } else { c }
    };
    let texels = image
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| {
            let a = f32::from(a) / 255.0;
            [decode(r) * a, decode(g) * a, decode(b) * a, a]
        })
        .collect();
    let mut levels = vec![Level {
        width: image.width,
        height: image.height,
        texels,
    }];
    while let Some(last) = levels.last()
        && (last.width > 1 || last.height > 1)
    {
        let next = downsample(last);
        levels.push(next);
    }
    levels
}

fn downsample(level: &Level) -> Level {
    let width = (level.width / 2).max(1);
    let height = (level.height / 2).max(1);
    let columns: Vec<Vec<(usize, f32)>> = (0..width).map(|x| taps(level.width, width, x)).collect();
    let rows: Vec<Vec<(usize, f32)>> = (0..height).map(|y| taps(level.height, height, y)).collect();
    let stride = level.width as usize;
    let mut texels = Vec::with_capacity(width as usize * height as usize);
    for row in &rows {
        for column in &columns {
            let mut sum = [0.0f32; 4];
            for &(y, wy) in row {
                for &(x, wx) in column {
                    let texel = level.texels[y * stride + x];
                    for (total, value) in sum.iter_mut().zip(texel) {
                        *total += value * wx * wy;
                    }
                }
            }
            texels.push(sum);
        }
    }
    Level {
        width,
        height,
        texels,
    }
}

/// The source texels output `n` of `to` covers in a row of `from`, with
/// the share of each, summing to one. Spans are in units of
/// `1 / (from · to)` of the row, so every overlap is an exact integer.
fn taps(from: u32, to: u32, n: u32) -> Vec<(usize, f32)> {
    let (from, to, n) = (u64::from(from), u64::from(to), u64::from(n));
    let start = n * from;
    let end = start + from;
    (start / to..=(end - 1) / to)
        .filter_map(|x| {
            let overlap = ((x + 1) * to).min(end) - (x * to).max(start);
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            (overlap > 0).then(|| (x as usize, overlap as f32 / from as f32))
        })
        .collect()
}

/// `value` as IEEE 754 binary16 bits, rounded to nearest even.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
pub(crate) fn f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x7f_ffff;
    if exponent == 0xff {
        let nan = if mantissa == 0 { 0 } else { 0x200 };
        return sign | 0x7c00 | nan;
    }
    let half_exponent = exponent - 127 + 15;
    if half_exponent >= 0x1f {
        return sign | 0x7c00;
    }
    let (half, rest, halfway) = if half_exponent <= 0 {
        if half_exponent < -10 {
            return sign;
        }
        let full = mantissa | 0x80_0000;
        let shift = (14 - half_exponent) as u32;
        (full >> shift, full & ((1 << shift) - 1), 1 << (shift - 1))
    } else {
        (
            ((half_exponent as u32) << 10) | (mantissa >> 13),
            mantissa & 0x1fff,
            0x1000,
        )
    };
    let up = rest > halfway || (rest == halfway && half & 1 == 1);
    sign | (half + u32::from(up)) as u16
}

/// The texture's format and the bytes of each level.
pub(crate) fn texture_data(image: &Image, srgb_target: bool) -> (TextureFormat, Vec<Vec<u8>>) {
    let levels = mip_chain(image, srgb_target);
    if srgb_target {
        let bytes = levels
            .iter()
            .map(|level| {
                level
                    .texels
                    .iter()
                    .flatten()
                    .flat_map(|&c| f16_bits(c).to_le_bytes())
                    .collect()
            })
            .collect();
        (TextureFormat::Rgba16Float, bytes)
    } else {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let unorm = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        let bytes = levels
            .iter()
            .map(|level| level.texels.iter().flatten().map(|&c| unorm(c)).collect())
            .collect();
        (TextureFormat::Rgba8Unorm, bytes)
    }
}

#[derive(Debug)]
struct Held {
    bind_group: BindGroup,
}

/// Images drawn as textured rectangles: one texture with its mip chain
/// per image, one instance per draw from a buffer filled once per frame.
#[derive(Debug)]
pub(crate) struct ImagePass {
    pipeline: RenderPipeline,
    uniform: Buffer,
    viewport: BindGroup,
    texture_layout: BindGroupLayout,
    sampler: Sampler,
    instances: Buffer,
    capacity: u64,
    bytes: Vec<u8>,
    draws: Vec<u64>,
    ranges: Vec<Range<u32>>,
    images: BTreeMap<u64, Held>,
    next: u64,
    srgb: bool,
    size: (u32, u32),
}

impl ImagePass {
    pub(crate) fn new(gpu: &Gpu, format: TextureFormat) -> Self {
        let device = gpu.device();
        let viewport_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("image viewport"),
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
        let texture_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("image texture"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline = pipeline(gpu, format, &[&viewport_layout, &texture_layout]);
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some("image viewport"),
            size: UNIFORM_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let viewport = device.create_bind_group(&BindGroupDescriptor {
            label: Some("image viewport"),
            layout: &viewport_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("images"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..SamplerDescriptor::default()
        });
        Self {
            pipeline,
            uniform,
            viewport,
            texture_layout,
            sampler,
            instances: instance_buffer(gpu, MIN_CAPACITY),
            capacity: MIN_CAPACITY,
            bytes: Vec::new(),
            draws: Vec::new(),
            ranges: Vec::new(),
            images: BTreeMap::new(),
            next: 0,
            srgb: format.is_srgb(),
            size: (0, 0),
        }
    }

    pub(crate) fn add(&mut self, gpu: &Gpu, image: &Image) -> ImageId {
        let (format, levels) = texture_data(image, self.srgb);
        let texel_bytes = if self.srgb { 8 } else { 4 };
        let texture = gpu.device().create_texture(&TextureDescriptor {
            label: Some("image"),
            size: Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: u32::try_from(levels.len()).unwrap_or(1),
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let (mut width, mut height) = (image.width, image.height);
        for (level, bytes) in (0u32..).zip(&levels) {
            gpu.queue().write_texture(
                TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level,
                    origin: Origin3d::ZERO,
                    aspect: TextureAspect::All,
                },
                bytes,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * texel_bytes),
                    rows_per_image: Some(height),
                },
                Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            width = (width / 2).max(1);
            height = (height / 2).max(1);
        }
        let view = texture.create_view(&TextureViewDescriptor::default());
        let bind_group = gpu.device().create_bind_group(&BindGroupDescriptor {
            label: Some("image"),
            layout: &self.texture_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let id = self.next;
        self.next += 1;
        self.images.insert(id, Held { bind_group });
        ImageId {
            id,
            width: image.width,
            height: image.height,
        }
    }

    pub(crate) fn remove(&mut self, image: ImageId) {
        self.images.remove(&image.id);
    }

    /// Fills the instance buffer from `groups`, leaving out draws of
    /// images not held and empty rectangles; group `n` is drawn by
    /// `render(pass, n)`.
    pub(crate) fn prepare<'a>(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        scale: f32,
        groups: impl IntoIterator<Item = &'a [ImageDraw]>,
    ) {
        self.bytes.clear();
        self.draws.clear();
        self.ranges.clear();
        let mut count = 0u32;
        for group in groups {
            let start = count;
            for draw in group {
                let edges = draw.rect.to_physical(scale);
                if is_empty(edges) || !self.images.contains_key(&draw.image.id) {
                    continue;
                }
                for edge in edges {
                    #[allow(clippy::cast_precision_loss)]
                    self.bytes.extend((edge as f32).to_ne_bytes());
                }
                self.draws.push(draw.image.id);
                count += 1;
            }
            self.ranges.push(start..count);
        }
        if size != self.size {
            self.size = size;
            let mut floats = [0u8; 16];
            #[allow(clippy::cast_precision_loss)]
            let values = [size.0 as f32, size.1 as f32, 0.0, 0.0];
            for (chunk, value) in floats.as_chunks_mut::<4>().0.iter_mut().zip(values) {
                *chunk = value.to_ne_bytes();
            }
            gpu.queue().write_buffer(&self.uniform, 0, &floats);
        }
        let capacity = grown_capacity(self.capacity, self.draws.len() as u64);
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
        pass.set_bind_group(0, &self.viewport, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        for instance in range.clone() {
            let Some(held) = self
                .draws
                .get(instance as usize)
                .and_then(|id| self.images.get(id))
            else {
                continue;
            };
            pass.set_bind_group(1, &held.bind_group, &[]);
            pass.draw(0..4, instance..instance + 1);
        }
    }
}

fn pipeline(gpu: &Gpu, format: TextureFormat, layouts: &[&BindGroupLayout; 2]) -> RenderPipeline {
    let device = gpu.device();
    let shader = &device.create_shader_module(ShaderModuleDescriptor {
        label: Some("images"),
        source: ShaderSource::Wgsl(Cow::Borrowed(include_str!("image.wgsl"))),
    });
    let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("images"),
        bind_group_layouts: &[Some(layouts[0]), Some(layouts[1])],
        ..PipelineLayoutDescriptor::default()
    });
    let attributes = [VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 0,
        shader_location: 0,
    }];
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("images"),
        layout: Some(&pipeline_layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(VertexBufferLayout {
                array_stride: INSTANCE_BYTES as u64,
                step_mode: VertexStepMode::Instance,
                attributes: &attributes,
            })],
            compilation_options: PipelineCompilationOptions::default(),
        },
        fragment: Some(FragmentState {
            module: shader,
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
    })
}

fn instance_buffer(gpu: &Gpu, capacity: u64) -> Buffer {
    gpu.device().create_buffer(&BufferDescriptor {
        label: Some("image instances"),
        size: capacity * INSTANCE_BYTES as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    fn image(width: u32, height: u32, pixel: [u8; 4]) -> Image {
        let pixels = pixel.repeat((width * height) as usize);
        Image::new(width, height, pixels).unwrap_or_else(|| panic!("bad image"))
    }

    #[test]
    fn images_need_their_bytes_and_a_size() {
        assert!(Image::new(2, 1, vec![0; 8]).is_some());
        assert!(Image::new(2, 1, vec![0; 7]).is_none());
        assert!(Image::new(0, 1, Vec::new()).is_none());
    }

    #[test]
    fn mip_chain_halves_odd_sizes_down_to_one() {
        let sizes: Vec<(u32, u32)> = mip_chain(&image(7, 3, [255; 4]), true)
            .iter()
            .map(|level| (level.width, level.height))
            .collect();
        assert_eq!(sizes, [(7, 3), (3, 1), (1, 1)]);
        let sizes: Vec<(u32, u32)> = mip_chain(&image(1, 5, [255; 4]), true)
            .iter()
            .map(|level| (level.width, level.height))
            .collect();
        assert_eq!(sizes, [(1, 5), (1, 2), (1, 1)]);
        assert_eq!(mip_chain(&image(1, 1, [255; 4]), true).len(), 1);
    }

    #[test]
    fn mip_chain_of_sizes_that_rounded_past_the_row() {
        let levels = mip_chain(&image(112, 107, [255; 4]), true);
        assert_eq!(
            levels.last().map(|level| (level.width, level.height)),
            Some((1, 1))
        );
        assert!(
            levels
                .iter()
                .flat_map(|level| &level.texels)
                .all(|texel| close(texel[3], 1.0))
        );
    }

    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn taps_cover_every_source_texel_once() {
        for from in 1..=4096u32 {
            let to = (from / 2).max(1);
            let mut per_source = vec![0.0f64; from as usize];
            for n in 0..to {
                let taps = taps(from, to, n);
                let mut sum = 0.0f64;
                for &(x, weight) in &taps {
                    assert!(
                        x < from as usize && weight > 0.0,
                        "{from} {to} {n} {taps:?}"
                    );
                    sum += f64::from(weight);
                    per_source[x] += f64::from(weight);
                }
                assert!((sum - 1.0).abs() < 1e-6, "{from} {to} {n} {sum}");
            }
            let share = f64::from(to) / f64::from(from);
            assert!(
                per_source.iter().all(|total| (total - share).abs() < 1e-6),
                "{from} {to}"
            );
        }
    }

    #[test]
    fn odd_sizes_keep_the_mean() {
        let mut pixels = Vec::new();
        for n in 0..5u8 {
            pixels.extend([n * 50, 0, 0, 255]);
        }
        let image = Image::new(5, 1, pixels).unwrap_or_else(|| panic!("bad image"));
        let levels = mip_chain(&image, false);
        #[allow(clippy::cast_precision_loss)]
        let mean = |level: &Level| {
            level.texels.iter().map(|texel| texel[0]).sum::<f32>() / level.texels.len() as f32
        };
        for level in &levels[1..] {
            assert!(close(mean(level), mean(&levels[0])), "{level:?}");
        }
        assert!(levels[1].texels.iter().all(|texel| close(texel[3], 1.0)));
    }

    #[test]
    fn transparent_texels_stay_zero_at_every_level() {
        for level in mip_chain(&image(6, 5, [255, 200, 100, 0]), true) {
            assert!(
                level.texels.iter().flatten().all(|&c| c == 0.0),
                "{level:?}"
            );
        }
    }

    #[test]
    fn half_covered_white_averages_in_linear_light() {
        let pixels = [[255, 255, 255, 255], [0, 0, 0, 0], [0, 0, 0, 0], [255; 4]].concat();
        let image = Image::new(2, 2, pixels).unwrap_or_else(|| panic!("bad image"));
        let levels = mip_chain(&image, true);
        assert_eq!(levels.len(), 2);
        assert!(levels[1].texels[0].iter().all(|&c| close(c, 0.5)));
        let grey = image_of([[128, 128, 128, 128]]);
        let texel = mip_chain(&grey, true)[0].texels[0];
        let alpha = 128.0 / 255.0;
        assert!(close(texel[0], srgb_to_linear(128.0 / 255.0) * alpha));
        assert!(close(texel[3], alpha));
    }

    fn image_of<const N: usize>(pixels: [[u8; 4]; N]) -> Image {
        let width = u32::try_from(N).unwrap_or(0);
        Image::new(width, 1, pixels.concat()).unwrap_or_else(|| panic!("bad image"))
    }

    #[test]
    fn f16_bits_of_known_values() {
        assert_eq!(f16_bits(0.0), 0x0000);
        assert_eq!(f16_bits(-0.0), 0x8000);
        assert_eq!(f16_bits(1.0), 0x3c00);
        assert_eq!(f16_bits(0.5), 0x3800);
        assert_eq!(f16_bits(-2.0), 0xc000);
        assert_eq!(f16_bits(65504.0), 0x7bff);
        assert_eq!(f16_bits(1.0e6), 0x7c00);
        assert_eq!(f16_bits(f32::INFINITY), 0x7c00);
        assert_eq!(f16_bits(f32::NAN) & 0x7e00, 0x7e00);
        assert_eq!(f16_bits(2.0f32.powi(-14)), 0x0400);
        assert_eq!(f16_bits(2.0f32.powi(-24)), 0x0001);
        assert_eq!(f16_bits(3.0 * 2.0f32.powi(-24)), 0x0003);
        assert_eq!(f16_bits(2.0f32.powi(-25)), 0x0000);
        assert_eq!(f16_bits(2.0f32.powi(-26)), 0x0000);
    }

    #[test]
    fn f16_bits_round_to_nearest_even() {
        let ulp = 2.0f32.powi(-10);
        assert_eq!(f16_bits(1.0 + ulp / 2.0), 0x3c00);
        assert_eq!(f16_bits(1.0 + ulp * 1.5), 0x3c02);
        assert_eq!(f16_bits(1.0 + ulp * 0.6), 0x3c01);
        assert_eq!(f16_bits(2.0f32.powi(-24) * 1.5), 0x0002);
        assert_eq!(f16_bits(2.0f32.powi(-24) * 2.5), 0x0002);
    }

    #[test]
    fn texture_data_by_target() {
        let image = image_of([[255, 0, 0, 255], [0, 0, 100, 255]]);
        let (format, levels) = texture_data(&image, true);
        assert_eq!(format, TextureFormat::Rgba16Float);
        assert_eq!(levels.iter().map(Vec::len).collect::<Vec<_>>(), [16, 8]);
        assert_eq!(&levels[0][..2], &0x3c00u16.to_le_bytes());
        let (format, levels) = texture_data(&image, false);
        assert_eq!(format, TextureFormat::Rgba8Unorm);
        assert_eq!(levels[0], [255, 0, 0, 255, 0, 0, 100, 255]);
        assert_eq!(levels[1], [128, 0, 50, 255]);
        let (_, levels) = texture_data(&image_of([[0, 0, 255, 51]]), false);
        assert_eq!(levels, [vec![0, 0, 51, 51]]);
    }
}

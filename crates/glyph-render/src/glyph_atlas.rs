use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use cosmic_text::{CacheKey, FontSystem, SwashCache, SwashContent};
use etagere::{BucketedAtlasAllocator, size2};
use log::debug;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, CommandEncoderDescriptor, Extent3d,
    Origin3d, ShaderStages, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
    TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
    TextureView, TextureViewDescriptor, TextureViewDimension,
};

use crate::gpu::Gpu;

/// The side a glyph texture starts at.
pub(crate) const START_SIZE: u32 = 256;
/// The largest side of the mask texture: 16 MiB.
pub(crate) const MASK_CAP: u32 = 4096;
/// The largest side of the color texture: 16 MiB.
pub(crate) const COLOR_CAP: u32 = 2048;

/// Epochs are unique across atlases, so glyph instances kept for one
/// atlas never match another's.
static EPOCHS: AtomicU64 = AtomicU64::new(1);

fn next_epoch() -> u64 {
    EPOCHS.fetch_add(1, Ordering::Relaxed)
}

/// A rasterized glyph: where it lies in its texture, its size, and its
/// offset from the pen position, `top` upwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) atlas: [u16; 2],
    pub(crate) size: [u16; 2],
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) color: bool,
}

/// A glyph texture has no room left for a glyph at its largest size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Full;

/// The sizes a glyph texture starts at and may grow to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sizes {
    pub(crate) start: u32,
    pub(crate) mask_cap: u32,
    pub(crate) color_cap: u32,
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            start: START_SIZE,
            mask_cap: MASK_CAP,
            color_cap: COLOR_CAP,
        }
    }
}

/// One texture with its packer.
struct Plane {
    format: TextureFormat,
    texel_bytes: u32,
    texture: Texture,
    view: TextureView,
    packer: BucketedAtlasAllocator,
    size: u32,
    cap: u32,
}

impl Plane {
    fn new(gpu: &Gpu, format: TextureFormat, texel_bytes: u32, start: u32, cap: u32) -> Self {
        let cap = cap.min(gpu.device().limits().max_texture_dimension_2d);
        let size = start.min(cap);
        let texture = texture(gpu, format, size);
        Self {
            format,
            texel_bytes,
            view: texture.create_view(&TextureViewDescriptor::default()),
            texture,
            packer: BucketedAtlasAllocator::new(size2(side(size), side(size))),
            size,
            cap,
        }
    }

    /// A place for a `width` × `height` glyph, growing the texture while
    /// it is under its cap; whether it grew.
    fn allocate(&mut self, gpu: &Gpu, width: u32, height: u32) -> Result<([u16; 2], bool), Full> {
        let wanted = size2(side(width), side(height));
        let mut grew = false;
        loop {
            if let Some(allocation) = self.packer.allocate(wanted) {
                let min = allocation.rectangle.min;
                let at = [min.x, min.y].map(|v| u16::try_from(v).unwrap_or(u16::MAX));
                return Ok((at, grew));
            }
            if self.size >= self.cap {
                return Err(Full);
            }
            self.grow(gpu);
            grew = true;
        }
    }

    /// Doubles the texture, keeping every glyph where it is.
    fn grow(&mut self, gpu: &Gpu) {
        let size = (self.size * 2).min(self.cap);
        let texture = texture(gpu, self.format, size);
        let mut encoder = gpu
            .device()
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("glyph texture growth"),
            });
        encoder.copy_texture_to_texture(
            self.texture.as_image_copy(),
            texture.as_image_copy(),
            Extent3d {
                width: self.size,
                height: self.size,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue().submit([encoder.finish()]);
        self.packer.grow(size2(side(size), side(size)));
        self.view = texture.create_view(&TextureViewDescriptor::default());
        self.texture = texture;
        self.size = size;
    }

    fn write(&self, gpu: &Gpu, at: [u16; 2], width: u32, height: u32, data: &[u8]) {
        gpu.queue().write_texture(
            TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: Origin3d {
                    x: u32::from(at[0]),
                    y: u32::from(at[1]),
                    z: 0,
                },
                aspect: TextureAspect::All,
            },
            data,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * self.texel_bytes),
                rows_per_image: None,
            },
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }
}

fn side(size: u32) -> i32 {
    i32::try_from(size).unwrap_or(i32::MAX)
}

fn texture(gpu: &Gpu, format: TextureFormat, size: u32) -> Texture {
    gpu.device().create_texture(&TextureDescriptor {
        label: Some("glyphs"),
        size: Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// Rasterized glyphs in two textures, coverage masks and color glyphs,
/// each grown by doubling up to its cap and cleared whole when full.
/// Places stay valid until the epoch changes.
pub(crate) struct GlyphAtlas {
    swash: SwashCache,
    glyphs: HashMap<CacheKey, Option<Placed>>,
    mask: Plane,
    color: Plane,
    layout: BindGroupLayout,
    bind_group: BindGroup,
    epoch: u64,
}

impl std::fmt::Debug for GlyphAtlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphAtlas")
            .field("glyphs", &self.glyphs.len())
            .field("mask", &self.mask.size)
            .field("color", &self.color.size)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

impl GlyphAtlas {
    pub(crate) fn new(gpu: &Gpu, sizes: Sizes) -> Self {
        let entry = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: false },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = gpu
            .device()
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("glyphs"),
                entries: &[entry(0), entry(1)],
            });
        let mask = Plane::new(gpu, TextureFormat::R8Unorm, 1, sizes.start, sizes.mask_cap);
        let color = Plane::new(
            gpu,
            TextureFormat::Rgba8UnormSrgb,
            4,
            sizes.start,
            sizes.color_cap,
        );
        let bind_group = bind_group(gpu, &layout, &mask, &color);
        Self {
            swash: SwashCache::new(),
            glyphs: HashMap::new(),
            mask,
            color,
            layout,
            bind_group,
            epoch: next_epoch(),
        }
    }

    pub(crate) fn layout(&self) -> &BindGroupLayout {
        &self.layout
    }

    pub(crate) fn bind_group(&self) -> &BindGroup {
        &self.bind_group
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The glyph's place, rasterizing and uploading it when new; `None`
    /// for a glyph with no pixels or none to draw.
    pub(crate) fn glyph(
        &mut self,
        gpu: &Gpu,
        fonts: &mut FontSystem,
        key: CacheKey,
    ) -> Result<Option<Placed>, Full> {
        if let Some(&found) = self.glyphs.get(&key) {
            return Ok(found);
        }
        let placed = self.rasterize(gpu, fonts, key)?;
        self.glyphs.insert(key, placed);
        Ok(placed)
    }

    fn rasterize(
        &mut self,
        gpu: &Gpu,
        fonts: &mut FontSystem,
        key: CacheKey,
    ) -> Result<Option<Placed>, Full> {
        let Some(image) = self.swash.get_image_uncached(fonts, key) else {
            return Ok(None);
        };
        let placement = image.placement;
        let (width, height) = (placement.width, placement.height);
        if width == 0 || height == 0 {
            return Ok(None);
        }
        let size = [width, height].map(u16::try_from);
        let [Ok(w), Ok(h)] = size else {
            return Err(Full);
        };
        let color = matches!(image.content, SwashContent::Color);
        let plane = if color {
            &mut self.color
        } else {
            &mut self.mask
        };
        let (at, grew) = plane.allocate(gpu, width, height)?;
        plane.write(gpu, at, width, height, &image.data);
        if grew {
            self.bind_group = bind_group(gpu, &self.layout, &self.mask, &self.color);
        }
        Ok(Some(Placed {
            atlas: at,
            size: [w, h],
            left: placement.left,
            top: placement.top,
            color,
        }))
    }

    /// Forgets every glyph and starts a new epoch; the textures keep
    /// their size.
    pub(crate) fn reset(&mut self) {
        self.glyphs.clear();
        self.mask.packer.clear();
        self.color.packer.clear();
        self.epoch = next_epoch();
        debug!(
            "glyph textures full ({} and {} px), cleared for epoch {}",
            self.mask.size, self.color.size, self.epoch
        );
    }
}

fn bind_group(gpu: &Gpu, layout: &BindGroupLayout, mask: &Plane, color: &Plane) -> BindGroup {
    gpu.device().create_bind_group(&BindGroupDescriptor {
        label: Some("glyphs"),
        layout,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&mask.view),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&color.view),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TextSettings, TextSystem};

    fn system() -> TextSystem {
        TextSystem::bundled_only(TextSettings {
            family: "JetBrains Mono".to_owned(),
            font_size: 14.0,
            line_height: 20.0,
            tab_width: 4,
            ligatures: true,
        })
    }

    fn keys(text: &mut TextSystem, line: &str) -> Vec<CacheKey> {
        text.shape_visible([(0, line)]);
        text.visible_line(0).map_or_default(|line| {
            line.glyphs()
                .map(|glyph| glyph.physical((0.0, 0.0), 1.0).cache_key)
                .collect()
        })
    }

    #[test]
    fn glyphs_are_placed_once_and_spaces_not_at_all() {
        let Ok(gpu) = Gpu::offscreen() else { return };
        let mut text = system();
        let keys = keys(&mut text, "ab a");
        let (fonts, _) = text.fonts_and_visible();
        let mut atlas = GlyphAtlas::new(&gpu, Sizes::default());
        let placed: Vec<Option<Placed>> = keys
            .iter()
            .map(|&key| atlas.glyph(&gpu, fonts, key))
            .collect::<Result<_, _>>()
            .unwrap_or_default();
        assert_eq!(placed.len(), 4);
        assert!(placed[0].is_some_and(|p| !p.color && p.size[0] > 0));
        assert_ne!(placed[0], placed[1]);
        assert_eq!(placed[2], None);
        assert_eq!(atlas.glyphs.len(), 4);
        assert_eq!(atlas.glyph(&gpu, fonts, keys[0]), Ok(placed[0]));
        assert_eq!(atlas.glyphs.len(), 4);
    }

    #[test]
    fn a_full_texture_grows_keeping_places_until_its_cap() {
        let Ok(gpu) = Gpu::offscreen() else { return };
        let mut text = system();
        let keys = keys(&mut text, "abcdefghijklmnopqrstuvwxyz0123456789");
        let (fonts, _) = text.fonts_and_visible();
        let sizes = Sizes {
            start: 32,
            mask_cap: 64,
            color_cap: 64,
        };
        let mut atlas = GlyphAtlas::new(&gpu, sizes);
        let epoch = atlas.epoch();
        let mut placed = Vec::new();
        let mut full = None;
        for (n, &key) in keys.iter().enumerate() {
            let Ok(found) = atlas.glyph(&gpu, fonts, key) else {
                full = Some(n);
                break;
            };
            placed.push((key, found));
        }
        assert_eq!(atlas.mask.size, 64);
        assert!(full.is_some_and(|n| n > 4), "{full:?}");
        assert_eq!(atlas.epoch(), epoch);
        for (key, found) in &placed {
            assert_eq!(atlas.glyph(&gpu, fonts, *key), Ok(*found));
        }
    }

    #[test]
    fn a_reset_forgets_the_glyphs_and_starts_a_new_epoch() {
        let Ok(gpu) = Gpu::offscreen() else { return };
        let mut text = system();
        let keys = keys(&mut text, "xy");
        let (fonts, _) = text.fonts_and_visible();
        let mut atlas = GlyphAtlas::new(&gpu, Sizes::default());
        let other = GlyphAtlas::new(&gpu, Sizes::default());
        assert_ne!(atlas.epoch(), other.epoch());
        let first = atlas.glyph(&gpu, fonts, keys[0]);
        assert!(atlas.glyph(&gpu, fonts, keys[1]).is_ok());
        let epoch = atlas.epoch();
        atlas.reset();
        assert_ne!(atlas.epoch(), epoch);
        assert!(atlas.glyphs.is_empty());
        assert_eq!(atlas.glyph(&gpu, fonts, keys[0]), first);
    }

    #[test]
    fn color_glyphs_go_to_the_color_texture() {
        let Ok(gpu) = Gpu::offscreen() else { return };
        let mut atlas = GlyphAtlas::new(&gpu, Sizes::default());
        let (at, grew) = atlas
            .color
            .allocate(&gpu, 4, 4)
            .unwrap_or(([u16::MAX; 2], true));
        assert!(!grew);
        atlas.color.write(&gpu, at, 4, 4, &[255; 64]);
        let (next, _) = atlas.color.allocate(&gpu, 4, 4).unwrap_or_default();
        assert_ne!(next, at);
        assert_eq!(atlas.mask.packer.allocated_space(), 0);
    }
}

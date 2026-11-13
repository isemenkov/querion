use std::fmt;

use wgpu::{RenderPass, TextureFormat};

use crate::gpu::Gpu;
use crate::image::{Image, ImageId, ImagePass};
use crate::quad::QuadPass;
use crate::scene::{Scene, TextRun};
use crate::shape::ShapePass;
use crate::text::TextSystem;
use crate::text_draw::{TextDrawError, TextPass};

/// The target: its size in physical pixels and the factor from logical
/// to physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub size: (u32, u32),
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    Text(TextDrawError),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(error) => write!(f, "text not drawn: {error}"),
        }
    }
}

impl std::error::Error for RenderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Text(error) => Some(error),
        }
    }
}

impl From<TextDrawError> for RenderError {
    fn from(error: TextDrawError) -> Self {
        Self::Text(error)
    }
}

/// Draws a `Scene`: per layer the quads under the text, the images, the
/// shapes, the text, then the quads over it. Quads, images and shapes
/// are drawn even when text fails.
#[derive(Debug)]
pub struct Renderer {
    quads: QuadPass,
    images: ImagePass,
    shapes: ShapePass,
    text: TextPass,
    layers: usize,
    text_ready: bool,
}

impl Renderer {
    #[must_use]
    pub fn new(gpu: &Gpu, format: TextureFormat) -> Self {
        Self {
            quads: QuadPass::new(gpu, format),
            images: ImagePass::new(gpu, format),
            shapes: ShapePass::new(gpu, format),
            text: TextPass::new(gpu, format),
            layers: 0,
            text_ready: false,
        }
    }

    /// Uploads `image` as a texture with its mip levels, for
    /// `ImageDraw`s until `remove_image`.
    pub fn add_image(&mut self, gpu: &Gpu, image: &Image) -> ImageId {
        self.images.add(gpu, image)
    }

    /// Frees the image's texture; later draws of it are left out.
    pub fn remove_image(&mut self, image: ImageId) {
        self.images.remove(image);
    }

    /// Uploads `scene`; its text runs name lines of the last
    /// `text.shape_visible`.
    ///
    /// # Errors
    ///
    /// A run names lines that were not shaped, or the glyph texture
    /// cannot hold the frame's glyphs; the quads are still drawn.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        text: &mut TextSystem,
        scene: &Scene,
        viewport: Viewport,
    ) -> Result<(), RenderError> {
        self.layers = scene.layers.len();
        self.quads.prepare(
            gpu,
            viewport.size,
            viewport.scale,
            scene
                .layers
                .iter()
                .flat_map(|layer| [layer.under.as_slice(), layer.over.as_slice()]),
        );
        self.images.prepare(
            gpu,
            viewport.size,
            viewport.scale,
            scene.layers.iter().map(|layer| layer.images.as_slice()),
        );
        self.shapes.prepare(
            gpu,
            viewport.size,
            viewport.scale,
            scene.layers.iter().map(|layer| layer.shapes.as_slice()),
        );
        let runs: Vec<&[TextRun]> = scene
            .layers
            .iter()
            .map(|layer| layer.text.as_slice())
            .collect();
        let prepared = self
            .text
            .prepare(gpu, text, &runs, viewport.size, viewport.scale);
        self.text_ready = prepared.is_ok();
        prepared.map_err(Into::into)
    }

    /// Draws the last prepared scene into `pass`.
    ///
    /// # Errors
    ///
    /// A glyph left the glyph texture or the size changed since
    /// `prepare`; the quads are still drawn.
    pub fn render(&self, pass: &mut RenderPass<'_>) -> Result<(), RenderError> {
        let mut result = Ok(());
        for layer in 0..self.layers {
            self.quads.render(pass, 2 * layer);
            self.images.render(pass, layer);
            self.shapes.render(pass, layer);
            if self.text_ready
                && let Err(error) = self.text.render(pass, layer)
            {
                result = result.and(Err(error.into()));
            }
            self.quads.render(pass, 2 * layer + 1);
        }
        result
    }

    /// Glyphs in the last prepared scene.
    #[must_use]
    pub fn glyphs(&self) -> usize {
        self.text.glyphs()
    }

    /// Frees glyph texture space not used since the last `prepare`; call
    /// after a frame is drawn.
    pub fn trim(&mut self) {
        self.text.trim();
    }
}

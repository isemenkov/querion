use std::fmt;

use cosmic_text::{Buffer, Color, SwashCache};
use glyphon::{
    Cache, PrepareError, RenderError, Resolution, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport,
};
use wgpu::{MultisampleState, RenderPass, TextureFormat};

use crate::gpu::Gpu;
use crate::text::TextSystem;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextDrawError {
    AtlasFull,
    RemovedFromAtlas,
    ResolutionChanged,
}

impl fmt::Display for TextDrawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AtlasFull => "the glyph texture is full",
            Self::RemovedFromAtlas => "a glyph was dropped from the glyph texture before drawing",
            Self::ResolutionChanged => "the window size changed between preparing and drawing text",
        })
    }
}

impl std::error::Error for TextDrawError {}

impl From<PrepareError> for TextDrawError {
    fn from(error: PrepareError) -> Self {
        match error {
            PrepareError::AtlasFull => Self::AtlasFull,
        }
    }
}

impl From<RenderError> for TextDrawError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::RemovedFromAtlas => Self::RemovedFromAtlas,
            RenderError::ScreenResolutionChanged => Self::ResolutionChanged,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextFrame {
    pub size: (u32, u32),
    pub origin: (f32, f32),
    pub color: [u8; 3],
}

/// Draws the visible lines of a `TextSystem` with `glyphon`: one
/// `Buffer` whose lines are moved in from the line cache for `prepare`
/// and moved back after it.
pub struct TextPass {
    swash: SwashCache,
    atlas: TextAtlas,
    viewport: Viewport,
    renderer: TextRenderer,
    buffer: Buffer,
    glyphs: usize,
}

impl fmt::Debug for TextPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextPass")
            .field("glyphs", &self.glyphs)
            .finish_non_exhaustive()
    }
}

impl TextPass {
    #[must_use]
    pub fn new(gpu: &Gpu, format: TextureFormat, text: &TextSystem) -> Self {
        let cache = Cache::new(gpu.device());
        let viewport = Viewport::new(gpu.device(), &cache);
        let mut atlas = TextAtlas::new(gpu.device(), gpu.queue(), &cache, format);
        let renderer =
            TextRenderer::new(&mut atlas, gpu.device(), MultisampleState::default(), None);
        Self {
            swash: SwashCache::new(),
            atlas,
            viewport,
            renderer,
            buffer: Buffer::new_empty(text.metrics()),
            glyphs: 0,
        }
    }

    /// Glyphs in the last prepared frame.
    #[must_use]
    pub fn glyphs(&self) -> usize {
        self.glyphs
    }

    /// Uploads the glyphs of the lines from the last `shape_visible`.
    ///
    /// # Errors
    ///
    /// The glyph texture cannot grow to hold the frame's glyphs.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        text: &mut TextSystem,
        frame: TextFrame,
    ) -> Result<(), TextDrawError> {
        let (width, height) = frame.size;
        self.viewport
            .update(gpu.queue(), Resolution { width, height });
        self.buffer.set_metrics(text.metrics());
        self.buffer.lines = text.take_visible();
        self.glyphs = self
            .buffer
            .lines
            .iter()
            .filter_map(|line| line.layout_opt())
            .flatten()
            .map(|layout| layout.glyphs.len())
            .sum();
        let [r, g, b] = frame.color;
        let area = TextArea {
            buffer: &self.buffer,
            left: frame.origin.0,
            top: frame.origin.1,
            scale: 1.0,
            bounds: TextBounds {
                left: 0,
                top: 0,
                right: i32::try_from(width).unwrap_or(i32::MAX),
                bottom: i32::try_from(height).unwrap_or(i32::MAX),
            },
            default_color: Color::rgb(r, g, b),
            custom_glyphs: &[],
        };
        let prepared = self.renderer.prepare(
            gpu.device(),
            gpu.queue(),
            text.font_system_mut(),
            &mut self.atlas,
            &self.viewport,
            [area],
            &mut self.swash,
        );
        text.restore_visible(std::mem::take(&mut self.buffer.lines));
        prepared.map_err(Into::into)
    }

    /// Draws the prepared glyphs into `pass`.
    ///
    /// # Errors
    ///
    /// A glyph left the glyph texture or the size changed since `prepare`.
    pub fn render(&self, pass: &mut RenderPass<'_>) -> Result<(), TextDrawError> {
        self.renderer
            .render(&self.atlas, &self.viewport, pass)
            .map_err(Into::into)
    }

    /// Frees glyph texture space not used since the last `prepare`; call
    /// after a frame is drawn.
    pub fn trim(&mut self) {
        self.atlas.trim();
    }
}

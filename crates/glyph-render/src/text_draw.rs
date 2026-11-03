use std::fmt;
use std::ops::Range;

use cosmic_text::{Buffer, BufferLine, Color, SwashCache};
use glyphon::{
    Cache, PrepareError, RenderError, Resolution, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport,
};
use wgpu::{MultisampleState, RenderPass, TextureFormat};

use crate::gpu::Gpu;
use crate::scene::TextRun;
use crate::text::{TextSystem, empty_line};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextDrawError {
    AtlasFull,
    RemovedFromAtlas,
    ResolutionChanged,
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
            Self::RemovedFromAtlas => {
                f.write_str("a glyph was dropped from the glyph texture before drawing")
            }
            Self::ResolutionChanged => {
                f.write_str("the window size changed between preparing and drawing text")
            }
            Self::LinesOutOfRange { lines, visible } => write!(
                f,
                "text run asks for lines {}..{} of {visible} shaped lines",
                lines.start, lines.end
            ),
        }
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

/// Draws text runs with `glyphon`: one `Buffer` per run, whose lines are
/// moved in from the line cache for `prepare` and moved back after it,
/// and one `TextRenderer` per layer over a shared glyph atlas.
pub(crate) struct TextPass {
    swash: SwashCache,
    atlas: TextAtlas,
    viewport: Viewport,
    renderers: Vec<TextRenderer>,
    buffers: Vec<Buffer>,
    glyphs: usize,
}

impl fmt::Debug for TextPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextPass")
            .field("renderers", &self.renderers.len())
            .field("buffers", &self.buffers.len())
            .field("glyphs", &self.glyphs)
            .finish_non_exhaustive()
    }
}

impl TextPass {
    pub(crate) fn new(gpu: &Gpu, format: TextureFormat) -> Self {
        let cache = Cache::new(gpu.device());
        let viewport = Viewport::new(gpu.device(), &cache);
        let atlas = TextAtlas::new(gpu.device(), gpu.queue(), &cache, format);
        Self {
            swash: SwashCache::new(),
            atlas,
            viewport,
            renderers: Vec::new(),
            buffers: Vec::new(),
            glyphs: 0,
        }
    }

    pub(crate) fn glyphs(&self) -> usize {
        self.glyphs
    }

    /// Uploads the glyphs of each layer's runs; `layers[n]` is drawn by
    /// `render(pass, n)`.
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
        let (width, height) = size;
        self.viewport
            .update(gpu.queue(), Resolution { width, height });
        let runs: Vec<&TextRun> = layers.iter().flat_map(|runs| runs.iter()).collect();
        while self.buffers.len() < runs.len() {
            self.buffers.push(Buffer::new_empty(text.metrics()));
        }
        while self.renderers.len() < layers.len() {
            self.renderers.push(TextRenderer::new(
                &mut self.atlas,
                gpu.device(),
                MultisampleState::default(),
                None,
            ));
        }
        let mut slots: Vec<Option<BufferLine>> =
            text.take_visible().into_iter().map(Some).collect();
        let homes = fill_buffers(&mut self.buffers, &runs, &mut slots, text);
        self.glyphs = self.buffers[..runs.len()]
            .iter()
            .flat_map(|buffer| &buffer.lines)
            .filter_map(BufferLine::layout_opt)
            .flatten()
            .map(|layout| layout.glyphs.len())
            .sum();
        let prepared = self.prepare_layers(gpu, text, layers, scale);
        for (b, run) in runs.iter().enumerate() {
            let lines = std::mem::take(&mut self.buffers[b].lines);
            for (k, line) in lines.into_iter().enumerate() {
                let index = run.lines.start + k;
                if homes[index] == Some((b, k)) {
                    slots[index] = Some(line);
                }
            }
        }
        text.restore_visible(
            slots
                .into_iter()
                .map(|line| line.unwrap_or_else(empty_line))
                .collect(),
        );
        prepared
    }

    fn prepare_layers(
        &mut self,
        gpu: &Gpu,
        text: &mut TextSystem,
        layers: &[&[TextRun]],
        scale: f32,
    ) -> Result<(), TextDrawError> {
        let mut first_buffer = 0;
        for (renderer, runs) in self.renderers.iter_mut().zip(layers) {
            let buffers = &self.buffers[first_buffer..first_buffer + runs.len()];
            first_buffer += runs.len();
            let areas = runs.iter().zip(buffers).map(|(run, buffer)| {
                let [left, top, right, bottom] = run.clip.to_physical(scale);
                let [r, g, b, a] = run.color.0;
                TextArea {
                    buffer,
                    left: run.origin.0 * scale,
                    top: run.origin.1 * scale,
                    scale,
                    bounds: TextBounds {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    default_color: Color::rgba(r, g, b, a),
                    custom_glyphs: &[],
                }
            });
            renderer.prepare(
                gpu.device(),
                gpu.queue(),
                text.font_system_mut(),
                &mut self.atlas,
                &self.viewport,
                areas,
                &mut self.swash,
            )?;
        }
        Ok(())
    }

    /// Draws the glyphs prepared for layer `layer` into `pass`.
    pub(crate) fn render(
        &self,
        pass: &mut RenderPass<'_>,
        layer: usize,
    ) -> Result<(), TextDrawError> {
        match self.renderers.get(layer) {
            Some(renderer) => renderer
                .render(&self.atlas, &self.viewport, pass)
                .map_err(Into::into),
            None => Ok(()),
        }
    }

    /// Frees glyph texture space not used since the last `prepare`.
    pub(crate) fn trim(&mut self) {
        self.atlas.trim();
    }
}

/// Moves each run's lines from `slots` into its buffer. A line in more
/// than one run moves into the first and is cloned for the others; the
/// result gives, per line, the buffer and position it moved to.
fn fill_buffers(
    buffers: &mut [Buffer],
    runs: &[&TextRun],
    slots: &mut [Option<BufferLine>],
    text: &TextSystem,
) -> Vec<Option<(usize, usize)>> {
    let mut homes: Vec<Option<(usize, usize)>> = vec![None; slots.len()];
    for (b, run) in runs.iter().enumerate() {
        let (before, rest) = buffers.split_at_mut(b);
        let buffer = &mut rest[0];
        buffer.set_metrics(text.metrics());
        buffer.lines.clear();
        for index in run.lines.clone() {
            let line = match slots[index].take() {
                Some(line) => {
                    homes[index] = Some((b, buffer.lines.len()));
                    line
                }
                None => match homes[index] {
                    Some((home, at)) if home < b => before[home].lines[at].clone(),
                    Some((_, at)) => buffer.lines[at].clone(),
                    None => empty_line(),
                },
            };
            buffer.lines.push(line);
        }
    }
    homes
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
    use super::*;
    use crate::scene::{Rect, Rgba};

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
}

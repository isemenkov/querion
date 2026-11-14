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
use crate::text::{TextSystem, VisibleBuffers};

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

/// Draws text runs with `glyphon`: one text area per line of a run over
/// the line's own buffer in the line cache, and one `TextRenderer` per
/// layer over a shared glyph atlas.
pub(crate) struct TextPass {
    swash: SwashCache,
    atlas: TextAtlas,
    viewport: Viewport,
    renderers: Vec<TextRenderer>,
    glyphs: usize,
}

impl fmt::Debug for TextPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextPass")
            .field("renderers", &self.renderers.len())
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
        while self.renderers.len() < layers.len() {
            self.renderers.push(TextRenderer::new(
                &mut self.atlas,
                gpu.device(),
                MultisampleState::default(),
                None,
            ));
        }
        let (fonts, buffers) = text.fonts_and_visible();
        let glyphs = &mut self.glyphs;
        for (renderer, runs) in self.renderers.iter_mut().zip(layers) {
            renderer.prepare(
                gpu.device(),
                gpu.queue(),
                fonts,
                &mut self.atlas,
                &self.viewport,
                areas(runs, buffers, scale).inspect(|area| *glyphs += glyph_count(area.buffer)),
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
    buffers: VisibleBuffers<'a>,
    scale: f32,
) -> impl Iterator<Item = TextArea<'a>> {
    runs.iter().flat_map(move |run| {
        let [left, top, right, bottom] = run.clip.to_physical(scale);
        let bounds = TextBounds {
            left,
            top,
            right,
            bottom,
        };
        let [r, g, b, a] = run.color.0;
        let color = Color::rgba(r, g, b, a);
        let mut offset = 0.0;
        run.lines
            .clone()
            .filter_map(move |n| buffers.get(n))
            .map(move |buffer| {
                let area = TextArea {
                    buffer,
                    left: run.origin.0 * scale,
                    top: run.origin.1 * scale + offset * scale,
                    scale,
                    bounds,
                    default_color: color,
                    custom_glyphs: &[],
                };
                offset += height(buffer);
                area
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
    use super::*;
    use crate::scene::{Rect, Rgba};
    use crate::text::TextSettings;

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
        runs: &[TextRun],
        buffers: VisibleBuffers<'_>,
        scale: f32,
    ) -> Vec<(Option<usize>, f32, f32, TextBounds, Color)> {
        areas(runs, buffers, scale)
            .map(|area| {
                let line = (0..)
                    .map_while(|n| buffers.get(n))
                    .position(|buffer| std::ptr::eq(buffer, area.buffer));
                (line, area.left, area.top, area.bounds, area.default_color)
            })
            .collect()
    }

    fn bounds(left: i32, top: i32, right: i32, bottom: i32) -> TextBounds {
        TextBounds {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn each_run_line_gets_an_area_stacked_from_the_run_origin() {
        let mut text = system(20.0);
        text.shape_visible([(0, "a"), (1, "b"), (2, "c")]);
        let red = Rgba::rgb(255, 0, 0);
        let runs = [
            TextRun {
                lines: 0..3,
                origin: (2.0, 4.0),
                clip: Rect::new(0.0, 0.0, 100.0, 80.0),
                color: red,
            },
            TextRun {
                lines: 1..2,
                origin: (10.0, 50.0),
                clip: Rect::new(10.0, 50.0, 20.0, 20.0),
                color: Rgba::rgb(0, 0, 255),
            },
            run(3..3),
        ];
        let (_, buffers) = text.fonts_and_visible();
        let whole = bounds(0, 0, 150, 120);
        let blue = Color::rgba(0, 0, 255, 255);
        let red = Color::rgba(255, 0, 0, 255);
        assert_eq!(
            placed(&runs, buffers, 1.5),
            [
                (Some(0), 3.0, 6.0, whole, red),
                (Some(1), 3.0, 36.0, whole, red),
                (Some(2), 3.0, 66.0, whole, red),
                (Some(1), 15.0, 75.0, bounds(15, 75, 45, 105), blue),
            ]
        );
    }

    #[test]
    fn a_line_shown_twice_is_one_buffer_in_two_areas() {
        let mut text = system(20.0);
        text.shape_visible([(0, "}"), (1, "x"), (2, "}")]);
        let (_, buffers) = text.fonts_and_visible();
        let tops: Vec<(Option<usize>, f32)> = placed(&[run(0..3)], buffers, 1.0)
            .into_iter()
            .map(|(line, _, top, _, _)| (line, top))
            .collect();
        assert_eq!(tops, [(Some(0), 0.0), (Some(1), 20.0), (Some(0), 40.0)]);
    }

    #[test]
    fn areas_step_by_the_current_line_height() {
        let mut text = system(20.0);
        text.shape_visible([(0, "a"), (1, "b")]);
        let mut settings = text.settings().clone();
        settings.line_height = 30.0;
        text.set_settings(settings);
        text.shape_visible([(0, "a"), (1, "b")]);
        let (_, buffers) = text.fonts_and_visible();
        let tops: Vec<f32> = placed(&[run(0..2)], buffers, 2.0)
            .into_iter()
            .map(|(_, _, top, _, _)| top)
            .collect();
        assert_eq!(tops, [0.0, 60.0]);
    }
}

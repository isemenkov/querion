#![allow(clippy::expect_used)]

use querion_render::{ColorSpan, Face, Rgba, TextSettings, TextSystem};

#[global_allocator]
static ALLOC: divan::AllocProfiler = divan::AllocProfiler::system();

const SOURCES: [&str; 6] = [
    include_str!("../fixtures/core_text.rs.txt"),
    include_str!("../fixtures/core_position.rs.txt"),
    include_str!("../fixtures/core_history.rs.txt"),
    include_str!("../fixtures/editor_commands.rs.txt"),
    include_str!("../fixtures/editor_editor.rs.txt"),
    include_str!("../fixtures/render_text.rs.txt"),
];
const FAMILY: &str = "JetBrains Mono";
const FONT_SIZE: f32 = 14.0;
const LINE_HEIGHT: f32 = 20.0;
const TAB_WIDTH: u16 = 4;
const VISIBLE: usize = 200;
const EDITED: usize = 100;
const FILE_LINES: usize = 100_000;
const LONG_LINE_CHARS: usize = 10_000;
const FRAME: (u32, u32) = (3840, 2160);
const FRAME_COLUMNS: usize = 120;
const GPU_ENV: &str = "QUERION_BENCH_GPU";

fn main() {
    divan::main();
}

fn source_lines() -> Vec<&'static str> {
    SOURCES.iter().flat_map(|source| source.lines()).collect()
}

fn file_lines(count: usize) -> Vec<&'static str> {
    source_lines().into_iter().cycle().take(count).collect()
}

fn settings() -> TextSettings {
    TextSettings {
        family: FAMILY.to_owned(),
        font_size: FONT_SIZE,
        line_height: LINE_HEIGHT,
        tab_width: TAB_WIDTH,
        ligatures: true,
    }
}

fn text_system() -> TextSystem {
    let text = TextSystem::new(settings());
    assert!(text.family().is_some(), "{FAMILY} is not installed");
    text
}

fn numbered(lines: &[impl AsRef<str>]) -> impl Iterator<Item = (usize, &str)> {
    lines.iter().map(AsRef::as_ref).enumerate()
}

/// A span over each word of `line`, in `face` for every word, or the
/// faces in turn for `None`.
fn word_spans(line: &str, face: Option<Face>) -> Vec<ColorSpan> {
    const FACES: [Face; 4] = [Face::Regular, Face::Bold, Face::Italic, Face::BoldItalic];
    let mut spans = Vec::new();
    let mut start = None;
    for (at, c) in line.char_indices().chain([(line.len(), ' ')]) {
        match (start, c.is_whitespace()) {
            (None, false) => start = Some(at),
            (Some(from), true) => {
                spans.push(ColorSpan {
                    bytes: from..at,
                    color: Rgba::rgb(0xcf, 0x8e, 0x6d),
                    face: face.unwrap_or(FACES[spans.len() % FACES.len()]),
                });
                start = None;
            }
            _ => {}
        }
    }
    spans
}

/// Option B: the caller passes the visible lines, `querion-render` caches
/// one shaped line per distinct text.
mod visible_only {
    use std::hint::black_box;

    use divan::Bencher;

    use querion_render::{ColorSpan, Face};

    use super::{
        EDITED, LONG_LINE_CHARS, VISIBLE, file_lines, numbered, source_lines, text_system,
        word_spans,
    };

    #[divan::bench]
    fn cold(bencher: Bencher) {
        let mut text = text_system();
        let lines = file_lines(VISIBLE);
        bencher.bench_local(|| {
            text.clear_cache();
            black_box(text.shape_visible(numbered(&lines)))
        });
    }

    fn cold_spans(bencher: Bencher, face: Option<Face>) {
        let mut text = text_system();
        let lines = file_lines(VISIBLE);
        let spans: Vec<Vec<ColorSpan>> = lines.iter().map(|line| word_spans(line, face)).collect();
        bencher.bench_local(|| {
            text.clear_cache();
            black_box(
                text.shape_visible(
                    lines
                        .iter()
                        .zip(&spans)
                        .enumerate()
                        .map(|(n, (line, spans))| (n, *line, spans.as_slice())),
                ),
            )
        });
    }

    /// Every word in its own color span, all regular.
    #[divan::bench]
    fn cold_colored(bencher: Bencher) {
        cold_spans(bencher, Some(Face::Regular));
    }

    /// Every word in its own span, the four faces in turn.
    #[divan::bench]
    fn cold_styled(bencher: Bencher) {
        cold_spans(bencher, None);
    }

    #[divan::bench]
    fn warm(bencher: Bencher) {
        let mut text = text_system();
        let lines = file_lines(VISIBLE);
        text.shape_visible(numbered(&lines));
        bencher.bench_local(|| black_box(text.shape_visible(numbered(&lines))));
    }

    #[divan::bench]
    fn one_line_changed(bencher: Bencher) {
        let mut text = text_system();
        let mut lines: Vec<String> = file_lines(VISIBLE).into_iter().map(str::to_owned).collect();
        text.shape_visible(numbered(&lines));
        let base = lines[EDITED].clone();
        let mut edit = 0usize;
        bencher.bench_local(|| {
            edit += 1;
            lines[EDITED] = format!("{base} {edit}");
            let stats = text.shape_visible(numbered(&lines));
            assert_eq!(stats.shaped, 1);
            black_box(stats)
        });
    }

    #[divan::bench]
    fn long_line(bencher: Bencher) {
        let mut text = text_system();
        let joined = source_lines().join(" ");
        let line: String = joined.chars().take(LONG_LINE_CHARS).collect();
        bencher.bench_local(|| {
            text.clear_cache();
            black_box(text.shape_visible([(0, line.as_str())]))
        });
    }
}

/// Option A: one `cosmic-text` `Buffer` holding the whole file.
mod whole_buffer {
    use std::hint::black_box;

    use cosmic_text::{Attrs, AttrsList, Buffer, Family, FontSystem, LineEnding, Metrics, Shaping};
    use divan::Bencher;

    use super::{
        EDITED, FAMILY, FILE_LINES, FONT_SIZE, LINE_HEIGHT, TAB_WIDTH, VISIBLE, file_lines,
    };

    fn buffer(fonts: &mut FontSystem, file: &str) -> Buffer {
        let height = querion_render::convert::f32_from_usize(VISIBLE) * LINE_HEIGHT;
        let mut buffer = Buffer::new(fonts, Metrics::new(FONT_SIZE, LINE_HEIGHT));
        buffer.set_size(None, Some(height));
        buffer.set_tab_width(TAB_WIDTH);
        buffer.set_text(
            file,
            &Attrs::new().family(Family::Name(FAMILY)),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(fonts, false);
        buffer
    }

    #[divan::bench(sample_count = 10, sample_size = 1)]
    fn set_text_and_shape_visible(bencher: Bencher) {
        let mut fonts = FontSystem::new();
        let file = file_lines(FILE_LINES).join("\n");
        bencher.bench_local(|| black_box(buffer(&mut fonts, &file)));
    }

    #[divan::bench]
    fn one_line_changed(bencher: Bencher) {
        let mut fonts = FontSystem::new();
        let file = file_lines(FILE_LINES).join("\n");
        let mut buffer = buffer(&mut fonts, &file);
        let base = buffer.lines[EDITED].text().to_owned();
        let attrs = AttrsList::new(&Attrs::new().family(Family::Name(FAMILY)));
        let mut edit = 0usize;
        bencher.bench_local(|| {
            edit += 1;
            buffer.lines[EDITED].set_text(format!("{base} {edit}"), LineEnding::Lf, attrs.clone());
            buffer.shape_until_scroll(&mut fonts, false);
            black_box(buffer.lines[EDITED].layout_opt().is_some())
        });
    }
}

/// Offscreen frame: 200 lines of 120 columns into a 4K target, with one
/// quad under each line (`FRAME_QUADS` in all). Lavapipe unless
/// `QUERION_BENCH_GPU=hardware`. 200 lines do not fit 2160 px at 20 px, so
/// lines are 10.8 px apart; glyph size and count are those of 14 px text.
/// `shapes_4k`: `FRAME_SHAPES` shapes and no text into the same target.
mod frame {
    use std::env;

    use divan::Bencher;
    use querion_render::{
        Gpu, Layer, OffscreenTarget, Quad, Rect, Renderer, Rgba, Scene, Shape, TextRun,
        TextSettings, TextSystem, Viewport,
    };
    use wgpu::{PollType, TextureFormat};

    use super::{FRAME, FRAME_COLUMNS, GPU_ENV, VISIBLE, file_lines, numbered, settings};

    const FRAME_QUADS: usize = 200;
    const FRAME_SHAPES: usize = 10_000;

    struct Setup {
        gpu: Gpu,
        text: TextSystem,
        target: OffscreenTarget,
        renderer: Renderer,
        scene: Scene,
    }

    fn scene(line_height: f32) -> Scene {
        let (width, height) = (
            querion_render::convert::f32_from_u32(FRAME.0),
            querion_render::convert::f32_from_u32(FRAME.1),
        );
        let under = (0..FRAME_QUADS)
            .map(|n| {
                Quad::new(
                    Rect::new(
                        querion_render::convert::f32_from_usize(n % 7) * 40.0,
                        querion_render::convert::f32_from_usize(n) * line_height,
                        width / 3.0,
                        line_height,
                    ),
                    Rgba::new(60, 90, 160, 160),
                )
            })
            .collect();
        Scene {
            background: Rgba::rgb(0, 0, 0),
            layers: vec![Layer {
                under,
                text: vec![TextRun {
                    lines: 0..VISIBLE,
                    origin: (0.0, 0.0),
                    clip: Rect::new(0.0, 0.0, width, height),
                    color: Rgba::rgb(220, 220, 220),
                }],
                ..Layer::default()
            }],
        }
    }

    /// `FRAME_SHAPES` shapes in a grid of 40 px cells over the frame,
    /// cycling through a lane segment, a fork curve, a dot, a ring and a
    /// badge.
    fn shape_scene() -> Scene {
        let columns = FRAME.0 as usize / 40;
        let color = Rgba::new(90, 200, 220, 220);
        let shapes = (0..FRAME_SHAPES)
            .map(|n| {
                let x = querion_render::convert::f32_from_usize(n % columns) * 40.0;
                let y = querion_render::convert::f32_from_usize(n / columns) * 8.0;
                match n % 5 {
                    0 => Shape::Segment {
                        from: (x + 4.5, y),
                        to: (x + 4.5, y + 40.0),
                        width: 1.5,
                        color,
                    },
                    1 => Shape::Curve {
                        from: (x + 4.0, y),
                        c1: (x + 4.0, y + 20.0),
                        c2: (x + 36.0, y + 20.0),
                        to: (x + 36.0, y + 40.0),
                        width: 1.5,
                        color,
                    },
                    2 => Shape::Circle {
                        center: (x + 20.0, y + 20.0),
                        radius: 4.0,
                        ring: None,
                        color,
                    },
                    3 => Shape::Circle {
                        center: (x + 20.0, y + 20.0),
                        radius: 5.0,
                        ring: Some(1.5),
                        color,
                    },
                    _ => Shape::RoundBox {
                        rect: Rect::new(x + 2.0, y + 12.0, 36.0, 16.0),
                        radius: 4.0,
                        color,
                    },
                }
            })
            .collect();
        Scene {
            background: Rgba::rgb(0, 0, 0),
            layers: vec![Layer {
                shapes,
                ..Layer::default()
            }],
        }
    }

    fn gpu(name: &str) -> Gpu {
        let hardware = env::var(GPU_ENV).is_ok_and(|value| value == "hardware");
        let gpu = Gpu::headless(!hardware).expect("a headless GPU adapter");
        eprintln!("{name} on {}", gpu.adapter_info().name);
        gpu
    }

    fn shape_setup() -> Setup {
        let gpu = gpu("shapes_4k");
        let mut text = TextSystem::new(settings());
        text.shape_visible::<(usize, &str)>([]);
        let target = OffscreenTarget::new(&gpu, FRAME, TextureFormat::Rgba8UnormSrgb);
        let renderer = Renderer::new(&gpu, target.format());
        let mut setup = Setup {
            gpu,
            text,
            target,
            renderer,
            scene: shape_scene(),
        };
        setup.draw();
        setup
    }

    fn setup() -> Setup {
        let gpu = gpu("frame_4k");
        let line_height = querion_render::convert::f32_from_u32(FRAME.1)
            / querion_render::convert::f32_from_usize(VISIBLE);
        let mut text = TextSystem::new(TextSettings {
            line_height,
            ..settings()
        });
        let lines: Vec<String> = file_lines(VISIBLE * 4)
            .into_iter()
            .map(|line| line.replace('\t', "    "))
            .filter(|line| line.trim().len() > 20)
            .map(|line| line.chars().cycle().take(FRAME_COLUMNS).collect::<String>())
            .take(VISIBLE)
            .collect();
        assert_eq!(lines.len(), VISIBLE);
        text.shape_visible(numbered(&lines));
        let target = OffscreenTarget::new(&gpu, FRAME, TextureFormat::Rgba8UnormSrgb);
        let renderer = Renderer::new(&gpu, target.format());
        let mut setup = Setup {
            gpu,
            text,
            target,
            renderer,
            scene: scene(line_height),
        };
        setup.draw();
        setup
    }

    impl Setup {
        fn prepare(&mut self) {
            self.renderer
                .prepare(
                    &self.gpu,
                    &mut self.text,
                    &self.scene,
                    Viewport {
                        size: FRAME,
                        scale: 1.0,
                    },
                )
                .expect("prepare");
        }

        fn draw(&mut self) {
            self.prepare();
            let mut render_result = Ok(());
            let renderer = &self.renderer;
            self.gpu.draw(
                self.target.view(),
                self.target.format(),
                self.scene.background,
                |pass| render_result = renderer.render(pass),
            );
            render_result.expect("render");
            self.gpu
                .device()
                .poll(PollType::wait_indefinitely())
                .expect("poll");
        }
    }

    #[divan::bench(sample_count = 20)]
    fn frame_4k(bencher: Bencher) {
        let mut setup = setup();
        bencher.bench_local(|| setup.draw());
        eprintln!(
            "frame_4k glyphs per frame {}, quads {FRAME_QUADS}",
            setup.renderer.glyphs()
        );
    }

    #[divan::bench(sample_count = 20)]
    fn prepare_4k(bencher: Bencher) {
        let mut setup = setup();
        bencher.bench_local(|| setup.prepare());
    }

    #[divan::bench(sample_count = 20)]
    fn shapes_4k(bencher: Bencher) {
        let mut setup = shape_setup();
        bencher.bench_local(|| setup.draw());
    }

    #[divan::bench(sample_count = 20)]
    fn prepare_shapes_4k(bencher: Bencher) {
        let mut setup = shape_setup();
        bencher.bench_local(|| setup.prepare());
    }
}

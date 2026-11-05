use std::env;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

use glyph_render::{
    ColorSpan, Gpu, Layer, OffscreenTarget, Quad, Rect, RenderError, Renderer, Rgba, Scene,
    TextDrawError, TextRun, TextSettings, TextSystem, Viewport,
};
use wgpu::TextureFormat;

const FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const TOLERANCE: u8 = 2;
const UPDATE_ENV: &str = "GLYPH_UPDATE_PNG";
const BACKGROUND: Rgba = Rgba::rgb(20, 24, 32);
const FOREGROUND: Rgba = Rgba::rgb(230, 230, 230);
const QUADS_SIZE: (f32, f32) = (40.0, 30.0);
const TEXT_SIZE: (f32, f32) = (120.0, 48.0);
const TEXT_ORIGIN: (f32, f32) = (4.0, 4.0);
const LINES: [&str; 2] = ["fn main() -> Hg {", "let x = 42; // ok"];

fn open() -> Option<Gpu> {
    match Gpu::offscreen() {
        Ok(gpu) => Some(gpu),
        Err(error) => {
            println!("skipped: {error}");
            None
        }
    }
}

fn text_system() -> TextSystem {
    TextSystem::bundled_only(TextSettings {
        family: "JetBrains Mono".to_owned(),
        font_size: 14.0,
        line_height: 20.0,
        tab_width: 4,
        ligatures: true,
    })
}

fn quad(x: f32, y: f32, width: f32, height: f32, color: Rgba) -> Quad {
    Quad {
        rect: Rect::new(x, y, width, height),
        color,
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn physical(logical: (f32, f32), scale: f32) -> (u32, u32) {
    (
        (logical.0 * scale).ceil() as u32,
        (logical.1 * scale).ceil() as u32,
    )
}

/// The scene drawn into a fresh target of `logical` size at `scale`,
/// with the result of `prepare` and `render`.
fn draw(
    gpu: &Gpu,
    text: &mut TextSystem,
    scene: &Scene,
    logical: (f32, f32),
    scale: f32,
) -> (u32, u32, Vec<u8>, Result<(), RenderError>) {
    let size = physical(logical, scale);
    let target = OffscreenTarget::new(gpu, size, FORMAT);
    let mut renderer = Renderer::new(gpu, FORMAT);
    let prepared = renderer.prepare(gpu, text, scene, Viewport { size, scale });
    let mut render_result = Ok(());
    gpu.draw(target.view(), FORMAT, scene.background, |pass| {
        render_result = renderer.render(pass);
    });
    let pixels = target.read(gpu);
    assert!(pixels.is_some(), "read back failed");
    (
        size.0,
        size.1,
        pixels.unwrap_or_default(),
        prepared.and(render_result),
    )
}

fn reference_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/png")
        .join(format!("{name}.png"))
}

fn diff_dir() -> PathBuf {
    env::var_os("CARGO_TARGET_DIR")
        .map_or_else(
            || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
            PathBuf::from,
        )
        .join("png-diff")
}

fn write_png(path: &Path, width: u32, height: u32, pixels: &[u8]) {
    if let Some(dir) = path.parent() {
        assert!(
            fs::create_dir_all(dir).is_ok(),
            "cannot create {}",
            dir.display()
        );
    }
    let file = File::create(path);
    assert!(file.is_ok(), "cannot create {}", path.display());
    let Ok(file) = file else { return };
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let written = encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(pixels));
    assert!(
        written.is_ok(),
        "cannot write {}: {written:?}",
        path.display()
    );
}

fn read_png(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let file = File::open(path).ok()?;
    let mut reader = png::Decoder::new(BufReader::new(file)).read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    pixels.truncate(info.buffer_size());
    Some((info.width, info.height, pixels))
}

/// Pixels with a channel off by more than the tolerance, and an image
/// with those in red over the dimmed actual frame.
fn compare(actual: &[u8], expected: &[u8]) -> (usize, Vec<u8>) {
    let mut bad = 0;
    let mut diff = Vec::with_capacity(actual.len());
    for (got, want) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
    {
        let off = got
            .iter()
            .zip(want)
            .any(|(g, w)| g.abs_diff(*w) > TOLERANCE);
        if off {
            bad += 1;
            diff.extend([255, 0, 0, 255]);
        } else {
            diff.extend([got[0] / 3, got[1] / 3, got[2] / 3, 255]);
        }
    }
    (bad, diff)
}

/// Compares the frame with `tests/png/<name>.png`; `GLYPH_UPDATE_PNG=1`
/// rewrites the reference instead.
fn check(name: &str, (width, height, pixels): (u32, u32, &[u8])) {
    let reference = reference_path(name);
    if env::var_os(UPDATE_ENV).is_some_and(|value| value == "1") {
        write_png(&reference, width, height, pixels);
        println!("updated {}", reference.display());
        return;
    }
    let actual_path = diff_dir().join(format!("{name}.actual.png"));
    let Some((ref_width, ref_height, expected)) = read_png(&reference) else {
        write_png(&actual_path, width, height, pixels);
        panic!(
            "{name}: no readable reference {}; frame written to {}, run with {UPDATE_ENV}=1 to store it",
            reference.display(),
            actual_path.display()
        );
    };
    if (ref_width, ref_height) != (width, height) {
        write_png(&actual_path, width, height, pixels);
        panic!("{name}: frame is {width}x{height}, reference is {ref_width}x{ref_height}");
    }
    let (bad, diff) = compare(pixels, &expected);
    if bad > 0 {
        let diff_path = diff_dir().join(format!("{name}.diff.png"));
        write_png(&actual_path, width, height, pixels);
        write_png(&diff_path, width, height, &diff);
        panic!(
            "{name}: {bad} pixels off by more than {TOLERANCE}; see {} and {}",
            actual_path.display(),
            diff_path.display()
        );
    }
}

fn quads_scene() -> Scene {
    Scene {
        background: BACKGROUND,
        layers: vec![
            Layer {
                under: vec![
                    quad(2.0, 2.0, 18.0, 10.0, Rgba::rgb(220, 60, 60)),
                    quad(12.0, 6.0, 14.0, 12.0, Rgba::new(60, 90, 220, 128)),
                    quad(29.3, 2.0, 1.0, 24.0, Rgba::rgb(240, 240, 240)),
                    quad(30.3, 2.0, 2.2, 24.0, Rgba::rgb(90, 200, 220)),
                    quad(33.6, 2.0, 0.6, 24.0, Rgba::rgb(240, 240, 240)),
                ],
                text: Vec::new(),
                over: vec![quad(16.0, 3.0, 6.0, 6.0, Rgba::new(240, 220, 40, 128))],
            },
            Layer {
                under: vec![quad(6.0, 10.0, 12.0, 16.0, Rgba::new(60, 200, 90, 200))],
                text: Vec::new(),
                over: Vec::new(),
            },
        ],
    }
}

fn text_scene(clip: Rect) -> Scene {
    Scene {
        background: BACKGROUND,
        layers: vec![Layer {
            text: vec![TextRun {
                lines: 0..LINES.len(),
                origin: TEXT_ORIGIN,
                clip,
                color: FOREGROUND,
            }],
            ..Layer::default()
        }],
    }
}

fn full_clip() -> Rect {
    Rect::new(0.0, 0.0, TEXT_SIZE.0, TEXT_SIZE.1)
}

fn check_quads(name: &str, scale: f32) {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible::<(usize, &str)>([]);
    let (width, height, pixels, result) = draw(&gpu, &mut text, &quads_scene(), QUADS_SIZE, scale);
    assert_eq!(result, Ok(()));
    check(name, (width, height, &pixels));
}

fn check_text(name: &str, scene: &Scene, scale: f32) {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible(LINES.iter().copied().enumerate());
    let (width, height, pixels, result) = draw(&gpu, &mut text, scene, TEXT_SIZE, scale);
    assert_eq!(result, Ok(()));
    check(name, (width, height, &pixels));
}

#[test]
fn quads_at_scale_1() {
    check_quads("quads_1", 1.0);
}

#[test]
fn quads_at_scale_1_25() {
    check_quads("quads_1_25", 1.25);
}

#[test]
fn quads_at_scale_2() {
    check_quads("quads_2", 2.0);
}

#[test]
fn text_at_scale_1() {
    check_text("text_1", &text_scene(full_clip()), 1.0);
}

#[test]
fn text_at_scale_1_5() {
    check_text("text_1_5", &text_scene(full_clip()), 1.5);
}

#[test]
fn text_cut_to_its_clip() {
    check_text(
        "text_clipped",
        &text_scene(Rect::new(20.0, 10.0, 60.0, 20.0)),
        1.0,
    );
}

#[test]
fn text_in_two_colors() {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    let first = [
        ColorSpan {
            bytes: 0..2,
            color: Rgba::rgb(203, 166, 247),
        },
        ColorSpan {
            bytes: 3..7,
            color: Rgba::rgb(137, 180, 250),
        },
    ];
    let second = [ColorSpan {
        bytes: 12..17,
        color: Rgba::rgb(250, 179, 135),
    }];
    text.shape_visible([(0, LINES[0], &first[..]), (1, LINES[1], &second[..])]);
    let scene = text_scene(full_clip());
    let (width, height, pixels, result) = draw(&gpu, &mut text, &scene, TEXT_SIZE, 1.0);
    assert_eq!(result, Ok(()));
    check("text_colored", (width, height, &pixels));
}

#[test]
fn quads_under_and_over_text() {
    let mut scene = text_scene(full_clip());
    let layer = &mut scene.layers[0];
    layer.under = vec![
        quad(0.0, 4.0, TEXT_SIZE.0, 20.0, Rgba::rgb(40, 46, 60)),
        quad(20.0, 4.0, 34.0, 40.0, Rgba::rgb(70, 90, 150)),
    ];
    layer.over = vec![quad(54.0, 4.0, 2.0, 20.0, Rgba::rgb(255, 200, 0))];
    check_text("quads_and_text", &scene, 1.0);
}

#[test]
fn run_past_the_shaped_lines_fails_but_quads_draw() {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible([(0, "x")]);
    let mut scene = text_scene(full_clip());
    scene.layers[0].under = vec![quad(0.0, 0.0, 4.0, 4.0, Rgba::rgb(255, 0, 0))];
    let (width, _, pixels, result) = draw(&gpu, &mut text, &scene, TEXT_SIZE, 1.0);
    assert_eq!(
        result,
        Err(RenderError::Text(TextDrawError::LinesOutOfRange {
            lines: 0..2,
            visible: 1
        }))
    );
    assert!(
        pixels[..4]
            .iter()
            .zip([255, 0, 0, 255])
            .all(|(got, want)| got.abs_diff(want) <= TOLERANCE)
    );
    let row = (width * 4) as usize;
    assert!(
        pixels[row * 10..row * 30]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel
                .iter()
                .zip(BACKGROUND.0)
                .all(|(got, want)| got.abs_diff(want) <= TOLERANCE)),
        "text drawn although prepare failed"
    );
    assert_eq!(text.visible_line(0).map(|line| line.text()), Some("x"));
}

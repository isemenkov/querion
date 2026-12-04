use std::env;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

use querion_render::{
    Base, ColorSpan, Corner, CornerAt, Face, Gpu, Image, ImageDraw, Layer, OffscreenTarget, Quad,
    Rect, RenderError, Renderer, Rgba, Scene, Shape, TextDrawError, TextRun, TextSettings,
    TextSystem, Viewport,
};
use wgpu::TextureFormat;

const FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const TOLERANCE: u8 = 2;
const UPDATE_ENV: &str = "QUERION_UPDATE_PNG";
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
    Quad::new(Rect::new(x, y, width, height), color)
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
    draw_with(
        gpu,
        text,
        &mut Renderer::new(gpu, FORMAT),
        scene,
        logical,
        scale,
    )
}

fn draw_with(
    gpu: &Gpu,
    text: &mut TextSystem,
    renderer: &mut Renderer,
    scene: &Scene,
    logical: (f32, f32),
    scale: f32,
) -> (u32, u32, Vec<u8>, Result<(), RenderError>) {
    let size = physical(logical, scale);
    let target = OffscreenTarget::new(gpu, size, FORMAT);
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

/// Compares the frame with `tests/png/<name>.png`; `QUERION_UPDATE_PNG=1`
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
                base: Base::default(),
                under: vec![
                    quad(2.0, 2.0, 18.0, 10.0, Rgba::rgb(220, 60, 60)),
                    quad(12.0, 6.0, 14.0, 12.0, Rgba::new(60, 90, 220, 128)),
                    quad(29.3, 2.0, 1.0, 24.0, Rgba::rgb(240, 240, 240)),
                    quad(30.3, 2.0, 2.2, 24.0, Rgba::rgb(90, 200, 220)),
                    quad(33.6, 2.0, 0.6, 24.0, Rgba::rgb(240, 240, 240)),
                ],
                images: Vec::new(),
                shapes: Vec::new(),
                text: Vec::new(),
                over: vec![quad(16.0, 3.0, 6.0, 6.0, Rgba::new(240, 220, 40, 128))],
            },
            Layer {
                base: Base::default(),
                under: vec![quad(6.0, 10.0, 12.0, 16.0, Rgba::new(60, 200, 90, 200))],
                images: Vec::new(),
                shapes: Vec::new(),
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
            face: Face::Regular,
        },
        ColorSpan {
            bytes: 3..7,
            color: Rgba::rgb(137, 180, 250),
            face: Face::Regular,
        },
    ];
    let second = [ColorSpan {
        bytes: 12..17,
        color: Rgba::rgb(250, 179, 135),
        face: Face::Regular,
    }];
    text.shape_visible([(0, LINES[0], &first[..]), (1, LINES[1], &second[..])]);
    let scene = text_scene(full_clip());
    let (width, height, pixels, result) = draw(&gpu, &mut text, &scene, TEXT_SIZE, 1.0);
    assert_eq!(result, Ok(()));
    check("text_colored", (width, height, &pixels));
}

#[test]
fn text_in_bold_and_italic() {
    let Some(gpu) = open() else { return };
    let color = Rgba::rgb(203, 166, 247);
    let styled = |line: usize, face| ColorSpan {
        bytes: 0..LINES[line].len(),
        color,
        face,
    };
    let mut text = text_system();
    let plain = [[styled(0, Face::Regular)], [styled(1, Face::Regular)]];
    text.shape_visible([(0, LINES[0], &plain[0][..]), (1, LINES[1], &plain[1][..])]);
    let scene = text_scene(full_clip());
    let (_, _, regular, result) = draw(&gpu, &mut text, &scene, TEXT_SIZE, 1.0);
    assert_eq!(result, Ok(()));
    let first = [styled(0, Face::Bold)];
    let second = [
        ColorSpan {
            bytes: 0..6,
            color,
            face: Face::Italic,
        },
        ColorSpan {
            bytes: 6..LINES[1].len(),
            color,
            face: Face::BoldItalic,
        },
    ];
    text.shape_visible([(0, LINES[0], &first[..]), (1, LINES[1], &second[..])]);
    let (width, height, pixels, result) = draw(&gpu, &mut text, &scene, TEXT_SIZE, 1.0);
    assert_eq!(result, Ok(()));
    assert!(compare(&pixels, &regular).0 > 0);
    check("text_styled", (width, height, &pixels));
}

const REPEAT_SIZE: (f32, f32) = (120.0, 88.0);

/// The scene drawn after shaping `lines`: lines 0..3 from the top in the
/// foreground color and line 3 below them in another.
fn draw_repeats(lines: [(usize, &str, &[ColorSpan]); 4]) -> Option<(u32, u32, Vec<u8>)> {
    let gpu = open()?;
    let mut text = text_system();
    text.shape_visible(lines);
    let clip = Rect::new(0.0, 0.0, REPEAT_SIZE.0, REPEAT_SIZE.1);
    let scene = Scene {
        background: BACKGROUND,
        layers: vec![Layer {
            text: vec![
                TextRun {
                    lines: 0..3,
                    origin: TEXT_ORIGIN,
                    clip,
                    color: FOREGROUND,
                },
                TextRun {
                    lines: 3..4,
                    origin: (TEXT_ORIGIN.0, 64.0),
                    clip,
                    color: Rgba::rgb(137, 180, 250),
                },
            ],
            ..Layer::default()
        }],
    };
    let (width, height, pixels, result) = draw(&gpu, &mut text, &scene, REPEAT_SIZE, 1.5);
    assert_eq!(result, Ok(()));
    Some((width, height, pixels))
}

#[test]
fn a_line_shown_twice_draws_like_two_shaped_lines() {
    let apart = [ColorSpan {
        bytes: 0..0,
        color: FOREGROUND,
        face: Face::Regular,
    }];
    let Some(shared) = draw_repeats([
        (0, LINES[0], &[]),
        (1, LINES[1], &[]),
        (2, LINES[0], &[]),
        (3, LINES[1], &[]),
    ]) else {
        return;
    };
    let Some(separate) = draw_repeats([
        (0, LINES[0], &[]),
        (1, LINES[1], &[]),
        (2, LINES[0], &apart[..]),
        (3, LINES[1], &apart[..]),
    ]) else {
        return;
    };
    assert_eq!((shared.0, shared.1), (separate.0, separate.1));
    let (bad, _) = compare(&shared.2, &separate.2);
    assert_eq!(bad, 0);
    assert!(
        shared
            .2
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[2] > 200 && pixel[0] < 160),
        "the second run is not drawn"
    );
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

const IMAGE_SIZE: (f32, f32) = (32.0, 32.0);

/// A 16 × 16 checker of 4 px cells in two opaque colors.
fn checker() -> Image {
    let mut pixels = Vec::new();
    for y in 0..16u32 {
        for x in 0..16u32 {
            let cell = (x / 4 + y / 4) % 2 == 0;
            pixels.extend(if cell {
                [240, 200, 40, 255]
            } else {
                [40, 90, 200, 255]
            });
        }
    }
    Image::new(16, 16, pixels).unwrap_or_else(|| panic!("bad image"))
}

/// 8 × 8: a white 4 × 4 square in a ring of transparent black.
fn white_square() -> Image {
    let mut pixels = Vec::new();
    for y in 0..8u32 {
        for x in 0..8u32 {
            let inside = (2..6).contains(&x) && (2..6).contains(&y);
            pixels.extend(if inside { [255; 4] } else { [0; 4] });
        }
    }
    Image::new(8, 8, pixels).unwrap_or_else(|| panic!("bad image"))
}

fn image_scene(
    renderer: &mut Renderer,
    gpu: &Gpu,
    image: &Image,
    rect: Rect,
    under: Vec<Quad>,
) -> Scene {
    let image = renderer.add_image(gpu, image);
    Scene {
        background: BACKGROUND,
        layers: vec![Layer {
            under,
            images: vec![ImageDraw { image, rect }],
            ..Layer::default()
        }],
    }
}

fn draw_image(image: &Image, rect: Rect, under: Vec<Quad>) -> Option<(u32, u32, Vec<u8>)> {
    let gpu = open()?;
    let mut text = text_system();
    text.shape_visible::<(usize, &str)>([]);
    let mut renderer = Renderer::new(&gpu, FORMAT);
    let scene = image_scene(&mut renderer, &gpu, image, rect, under);
    let (width, height, pixels, result) =
        draw_with(&gpu, &mut text, &mut renderer, &scene, IMAGE_SIZE, 1.0);
    assert_eq!(result, Ok(()));
    Some((width, height, pixels))
}

#[test]
fn image_at_its_own_size() {
    let checker = checker();
    let Some((width, height, pixels)) =
        draw_image(&checker, Rect::new(8.0, 8.0, 16.0, 16.0), Vec::new())
    else {
        return;
    };
    let at = |x: u32, y: u32| {
        let n = ((y * width + x) * 4) as usize;
        [pixels[n], pixels[n + 1], pixels[n + 2]]
    };
    let source = checker.pixels().as_chunks::<4>().0;
    for y in 0..16 {
        for x in 0..16 {
            let [r, g, b, _] = source[(y * 16 + x) as usize];
            assert_eq!(at(x + 8, y + 8), [r, g, b], "at {x}, {y}");
        }
    }
    check("image_1", (width, height, &pixels));
}

#[test]
fn image_at_half_size_uses_its_mips() {
    let Some((width, height, pixels)) =
        draw_image(&checker(), Rect::new(12.0, 12.0, 8.0, 8.0), Vec::new())
    else {
        return;
    };
    check("image_half", (width, height, &pixels));
}

#[test]
fn transparent_edges_blend_without_a_dark_fringe() {
    let red = Rgba::rgb(220, 60, 60);
    let Some((width, height, pixels)) = draw_image(
        &white_square(),
        Rect::new(4.0, 4.0, 24.0, 24.0),
        vec![quad(0.0, 0.0, 32.0, 32.0, red)],
    ) else {
        return;
    };
    for pixel in pixels.as_chunks::<4>().0 {
        for (got, floor) in pixel.iter().zip(red.0) {
            assert!(
                got.saturating_add(TOLERANCE) >= floor,
                "{pixel:?} darker than the red under it"
            );
        }
    }
    let n = ((16 * width + 16) * 4) as usize;
    assert_eq!(&pixels[n..n + 3], &[255, 255, 255]);
    check("image_edges", (width, height, &pixels));
}

#[test]
fn images_lie_between_the_under_quads_and_the_text() {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible(LINES.iter().copied().enumerate());
    let mut renderer = Renderer::new(&gpu, FORMAT);
    let mut scene = image_scene(
        &mut renderer,
        &gpu,
        &checker(),
        Rect::new(10.0, 2.0, 40.0, 40.0),
        vec![quad(0.0, 0.0, 30.0, 48.0, Rgba::rgb(70, 90, 150))],
    );
    let layer = &mut scene.layers[0];
    layer.text = text_scene(full_clip()).layers.remove(0).text;
    layer.over = vec![quad(40.0, 0.0, 4.0, 48.0, Rgba::rgb(255, 0, 0))];
    let (width, height, pixels, result) =
        draw_with(&gpu, &mut text, &mut renderer, &scene, TEXT_SIZE, 1.0);
    assert_eq!(result, Ok(()));
    check("image_and_text", (width, height, &pixels));
}

#[test]
fn a_removed_image_is_left_out() {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible::<(usize, &str)>([]);
    let mut renderer = Renderer::new(&gpu, FORMAT);
    let scene = image_scene(
        &mut renderer,
        &gpu,
        &checker(),
        Rect::new(0.0, 0.0, 32.0, 32.0),
        Vec::new(),
    );
    renderer.remove_image(scene.layers[0].images[0].image);
    let (_, _, pixels, result) = draw_with(&gpu, &mut text, &mut renderer, &scene, IMAGE_SIZE, 1.0);
    assert_eq!(result, Ok(()));
    assert!(pixels.as_chunks::<4>().0.iter().all(|pixel| {
        pixel
            .iter()
            .zip(BACKGROUND.0)
            .all(|(got, want)| got.abs_diff(want) <= TOLERANCE)
    }));
}

const SHAPES_SIZE: (f32, f32) = (64.0, 40.0);
const THIN_SIZE: (f32, f32) = (40.0, 20.0);
const DISC: Rgba = Rgba::rgb(220, 60, 60);

fn segment(from: (f32, f32), to: (f32, f32), width: f32, color: Rgba) -> Shape {
    Shape::Segment {
        from,
        to,
        width,
        color,
    }
}

fn shapes_scene() -> Scene {
    let thirty = (4.0 + 24.0 * 3.0f32.sqrt() / 2.0, 22.0);
    Scene {
        background: BACKGROUND,
        layers: vec![Layer {
            shapes: vec![
                segment((4.5, 4.5), (28.5, 4.5), 1.0, FOREGROUND),
                segment((4.0, 10.0), thirty, 1.5, Rgba::rgb(90, 200, 220)),
                segment((32.0, 4.0), (32.0, 36.0), 2.0, Rgba::rgb(240, 220, 40)),
                Shape::Curve {
                    from: (38.0, 4.0),
                    c1: (38.0, 20.0),
                    c2: (50.0, 20.0),
                    to: (50.0, 36.0),
                    width: 1.5,
                    color: Rgba::rgb(60, 200, 90),
                },
                Shape::Circle {
                    center: (12.0, 30.0),
                    radius: 5.0,
                    ring: None,
                    color: DISC,
                },
                Shape::Circle {
                    center: (24.0, 32.0),
                    radius: 5.0,
                    ring: Some(1.5),
                    color: Rgba::rgb(203, 166, 247),
                },
                Shape::RoundBox {
                    rect: Rect::new(52.0, 4.0, 10.0, 14.0),
                    radius: 4.0,
                    color: Rgba::new(60, 90, 220, 200),
                },
            ],
            ..Layer::default()
        }],
    }
}

fn thin_scene() -> Scene {
    let white = FOREGROUND;
    Scene {
        background: BACKGROUND,
        layers: vec![Layer {
            shapes: vec![
                segment((2.0, 3.0), (20.0, 3.0), 1.0, white),
                segment((2.0, 6.5), (20.0, 6.5), 1.0, white),
                segment((2.0, 10.0), (20.0, 17.0), 1.0, white),
                segment((24.0, 2.0), (24.0, 18.0), 1.0, white),
                segment((28.3, 2.0), (28.3, 18.0), 1.0, white),
                segment((33.0, 2.0), (33.0, 18.0), 0.2, white),
                Shape::Curve {
                    from: (36.0, 2.0),
                    c1: (36.0, 10.0),
                    c2: (39.0, 10.0),
                    to: (39.0, 18.0),
                    width: 1.0,
                    color: white,
                },
            ],
            ..Layer::default()
        }],
    }
}

fn draw_shapes(scene: &Scene, logical: (f32, f32), scale: f32) -> Option<(u32, u32, Vec<u8>)> {
    let gpu = open()?;
    let mut text = text_system();
    text.shape_visible::<(usize, &str)>([]);
    let (width, height, pixels, result) = draw(&gpu, &mut text, scene, logical, scale);
    assert_eq!(result, Ok(()));
    Some((width, height, pixels))
}

fn pixel(pixels: &[u8], width: u32, (x, y): (u32, u32)) -> [u8; 4] {
    let n = ((y * width + x) * 4) as usize;
    [pixels[n], pixels[n + 1], pixels[n + 2], pixels[n + 3]]
}

fn near(got: [u8; 4], want: Rgba) -> bool {
    got.iter()
        .zip(want.0)
        .all(|(got, want)| got.abs_diff(want) <= TOLERANCE)
}

#[test]
fn shapes_at_scale_1() {
    let Some((width, height, pixels)) = draw_shapes(&shapes_scene(), SHAPES_SIZE, 1.0) else {
        return;
    };
    assert!(near(pixel(&pixels, width, (11, 29)), DISC));
    assert!(near(pixel(&pixels, width, (2, 36)), BACKGROUND));
    let edge = pixel(&pixels, width, (16, 29));
    assert!(
        !near(edge, DISC) && !near(edge, BACKGROUND),
        "{edge:?} is not soft"
    );
    check("shapes_1", (width, height, &pixels));
}

#[test]
fn shapes_at_scale_2() {
    let Some((width, height, pixels)) = draw_shapes(&shapes_scene(), SHAPES_SIZE, 2.0) else {
        return;
    };
    assert!(near(pixel(&pixels, width, (24, 60)), DISC));
    check("shapes_2", (width, height, &pixels));
}

#[test]
fn thin_lines_at_scale_1_25() {
    let Some((width, height, pixels)) = draw_shapes(&thin_scene(), THIN_SIZE, 1.25) else {
        return;
    };
    let column = 41;
    let lit = (0..height)
        .filter(|&y| !near(pixel(&pixels, width, (column, y)), BACKGROUND))
        .count();
    assert!(lit > 15, "the 0.2 px line lit {lit} rows");
    check("shapes_thin_1_25", (width, height, &pixels));
}

#[test]
fn shapes_lie_between_images_and_text() {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible(LINES.iter().copied().enumerate());
    let mut renderer = Renderer::new(&gpu, FORMAT);
    let mut scene = image_scene(
        &mut renderer,
        &gpu,
        &checker(),
        Rect::new(80.0, 4.0, 16.0, 16.0),
        vec![quad(0.0, 24.0, TEXT_SIZE.0, 20.0, Rgba::rgb(40, 46, 60))],
    );
    let layer = &mut scene.layers[0];
    layer.text = text_scene(full_clip()).layers.remove(0).text;
    layer.shapes = vec![
        Shape::RoundBox {
            rect: Rect::new(20.0, 4.0, 34.0, 20.0),
            radius: 6.0,
            color: Rgba::rgb(70, 90, 150),
        },
        Shape::Circle {
            center: (88.0, 12.0),
            radius: 6.0,
            ring: None,
            color: DISC,
        },
        segment((2.0, 34.0), (110.0, 34.0), 3.0, Rgba::rgb(60, 200, 90)),
    ];
    layer.over = vec![quad(54.0, 4.0, 2.0, 40.0, Rgba::rgb(255, 200, 0))];
    let (width, height, pixels, result) =
        draw_with(&gpu, &mut text, &mut renderer, &scene, TEXT_SIZE, 1.0);
    assert_eq!(result, Ok(()));
    assert!(near(pixel(&pixels, width, (88, 12)), DISC));
    assert!(near(
        pixel(&pixels, width, (54, 34)),
        Rgba::rgb(255, 200, 0)
    ));
    check("shapes_and_text", (width, height, &pixels));
}

#[test]
fn a_corner_quad_is_its_color_inside_the_arc_and_outside_beyond_it() {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible::<(usize, &str)>([]);
    let (red, blue) = (Rgba::rgb(255, 0, 0), Rgba::rgb(0, 0, 255));
    let corner = Quad {
        corner: Some(Corner {
            at: CornerAt::TopLeft,
            square: Rect::new(0.0, 0.0, 8.0, 8.0),
            outside: blue,
        }),
        ..quad(0.0, 0.0, 8.0, 8.0, red)
    };
    let scene = Scene {
        background: Rgba::rgb(0, 0, 0),
        layers: vec![Layer {
            under: vec![corner],
            ..Layer::default()
        }],
    };
    let (width, _, pixels, result) = draw(&gpu, &mut text, &scene, (16.0, 16.0), 1.0);
    assert_eq!(result, Ok(()));
    assert_eq!(pixel(&pixels, width, (7, 7)), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, width, (7, 2)), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, width, (0, 0)), [0, 0, 255, 255]);
    let [r, g, b, a] = pixel(&pixels, width, (2, 2));
    assert!(r > 0 && b > 0 && g == 0 && a == 255, "{r} {g} {b} {a}");
    assert_eq!(pixel(&pixels, width, (12, 12)), [0, 0, 0, 255]);
}

#[test]
fn a_translucent_corner_blends_inside_and_outside_over_the_target() {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible::<(usize, &str)>([]);
    let half = |r, g, b| Rgba::new(r, g, b, 128);
    let corner = Quad {
        corner: Some(Corner {
            at: CornerAt::BottomRight,
            square: Rect::new(8.0, 8.0, 8.0, 8.0),
            outside: half(0, 0, 255),
        }),
        ..quad(8.0, 8.0, 8.0, 8.0, half(255, 0, 0))
    };
    let scene = Scene {
        background: Rgba::rgb(0, 255, 0),
        layers: vec![Layer {
            under: vec![corner],
            ..Layer::default()
        }],
    };
    let (width, _, pixels, result) = draw(&gpu, &mut text, &scene, (16.0, 16.0), 1.0);
    assert_eq!(result, Ok(()));
    let (inside, outside) = (
        pixel(&pixels, width, (9, 9)),
        pixel(&pixels, width, (15, 15)),
    );
    assert!(near(inside, Rgba::rgb(188, 188, 0)), "{inside:?}");
    assert!(near(outside, Rgba::rgb(0, 188, 188)), "{outside:?}");
    assert_eq!(pixel(&pixels, width, (2, 2)), [0, 255, 0, 255]);
}

#[test]
fn a_corner_split_into_pieces_draws_the_whole_corners_pixels() {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    text.shape_visible::<(usize, &str)>([]);
    let (red, blue) = (Rgba::rgb(255, 0, 0), Rgba::rgb(0, 0, 255));
    let square = Rect::new(2.0, 2.0, 12.0, 12.0);
    let piece = |rect: Rect| Quad {
        corner: Some(Corner {
            at: CornerAt::TopRight,
            square,
            outside: blue,
        }),
        ..Quad::new(rect, red)
    };
    let mut render = |under: Vec<Quad>, scale: f32| {
        let scene = Scene {
            background: Rgba::rgb(0, 0, 0),
            layers: vec![Layer {
                under,
                ..Layer::default()
            }],
        };
        let (_, _, pixels, result) = draw(&gpu, &mut text, &scene, (16.0, 16.0), scale);
        assert_eq!(result, Ok(()));
        pixels
    };
    for scale in [1.0, 1.25, 2.0] {
        let whole = render(vec![piece(square)], scale);
        let pieces = render(
            vec![
                piece(Rect::new(2.0, 2.0, 12.0, 3.3)),
                piece(Rect::new(2.0, 5.3, 7.0, 8.7)),
                piece(Rect::new(9.0, 5.3, 5.0, 8.7)),
            ],
            scale,
        );
        assert_eq!(whole, pieces, "at scale {scale}");
    }
}

const SESSION_SIZE: (f32, f32) = (220.0, 140.0);
const SESSION_ROWS: usize = 5;
const SESSION_TOP: f32 = 14.0;
const GUTTER: Rgba = Rgba::rgb(110, 115, 140);
const CURRENT: Rgba = Rgba::rgb(240, 200, 120);

#[derive(Clone, Copy, Debug)]
enum Step {
    Type(char),
    Move(usize),
    Blink,
    Scroll(usize),
    Popup(bool),
    Split(bool),
    Scale(f32),
}

/// Where a frame's lines start among the shaped lines.
struct Shown {
    first: (usize, usize),
    second: Option<(usize, usize)>,
    status: usize,
    popup: usize,
}

/// An editor's worth of text: a tab bar, panes with gutters, a status
/// line, a popup, as `querion-ui` lays them out.
struct Session {
    lines: Vec<String>,
    top: usize,
    cursor: usize,
    cursor_on: bool,
    popup: bool,
    split: bool,
    scale: f32,
}

impl Session {
    fn new() -> Self {
        let lines = (0..40)
            .map(|n| match n % 4 {
                0 => format!("fn item_{n}() -> u32 {{"),
                1 => format!("    let x{n} = {n} * 7; // ok"),
                2 => format!("    x{} + 1", n - 1),
                _ => "}".to_owned(),
            })
            .collect();
        Self {
            lines,
            top: 0,
            cursor: 2,
            cursor_on: true,
            popup: false,
            split: false,
            scale: 1.0,
        }
    }

    fn apply(&mut self, step: Step) {
        match step {
            Step::Type(c) => self.lines[self.cursor].push(c),
            Step::Move(lines) => self.cursor += lines,
            Step::Blink => self.cursor_on = !self.cursor_on,
            Step::Scroll(lines) => {
                self.top += lines;
                self.cursor = self.cursor.max(self.top);
            }
            Step::Popup(open) => self.popup = open,
            Step::Split(open) => self.split = open,
            Step::Scale(scale) => self.scale = scale,
        }
    }

    /// Shapes the frame's lines in screen order: the tab bar's, each
    /// pane's gutter and body, the status line's and the popup's.
    fn shape(&self, text: &mut TextSystem) -> Shown {
        let mut shown: Vec<(String, Vec<ColorSpan>)> = vec![
            ("main.rs".to_owned(), Vec::new()),
            ("lib.rs".to_owned(), Vec::new()),
        ];
        let pane = |shown: &mut Vec<(String, Vec<ColorSpan>)>, top: usize| {
            let gutter = shown.len();
            for row in top..top + SESSION_ROWS {
                let number = format!("{:>3}", row + 1);
                let color = if row == self.cursor { CURRENT } else { GUTTER };
                let spans = vec![ColorSpan {
                    bytes: 0..number.len(),
                    color,
                    face: Face::Regular,
                }];
                shown.push((number, spans));
            }
            let body = shown.len();
            shown.extend(
                self.lines[top..top + SESSION_ROWS]
                    .iter()
                    .map(|line| (line.clone(), Vec::new())),
            );
            (gutter, body)
        };
        let first = pane(&mut shown, self.top);
        let second = self.split.then(|| pane(&mut shown, self.top + 7));
        let status = shown.len();
        shown.push((
            format!(
                "NOR  main.rs  {}:{}",
                self.cursor + 1,
                self.lines[self.cursor].len()
            ),
            Vec::new(),
        ));
        let popup = shown.len();
        if self.popup {
            shown.push(("item_4  fn() -> u32".to_owned(), Vec::new()));
            shown.push(("item_8  fn() -> u32".to_owned(), Vec::new()));
        }
        text.shape_visible(
            shown
                .iter()
                .enumerate()
                .map(|(n, (line, spans))| (n, line.as_str(), spans.as_slice())),
        );
        Shown {
            first,
            second,
            status,
            popup,
        }
    }

    /// Shapes the frame's lines and returns its scene.
    #[allow(clippy::cast_precision_loss)]
    fn frame(&self, text: &mut TextSystem) -> Scene {
        let Shown {
            first,
            second,
            status,
            popup,
        } = self.shape(text);
        let width = SESSION_SIZE.0;
        let pane_height = SESSION_ROWS as f32 * 20.0;
        let pane_width = if self.split { width / 2.0 } else { width };
        let mut runs = Vec::new();
        let mut pane_runs = |(gutter, body): (usize, usize), left: f32| {
            runs.push(TextRun {
                lines: gutter..gutter + SESSION_ROWS,
                origin: (left + 2.0, SESSION_TOP),
                clip: Rect::new(left, SESSION_TOP, 28.0, pane_height),
                color: GUTTER,
            });
            runs.push(TextRun {
                lines: body..body + SESSION_ROWS,
                origin: (left + 30.4, SESSION_TOP),
                clip: Rect::new(left + 30.0, SESSION_TOP, pane_width - 30.0, pane_height),
                color: FOREGROUND,
            });
        };
        pane_runs(first, 0.0);
        if let Some(second) = second {
            pane_runs(second, width / 2.0 + 0.3);
        }
        runs.push(TextRun {
            lines: status..status + 1,
            origin: (4.0, SESSION_TOP + pane_height + 2.0),
            clip: Rect::new(0.0, SESSION_TOP + pane_height, width, 22.0),
            color: FOREGROUND,
        });
        let under = if self.cursor_on && self.cursor >= self.top {
            let row = (self.cursor - self.top) as f32;
            vec![quad(
                30.4 + self.lines[self.cursor].len() as f32 * 8.4,
                SESSION_TOP + row * 20.0,
                2.0,
                20.0,
                FOREGROUND,
            )]
        } else {
            Vec::new()
        };
        let mut layers = vec![
            Layer {
                text: vec![TextRun {
                    lines: 0..2,
                    origin: (4.0, -3.0),
                    clip: Rect::new(0.0, 0.0, width, SESSION_TOP),
                    color: GUTTER,
                }],
                ..Layer::default()
            },
            Layer {
                under,
                text: runs,
                ..Layer::default()
            },
        ];
        if self.popup {
            let rect = Rect::new(40.0, 30.5, 150.0, 44.0);
            layers.push(Layer {
                base: Base {
                    color: BACKGROUND,
                    quads: vec![Quad::new(rect, Rgba::rgb(50, 54, 70))],
                },
                text: vec![TextRun {
                    lines: popup..popup + 2,
                    origin: (44.25, 32.5),
                    clip: rect,
                    color: FOREGROUND,
                }],
                ..Layer::default()
            });
        }
        Scene {
            background: BACKGROUND,
            layers,
        }
    }
}

/// Draws `steps` through one renderer kept across frames and checks
/// every frame against a fresh renderer's.
fn check_session(steps: &[Step]) {
    let Some(gpu) = open() else { return };
    let mut text = text_system();
    let mut session = Session::new();
    let mut kept = Renderer::new(&gpu, FORMAT);
    for (n, step) in [None].into_iter().chain(steps.iter().map(Some)).enumerate() {
        if let Some(&step) = step {
            session.apply(step);
        }
        let scene = session.frame(&mut text);
        let scale = session.scale;
        let (_, _, long, result) =
            draw_with(&gpu, &mut text, &mut kept, &scene, SESSION_SIZE, scale);
        assert_eq!(result, Ok(()), "frame {n} after {step:?}");
        let (_, _, fresh, result) = draw(&gpu, &mut text, &scene, SESSION_SIZE, scale);
        assert_eq!(result, Ok(()), "frame {n} after {step:?}");
        let (bad, _) = compare(&long, &fresh);
        assert_eq!(bad, 0, "frame {n} after {step:?}: {bad} pixels differ");
    }
}

#[test]
fn typing_and_moving_draw_as_a_fresh_renderer() {
    check_session(&[
        Step::Type('x'),
        Step::Type('y'),
        Step::Move(1),
        Step::Type('z'),
        Step::Blink,
        Step::Blink,
        Step::Blink,
    ]);
}

#[test]
fn scrolling_draws_as_a_fresh_renderer() {
    check_session(&[
        Step::Scroll(1),
        Step::Scroll(1),
        Step::Scroll(3),
        Step::Type('x'),
        Step::Scroll(3),
        Step::Scroll(1),
    ]);
}

#[test]
fn popups_and_split_panes_draw_as_a_fresh_renderer() {
    check_session(&[
        Step::Popup(true),
        Step::Type('x'),
        Step::Popup(false),
        Step::Split(true),
        Step::Type('y'),
        Step::Scroll(1),
        Step::Popup(true),
        Step::Split(false),
        Step::Popup(false),
    ]);
}

#[test]
fn a_scale_change_draws_as_a_fresh_renderer() {
    check_session(&[
        Step::Scale(1.5),
        Step::Type('x'),
        Step::Scroll(1),
        Step::Scale(2.0),
        Step::Scale(1.0),
        Step::Type('y'),
        Step::Scale(1.5),
    ]);
}

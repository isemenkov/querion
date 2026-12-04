use std::env;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

use querion_render::{Gpu, Layer, OffscreenTarget, Renderer, Scene, Shape, Viewport};
use querion_ui::Theme;
use wgpu::TextureFormat;

const FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const TOLERANCE: u8 = 2;
const UPDATE_ENV: &str = "QUERION_UPDATE_PNG";

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn physical(logical: (f32, f32), scale: f32) -> (u32, u32) {
    (
        (logical.0 * scale).ceil() as u32,
        (logical.1 * scale).ceil() as u32,
    )
}

fn reference_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/png")
        .join(format!("{name}.png"))
}

fn write_png(path: &Path, width: u32, height: u32, pixels: &[u8]) {
    if let Some(dir) = path.parent() {
        assert!(fs::create_dir_all(dir).is_ok(), "{}", dir.display());
    }
    let file = File::create(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let written = encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(pixels));
    assert!(written.is_ok(), "{}: {written:?}", path.display());
}

fn read_png(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let file = File::open(path).ok()?;
    let mut reader = png::Decoder::new(BufReader::new(file)).read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    pixels.truncate(info.buffer_size());
    Some((info.width, info.height, pixels))
}

/// `shapes` alone over the default background, the window's top left
/// `logical` pixels at `scale`, against `tests/png/<name>.png`;
/// `QUERION_UPDATE_PNG=1` rewrites the reference. Skipped without a GPU.
pub(crate) fn assert_shapes_match(name: &str, shapes: Vec<Shape>, logical: (f32, f32), scale: f32) {
    let gpu = match Gpu::offscreen() {
        Ok(gpu) => gpu,
        Err(error) => {
            println!("skipped: {error}");
            return;
        }
    };
    let scene = Scene {
        background: Theme::default().background,
        layers: vec![Layer {
            shapes,
            ..Layer::default()
        }],
    };
    let size = physical(logical, scale);
    let mut text = querion_render::TextSystem::bundled_only(querion_render::TextSettings {
        family: "JetBrains Mono".to_owned(),
        font_size: 14.0,
        line_height: 20.0,
        tab_width: 4,
        ligatures: true,
    });
    let mut renderer = Renderer::new(&gpu, FORMAT);
    let target = OffscreenTarget::new(&gpu, size, FORMAT);
    let prepared = renderer.prepare(&gpu, &mut text, &scene, Viewport { size, scale });
    assert!(prepared.is_ok(), "{prepared:?}");
    let mut drawn = Ok(());
    gpu.draw(target.view(), FORMAT, scene.background, |pass| {
        drawn = renderer.render(pass);
    });
    assert!(drawn.is_ok(), "{drawn:?}");
    let pixels = target
        .read(&gpu)
        .unwrap_or_else(|| panic!("read back failed"));
    let reference = reference_path(name);
    if env::var_os(UPDATE_ENV).is_some_and(|value| value == "1") {
        write_png(&reference, size.0, size.1, &pixels);
        return;
    }
    let Some((width, height, expected)) = read_png(&reference) else {
        panic!(
            "no reference {}; run with {UPDATE_ENV}=1 to store it",
            reference.display()
        );
    };
    assert_eq!((width, height), size);
    let bad = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
        .filter(|(got, want)| {
            got.iter()
                .zip(*want)
                .any(|(g, w)| g.abs_diff(*w) > TOLERANCE)
        })
        .count();
    assert_eq!(bad, 0, "pixels off the reference");
}

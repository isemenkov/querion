use std::sync::mpsc;

use querion_render::{
    Base, Corner, CornerAt, Gpu, Layer, OffscreenTarget, Quad, Rect, Renderer, Rgba, Scene,
    TextSettings, TextSystem, Viewport, convert,
};
use wgpu::{
    BufferDescriptor, BufferUsages, CommandEncoderDescriptor, Extent3d, MapMode, Origin3d,
    PollType, TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo, TextureAspect,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureViewDescriptor,
};

const SIZE: u32 = 4;
const ROW_BYTES: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

fn read_back(gpu: &Gpu, color: Rgba, format: TextureFormat) -> Option<Vec<u8>> {
    let texture = gpu.device().create_texture(&TextureDescriptor {
        label: Some("target"),
        size: Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    gpu.clear(
        &texture.create_view(&TextureViewDescriptor::default()),
        format,
        color,
    );
    let buffer = gpu.device().create_buffer(&BufferDescriptor {
        label: Some("read back"),
        size: u64::from(ROW_BYTES * SIZE),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device()
        .create_command_encoder(&CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: Origin3d::ZERO,
            aspect: TextureAspect::All,
        },
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ROW_BYTES),
                rows_per_image: Some(SIZE),
            },
        },
        Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue().submit([encoder.finish()]);
    let (sender, receiver) = mpsc::channel();
    buffer.slice(..).map_async(MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    gpu.device().poll(PollType::wait_indefinitely()).ok()?;
    receiver.recv().ok()?.ok()?;
    let pixels = buffer.slice(..).get_mapped_range().ok()?.to_vec();
    Some(pixels)
}

fn open() -> Option<Gpu> {
    match Gpu::offscreen() {
        Ok(gpu) => Some(gpu),
        Err(error) => {
            println!("skipped: {error}");
            None
        }
    }
}

fn assert_near(actual: &[u8], expected: [u8; 4]) {
    for (channel, (&got, want)) in actual.iter().zip(expected).enumerate() {
        assert!(
            got.abs_diff(want) <= 1,
            "channel {channel}: got {got}, want {want} (pixel {actual:?})"
        );
    }
}

#[test]
fn clear_fills_every_pixel() {
    let Some(gpu) = open() else { return };
    let pixels = read_back(&gpu, Rgba::rgb(255, 128, 0), TextureFormat::Rgba8Unorm);
    assert!(pixels.is_some(), "read back failed");
    let pixels = pixels.unwrap_or_default();
    for row in 0..SIZE as usize {
        for column in 0..SIZE as usize {
            let at = row * ROW_BYTES as usize + column * 4;
            assert_near(&pixels[at..at + 4], [255, 128, 0, 255]);
        }
    }
}

#[test]
fn clear_on_srgb_target_stores_the_srgb_color() {
    let Some(gpu) = open() else { return };
    let pixels = read_back(&gpu, Rgba::rgb(128, 0, 255), TextureFormat::Rgba8UnormSrgb);
    assert!(pixels.is_some(), "read back failed");
    assert_near(&pixels.unwrap_or_default()[..4], [128, 0, 255, 255]);
}

fn no_text() -> TextSystem {
    let mut text = TextSystem::bundled_only(TextSettings {
        family: "JetBrains Mono".to_owned(),
        font_size: 14.0,
        line_height: 20.0,
        tab_width: 4,
        ligatures: true,
    });
    text.shape_visible::<(usize, &str)>([]);
    text
}

fn drawn(gpu: &Gpu, scene: &Scene, size: (u32, u32), scale: f32, format: TextureFormat) -> Vec<u8> {
    let target = OffscreenTarget::new(gpu, size, format);
    let mut text = no_text();
    let mut renderer = Renderer::new(gpu, format);
    let viewport = Viewport { size, scale };
    assert_eq!(renderer.prepare(gpu, &mut text, scene, viewport), Ok(()));
    let mut render_result = Ok(());
    gpu.draw(target.view(), format, scene.background, |pass| {
        render_result = renderer.render(pass);
    });
    assert_eq!(render_result, Ok(()));
    let pixels = target.read(gpu);
    assert!(pixels.is_some(), "read back failed");
    pixels.unwrap_or_default()
}

fn corner(rect: Rect, at: CornerAt, color: Rgba, outside: Rgba) -> Quad {
    Quad {
        corner: Some(Corner {
            at,
            square: rect,
            outside,
        }),
        ..Quad::new(rect, color)
    }
}

#[test]
fn a_base_draws_what_its_quads_draw_blended_under() {
    let Some(gpu) = open() else { return };
    let (outer, inner) = (Rgba::new(84, 138, 247, 40), Rgba::new(199, 125, 187, 60));
    let quads = vec![
        Quad::new(Rect::new(0.0, 4.0, 40.0, 6.0), Rgba::new(255, 255, 255, 12)),
        Quad::new(Rect::new(2.0, 2.0, 36.0, 24.0), outer),
        corner(
            Rect::new(8.0, 6.0, 6.0, 6.0),
            CornerAt::TopLeft,
            inner,
            outer,
        ),
        Quad::new(Rect::new(14.0, 6.0, 24.0, 6.0), inner),
        Quad::new(Rect::new(8.0, 12.0, 30.0, 8.0), inner),
        corner(
            Rect::new(2.0, 20.0, 6.0, 6.0),
            CornerAt::BottomLeft,
            outer,
            Rgba::TRANSPARENT,
        ),
        corner(
            Rect::new(32.0, 20.0, 6.0, 6.0),
            CornerAt::BottomRight,
            Rgba::new(255, 0, 0, 90),
            Rgba::new(0, 255, 0, 30),
        ),
        Quad::new(Rect::new(20.0, 0.0, 3.0, 28.0), Rgba::new(250, 200, 0, 70)),
    ];
    let after = vec![Quad::new(
        Rect::new(10.0, 8.0, 12.0, 10.0),
        Rgba::new(0, 120, 255, 80),
    )];
    let background = Rgba::rgb(30, 31, 34);
    let blended = Scene {
        background,
        layers: vec![Layer {
            under: quads.iter().chain(&after).copied().collect(),
            ..Layer::default()
        }],
    };
    let based = Scene {
        background,
        layers: vec![Layer {
            base: Base {
                color: background,
                quads,
            },
            under: after,
            ..Layer::default()
        }],
    };
    for format in [TextureFormat::Rgba8UnormSrgb, TextureFormat::Rgba8Unorm] {
        for scale in [1.0, 1.5] {
            let size = (
                convert::u32_from_f32(40.0 * scale) + 2,
                convert::u32_from_f32(28.0 * scale) + 2,
            );
            let want = drawn(&gpu, &blended, size, scale, format);
            let got = drawn(&gpu, &based, size, scale, format);
            let worst = want
                .iter()
                .zip(&got)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or_default();
            assert!(
                worst <= 2,
                "{format:?} at {scale}: base differs from blending by up to {worst}"
            );
        }
    }
}

#[test]
fn opaque_quad_fills_only_its_rect() {
    let Some(gpu) = open() else { return };
    let (width, height) = (16u32, 12u32);
    let format = TextureFormat::Rgba8UnormSrgb;
    let target = OffscreenTarget::new(&gpu, (width, height), format);
    let mut text = no_text();
    let scene = Scene {
        background: Rgba::rgb(0, 0, 0),
        layers: vec![Layer {
            under: vec![Quad::new(
                Rect::new(4.0, 3.0, 8.0, 5.0),
                Rgba::rgb(200, 100, 50),
            )],
            ..Layer::default()
        }],
    };
    let mut renderer = Renderer::new(&gpu, format);
    let viewport = Viewport {
        size: (width, height),
        scale: 1.0,
    };
    assert_eq!(renderer.prepare(&gpu, &mut text, &scene, viewport), Ok(()));
    let mut render_result = Ok(());
    gpu.draw(target.view(), format, scene.background, |pass| {
        render_result = renderer.render(pass);
    });
    assert_eq!(render_result, Ok(()));
    let pixels = target.read(&gpu);
    assert!(pixels.is_some(), "read back failed");
    let pixels = pixels.unwrap_or_default();
    for y in 0..height {
        for x in 0..width {
            let at = ((y * width + x) * 4) as usize;
            let inside = (4..12).contains(&x) && (3..8).contains(&y);
            let want = if inside {
                [200, 100, 50, 255]
            } else {
                [0, 0, 0, 255]
            };
            assert_near(&pixels[at..at + 4], want);
        }
    }
}

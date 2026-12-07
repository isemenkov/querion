use querion_render::{
    Carets, Gpu, Layer, OffscreenTarget, Rect, Renderer, Rgba, Scene, TextRun, TextSettings,
    TextSystem, Viewport, convert,
};
use wgpu::TextureFormat;

fn system() -> Option<TextSystem> {
    let text = TextSystem::new(TextSettings {
        family: "JetBrains Mono".to_owned(),
        font_size: 14.0,
        line_height: 20.0,
        tab_width: 4,
        ligatures: true,
    });
    if text.family().is_none() {
        println!("skipped: JetBrains Mono is not installed");
        return None;
    }
    Some(text)
}

fn has_family(text: &TextSystem, part: &str) -> bool {
    text.font_system()
        .db()
        .faces()
        .any(|face| face.families.iter().any(|(name, _)| name.contains(part)))
}

fn carets(text: &mut TextSystem, line: &str) -> Carets {
    text.shape_visible([(0, line)]);
    text.visible_line(0)
        .map_or_else(|| Carets::new("", &[]), |line| line.carets().clone())
}

fn glyph_ids(text: &mut TextSystem, line: &str) -> Vec<u16> {
    text.shape_visible([(0, line)]);
    text.visible_line(0)
        .map_or_default(|line| line.glyphs().map(|glyph| glyph.glyph_id).collect())
}

fn advance(text: &mut TextSystem) -> f32 {
    carets(text, "a").x(1)
}

#[test]
fn ascii_offsets_round_trip() {
    let Some(mut text) = system() else { return };
    let line = "fn main() { let x = 42; }";
    let carets = carets(&mut text, line);
    assert_eq!(carets.len(), line.chars().count());
    for offset in 0..=carets.len() {
        assert_eq!(carets.offset(carets.x(offset)), offset, "offset {offset}");
    }
    assert_eq!(carets.offset(carets.x(carets.len()) + 100.0), carets.len());
    assert_eq!(carets.offset(-5.0), 0);
}

#[test]
fn ascii_positions_advance_by_one_cell() {
    let Some(mut text) = system() else { return };
    let cell = advance(&mut text);
    let carets = carets(&mut text, "abcdef");
    for offset in 0..=6u8 {
        let want = cell * f32::from(offset);
        assert!((carets.x(usize::from(offset)) - want).abs() < 0.01);
    }
}

#[test]
fn tabs_stop_at_tab_width_columns() {
    let Some(mut text) = system() else { return };
    let cell = advance(&mut text);
    for (line, column) in [("\tx", 4.0), ("ab\tx", 4.0), ("abcd\tx", 8.0)] {
        let carets = carets(&mut text, line);
        let x_offset = line.chars().count() - 1;
        let column_found = carets.x(x_offset) / cell;
        assert!(
            (column_found - column).abs() < 0.01,
            "{line:?}: x at column {column_found}, want {column}"
        );
    }
}

#[test]
fn ligatures_split_evenly_with_increasing_x() {
    let Some(mut text) = system() else { return };
    for line in ["a->b", "x != y"] {
        let carets = carets(&mut text, line);
        let multi = carets
            .clusters()
            .filter(|&(from, to, _, _)| to - from > 1)
            .count();
        if multi == 0 {
            let alone: Vec<u16> = line
                .chars()
                .map(|c| glyph_ids(&mut text, &c.to_string())[0])
                .collect();
            let together = glyph_ids(&mut text, line);
            println!(
                "{line:?}: no multi-char cluster; contextual alternates {}",
                if alone == together {
                    "not applied"
                } else {
                    "applied one glyph per char"
                }
            );
        }
        for offset in 1..=carets.len() {
            assert!(
                carets.x(offset) > carets.x(offset - 1),
                "{line:?}: x not increasing at {offset}"
            );
        }
        for offset in 0..=carets.len() {
            assert_eq!(carets.offset(carets.x(offset)), offset, "{line:?} {offset}");
        }
    }
}

#[test]
fn combining_mark_is_one_position() {
    let Some(mut text) = system() else { return };
    let carets = carets(&mut text, "e\u{301}x");
    assert_eq!(carets.len(), 3);
    assert_eq!(carets.x(1), carets.x(0));
    assert!(carets.x(2) > carets.x(0));
    assert_eq!(carets.offset(carets.x(2)), 2);
}

#[test]
fn zwj_emoji_is_one_cluster_from_the_color_font() {
    let Some(mut text) = system() else { return };
    if !has_family(&text, "Color Emoji") {
        println!("skipped: no color emoji font is installed");
        return;
    }
    let line = "\u{1f469}\u{200d}\u{1f4bb}x";
    let carets = carets(&mut text, line);
    assert_eq!(carets.len(), 4);
    assert_eq!(carets.x(1), carets.x(0));
    assert_eq!(carets.x(2), carets.x(0));
    assert!(carets.x(3) > carets.x(0));
    let first = carets.clusters().next();
    assert_eq!(first.map(|(from, to, _, _)| (from, to)), Some((0, 3)));
    let shaped = text.visible_line(0);
    let emoji = shaped.and_then(|line| line.glyphs().find(|glyph| glyph.start == 0));
    let family = emoji
        .and_then(|glyph| text.font_system().db().face(glyph.font_id))
        .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
        .unwrap_or_default();
    assert!(family.contains("Emoji"), "emoji glyph from {family:?}");
}

#[test]
fn arabic_keeps_logical_order_inside_rtl_clusters() {
    let Some(mut text) = system() else { return };
    if !has_family(&text, "Arabic") {
        println!("skipped: no Arabic font is installed");
        return;
    }
    let line = "\u{645}\u{631}\u{62d}\u{628}\u{627} abc";
    text.shape_visible([(0, line)]);
    let Some(shaped) = text.visible_line(0) else {
        panic!("line not shaped");
    };
    let arabic: Vec<_> = shaped.glyphs().filter(|glyph| glyph.start < 10).collect();
    assert!(!arabic.is_empty());
    assert!(arabic.iter().all(|glyph| glyph.level.is_rtl()));
    let carets = shaped.carets();
    for (from, to, left, right) in carets.clusters().filter(|&(from, ..)| from < 5) {
        for offset in from..to {
            let x = carets.x(offset);
            assert!(
                (left - 0.01..=right + 0.01).contains(&x),
                "offset {offset}: x {x} outside {left}..{right}"
            );
        }
    }
    for offset in 1..5 {
        assert!(
            carets.x(offset) <= carets.x(offset - 1),
            "offset {offset}: RTL x must not grow"
        );
    }
    for offset in 0..5 {
        assert_eq!(carets.offset(carets.x(offset) - 0.01), offset, "{offset}");
    }
    let abc = line.chars().count() - 3;
    assert!(carets.x(abc) < carets.x(abc + 1));
}

#[test]
fn offscreen_text_changes_pixels_only_inside_its_box() {
    let Some(mut text) = system() else { return };
    let gpu = match Gpu::offscreen() {
        Ok(gpu) => gpu,
        Err(error) => {
            println!("skipped: {error}");
            return;
        }
    };
    let (width, height) = (64u32, 32u32);
    let target = OffscreenTarget::new(&gpu, (width, height), TextureFormat::Rgba8UnormSrgb);
    let mut renderer = Renderer::new(&gpu, target.format());
    text.shape_visible([(0, "Hg")]);
    let line_width = text.visible_line(0).map_or(0.0, |line| line.width());
    let origin = (4.0, 4.0);
    let clip = Rect::new(
        0.0,
        0.0,
        convert::f32_from_u32(width),
        convert::f32_from_u32(height),
    );
    let scene = Scene {
        background: Rgba::rgb(0, 0, 0),
        layers: vec![Layer {
            text: vec![TextRun {
                lines: 0..1,
                origin,
                clip,
                color: Rgba::rgb(255, 255, 255),
            }],
            ..Layer::default()
        }],
    };
    let viewport = Viewport {
        size: (width, height),
        scale: 1.0,
    };
    let prepared = renderer.prepare(&gpu, &mut text, &scene, viewport);
    assert_eq!(prepared, Ok(()));
    assert_eq!(renderer.glyphs(), 2);
    let mut render_result = Ok(());
    gpu.draw(target.view(), target.format(), scene.background, |pass| {
        render_result = renderer.render(pass);
    });
    assert_eq!(render_result, Ok(()));
    let pixels = target.read(&gpu);
    assert!(pixels.is_some(), "read back failed");
    let pixels = pixels.unwrap_or_default();
    let line_height = text.settings().line_height;
    let mut inside_lit = 0;
    for y in 0..height {
        for x in 0..width {
            let at = ((y * width + x) * 4) as usize;
            let lit = pixels[at..at + 3].iter().any(|&channel| channel > 0);
            let (fx, fy) = (convert::f32_from_u32(x), convert::f32_from_u32(y));
            let inside = fx >= origin.0 - 1.0
                && fx <= origin.0 + line_width + 1.0
                && fy >= origin.1 - 1.0
                && fy <= origin.1 + line_height + 1.0;
            if inside {
                inside_lit += usize::from(lit);
            } else {
                assert!(!lit, "pixel {x},{y} outside the text box is lit");
            }
        }
    }
    assert!(
        inside_lit > 10,
        "only {inside_lit} pixels lit inside the text box"
    );
}

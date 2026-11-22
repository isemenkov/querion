#![allow(clippy::expect_used)]

#[allow(dead_code)]
#[path = "../benches/research/text_prepare.rs"]
mod text_prepare;

use glyph_render::{Gpu, OffscreenTarget, Rect, Rgba, TextRun, TextSettings, TextSystem};
use text_prepare::{Lines, TextModel, Trim, Way};
use wgpu::{PollType, TextureFormat};

const FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const SIZE: (u32, u32) = (640, 360);
const TOLERANCE: u8 = 2;
const BACKGROUND: Rgba = Rgba::rgb(20, 20, 30);

struct Rig {
    gpu: Gpu,
    text: TextSystem,
    lines: Lines,
    target: OffscreenTarget,
}

impl Rig {
    fn new(font_size: f32) -> Self {
        let gpu = Gpu::headless(true).expect("a headless GPU adapter");
        let text = TextSystem::bundled_only(TextSettings {
            family: "JetBrains Mono".to_owned(),
            font_size,
            line_height: font_size * 1.4,
            tab_width: 4,
            ligatures: true,
        });
        let lines = Lines::new(&text);
        let target = OffscreenTarget::new(&gpu, SIZE, FORMAT);
        Self {
            gpu,
            text,
            lines,
            target,
        }
    }

    fn show(&mut self, shown: &[String]) {
        self.text
            .shape_visible(shown.iter().enumerate().map(|(n, s)| (n, s.as_str())));
        self.lines.sync(&self.text);
    }

    fn image(&mut self, model: &mut TextModel, layers: &[Vec<TextRun>]) -> (Vec<u8>, usize) {
        let layers: Vec<&[TextRun]> = layers.iter().map(Vec::as_slice).collect();
        let prepared = model.prepare(&self.gpu, &mut self.lines, &layers, SIZE, 1.0);
        self.gpu
            .draw(self.target.view(), FORMAT, BACKGROUND, |pass| {
                model.render(pass);
            });
        self.gpu
            .device()
            .poll(PollType::wait_indefinitely())
            .expect("poll");
        let image = self.target.read(&self.gpu).expect("read back");
        model.trim();
        (image, prepared.skipped)
    }
}

fn run(lines: std::ops::Range<usize>, origin: (f32, f32), clip: Rect, color: Rgba) -> TextRun {
    TextRun {
        lines,
        origin,
        clip,
        color,
    }
}

fn worst(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or_default()
}

fn white() -> Rgba {
    Rgba::rgb(230, 230, 230)
}

/// A tab bar line, a gutter and a pane of text; then frames that show
/// the same, type a char, scroll the pane, recolor it and type again.
fn frames() -> Vec<(Vec<String>, Vec<Vec<TextRun>>)> {
    let bar = Rect::new(0.0, 0.0, 640.0, 30.0);
    let gutter = Rect::new(0.0, 30.0, 40.0, 330.0);
    let pane = Rect::new(40.0, 30.0, 600.0, 330.0);
    let text = |typed: &str| -> Vec<String> {
        let mut shown = vec!["main.rs  other.rs".to_owned()];
        shown.extend((1..=6).map(|n| format!("{n}")));
        shown.extend([
            "fn main() {".to_owned(),
            format!("    let x = 1;{typed}"),
            "    println!(\"{x}\");".to_owned(),
            "}".to_owned(),
            "// end".to_owned(),
            "struct Kept;".to_owned(),
        ]);
        shown
    };
    let scene = |top: f32, color: Rgba| {
        vec![
            vec![run(0..1, (4.0, 4.0), bar, white())],
            vec![
                run(1..7, (4.0, 30.0 + top), gutter, Rgba::rgb(120, 120, 120)),
                run(7..13, (44.0, 30.0 + top), pane, color),
            ],
        ]
    };
    let green = Rgba::rgb(120, 220, 120);
    vec![
        (text(""), scene(0.0, white())),
        (text(""), scene(0.0, white())),
        (text("x"), scene(0.0, white())),
        (text("x"), scene(0.0, white())),
        (text("x"), scene(-20.0, white())),
        (text("x"), scene(-20.0, green)),
        (text(""), scene(-20.0, green)),
        (text(""), scene(-20.0, green)),
        (text(""), scene(-20.0, green)),
    ]
}

#[test]
fn skipping_draws_what_preparing_every_frame_draws() {
    let mut rig = Rig::new(14.0);
    let mut now = TextModel::new(&rig.gpu, FORMAT, Way::Now, Trim::EveryFrame);
    let mut skipping = [
        TextModel::new(&rig.gpu, FORMAT, Way::SkipLayer, Trim::Every(3)),
        TextModel::new(&rig.gpu, FORMAT, Way::SkipGroup, Trim::Every(3)),
    ];
    let mut skipped = [0; 2];
    for (step, (shown, layers)) in frames().into_iter().enumerate() {
        rig.show(&shown);
        let (expected, _) = rig.image(&mut now, &layers);
        for (n, model) in skipping.iter_mut().enumerate() {
            let (image, kept) = rig.image(model, &layers);
            skipped[n] += kept;
            assert!(
                worst(&image, &expected) <= TOLERANCE,
                "frame {step}: {model:?} differs from preparing every frame"
            );
        }
    }
    assert!(
        skipped.iter().all(|&n| n > 0),
        "every skipping model kept a renderer at least once: {skipped:?}"
    );
    assert!(
        skipped[1] > skipped[0],
        "renderers per clip keep more than per layer: {skipped:?}"
    );
}

/// Chars each frame's second layer shows, distinct between frames and,
/// over four subpixel origins, more glyphs than the glyph texture holds
/// at a large font, so new glyphs evict old ones.
fn pool() -> Vec<char> {
    ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .chain('А'..='я')
        .chain('Α'..='Ω')
        .chain('α'..='ω')
        .collect()
}

fn pressure(trim: Trim) -> (usize, u8) {
    let mut rig = Rig::new(48.0);
    let mut now = TextModel::new(&rig.gpu, FORMAT, Way::Now, Trim::EveryFrame);
    let mut skipping = TextModel::new(&rig.gpu, FORMAT, Way::SkipLayer, trim);
    let kept = Rect::new(0.0, 0.0, 640.0, 80.0);
    let changing = Rect::new(0.0, 80.0, 640.0, 280.0);
    let pool = pool();
    let mut kept_frames = 0;
    let mut worst_seen = 0;
    let frames = [0.0, 0.25, 0.5, 0.75]
        .into_iter()
        .flat_map(|x| pool.chunks(36).map(move |chunk| (x, chunk)));
    for (step, (x, chunk)) in frames.enumerate() {
        let rows: Vec<String> = chunk.chunks(12).map(|row| row.iter().collect()).collect();
        let mut shown = vec!["#{}[]<>|~^&%$".to_owned()];
        shown.extend(rows.iter().cloned());
        rig.show(&shown);
        let layers = vec![
            vec![run(0..1, (0.0, 0.0), kept, white())],
            vec![run(1..shown.len(), (x, 80.0), changing, white())],
        ];
        let (expected, _) = rig.image(&mut now, &layers);
        let (image, skipped) = rig.image(&mut skipping, &layers);
        if step > 0 && skipped > 0 {
            kept_frames += 1;
        }
        worst_seen = worst_seen.max(worst(&image, &expected));
    }
    (kept_frames, worst_seen)
}

#[test]
fn kept_glyphs_survive_atlas_pressure_when_trimmed_only_before_a_full_frame() {
    let (kept, worst) = pressure(Trim::Every(1000));
    assert!(kept > 2, "the first layer was kept in {kept} frames");
    assert!(
        worst <= TOLERANCE,
        "a kept glyph was evicted: off by {worst}"
    );
}

#[test]
fn trimming_after_every_frame_evicts_kept_glyphs() {
    let (kept, worst) = pressure(Trim::EveryFrame);
    assert!(kept > 2, "the first layer was kept in {kept} frames");
    assert!(
        worst > TOLERANCE,
        "the check should see a kept glyph overwritten"
    );
}

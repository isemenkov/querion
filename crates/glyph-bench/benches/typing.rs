#![allow(clippy::expect_used)]

use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::hint::black_box;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use divan::Bencher;
use glyph_config::keymap::defaults;
use glyph_config::{Key, KeyCode, KeymapFile, Modifiers};
use glyph_core::search::{Query, find_all};
use glyph_core::{Rope, Selection};
use glyph_editor::{Axis, Editor, HIT_CAP, KeyPress, Keymap, Mode, Request};
use glyph_render::{
    Gpu, Layer, OffscreenTarget, Quad, Rect, Renderer, Scene, TextRun, TextSettings, TextSystem,
    Viewport,
};
use glyph_ui::{
    Compositor, FrameInput, Minibuffer, Panes, TabBar, Theme, Viewport as PaneViewport,
};
use wgpu::{
    BufferDescriptor, BufferUsages, COPY_BYTES_PER_ROW_ALIGNMENT, CommandEncoderDescriptor,
    Extent3d, LoadOp, MapMode, Operations, PollType, RenderPassColorAttachment,
    RenderPassDescriptor, StoreOp, TexelCopyBufferInfo, TexelCopyBufferLayout, Texture,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor,
};

const SOURCES: [&str; 6] = [
    include_str!("../../glyph-core/src/text.rs"),
    include_str!("../../glyph-core/src/position.rs"),
    include_str!("../../glyph-core/src/history.rs"),
    include_str!("../../glyph-editor/src/commands.rs"),
    include_str!("../../glyph-editor/src/editor.rs"),
    include_str!("../../glyph-render/src/text.rs"),
];
const DOCUMENT_LINES: usize = 100_000;
const FAMILY: &str = "JetBrains Mono";
const FONT_SIZE: f32 = 14.0;
const LINE_HEIGHT: f32 = 20.0;
const TAB_WIDTH: u16 = 4;
const FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const HD: (u32, u32) = (1920, 1080);
const UHD: (u32, u32) = (3840, 2160);
const CASES: [&str; 3] = ["type_char", "move_cursor", "scroll_line"];
const CHECK_STEPS: usize = 6;
const TOLERANCE: u8 = 2;
const GPU_ENV: &str = "GLYPH_BENCH_GPU";
const BUDGET_ENV: &str = "GLYPH_BENCH_BUDGET";
/// Twice the slowest full-redraw median of change 025 per backend and
/// size, rounded up to 0.5 ms, for the maintainer's RADV (R7 240) and
/// lavapipe in the dev image.
const BUDGETS: [(Backend, (u32, u32), Duration); 4] = [
    (Backend::Hardware, UHD, Duration::from_micros(2500)),
    (Backend::Hardware, HD, Duration::from_millis(2)),
    (Backend::Software, UHD, Duration::from_millis(13)),
    (Backend::Software, HD, Duration::from_millis(6)),
];

static MISSES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn main() -> ExitCode {
    divan::main();
    if !budgets_on() {
        return ExitCode::SUCCESS;
    }
    let misses = MISSES.lock().map(|m| m.clone()).unwrap_or_default();
    if misses.is_empty() {
        eprintln!("every full-redraw case is within its budget");
        return ExitCode::SUCCESS;
    }
    eprintln!("{} cases over budget:", misses.len());
    for miss in &misses {
        eprintln!("  {miss}");
    }
    ExitCode::FAILURE
}

fn budgets_on() -> bool {
    env::var(BUDGET_ENV).is_ok_and(|value| value == "1")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Hardware,
    Software,
}

fn budget(backend: Backend, size: (u32, u32)) -> Option<Duration> {
    BUDGETS
        .iter()
        .find(|(b, s, _)| *b == backend && *s == size)
        .map(|&(_, _, budget)| budget)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    TypeChar,
    MoveCursor,
    ScrollLine,
}

impl Case {
    fn parse(name: &str) -> Self {
        match name {
            "type_char" => Self::TypeChar,
            "move_cursor" => Self::MoveCursor,
            "scroll_line" => Self::ScrollLine,
            _ => panic!("unknown case {name}"),
        }
    }

    /// Typing alternates a char and backspace, a cursor move `l` and `h`,
    /// so the line and the cursor stay put; a scroll is `j` on the bottom
    /// row each time.
    fn press(self, step: usize) -> KeyPress {
        let (code, text) = match (self, step % 2) {
            (Self::TypeChar, 0) => (KeyCode::Char('x'), Some("x")),
            (Self::TypeChar, _) => (KeyCode::Backspace, None),
            (Self::MoveCursor, 0) => (KeyCode::Char('l'), Some("l")),
            (Self::MoveCursor, _) => (KeyCode::Char('h'), Some("h")),
            (Self::ScrollLine, _) => (KeyCode::Char('j'), Some("j")),
        };
        KeyPress {
            key: Key::new(code, Modifiers::NONE),
            fallback: None,
            text: text.map(str::to_owned),
        }
    }
}

fn document() -> String {
    let lines: Vec<&str> = SOURCES.iter().flat_map(|source| source.lines()).collect();
    let mut text: String = lines
        .iter()
        .cycle()
        .take(DOCUMENT_LINES)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    text
}

/// The editor as the binary starts it, the document in place of the
/// sample, with the binary's components: a second document open so the
/// tab bar shows, and the hits of a search ticked on the scrollbar.
fn editor_and_compositor() -> (Editor, Compositor) {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(&defaults(), &KeymapFile::default(), editor.registry())
        .expect("the default keymap");
    editor.set_keymap(keymap);
    let empty = editor.focused_view().document();
    let document = editor.open_document(Rope::from_str(&document()), None);
    editor.open_view(document).expect("a view");
    editor.close_document(empty).expect("closed scratch");
    editor.open_document(Rope::from_str("other\n"), Some(PathBuf::from("other.rs")));
    search(&mut editor, "fn ");
    let mut compositor = Compositor::new(Theme::default());
    compositor.push(Box::new(TabBar::new()));
    compositor.push(Box::new(Panes::new()));
    compositor.push(Box::new(Minibuffer::new()));
    (editor, compositor)
}

/// Searches for `pattern` and takes the hits as the binary's worker
/// would give them, then leaves the cursor where it was.
fn search(editor: &mut Editor, pattern: &str) {
    let view = editor.focused();
    let selection = editor.focused_view().selection().clone();
    let press = |code| KeyPress {
        key: Key::new(code, Modifiers::NONE),
        fallback: None,
        text: None,
    };
    editor
        .key(&press(KeyCode::Char('/')), Instant::now())
        .expect("search prompt");
    editor
        .insert_text(pattern, Instant::now())
        .expect("pattern");
    editor
        .key(&press(KeyCode::Enter), Instant::now())
        .expect("search");
    for request in editor.take_requests() {
        if let Request::FindAll {
            document,
            version,
            generation,
            pattern,
            text,
        } = request
        {
            let query = Query::new(&pattern).expect("a pattern");
            let all = find_all(text.slice(..), &query, usize::MAX, HIT_CAP);
            editor.search_result(document, version, generation, all.ranges, all.capped);
        }
    }
    editor.set_selection(view, selection).expect("selection");
}

/// A drawn quad or text line with where it covers the screen.
#[derive(Debug, Clone, Copy)]
struct Item {
    hash: u64,
    rect: Rect,
}

fn rect_bits(rect: Rect) -> [u32; 4] {
    [rect.x, rect.y, rect.width, rect.height].map(f32::to_bits)
}

/// Every quad and text line of `scene`, sorted by hash.
#[allow(clippy::cast_precision_loss)]
fn items(scene: &Scene, text: &TextSystem, line_height: f32, out: &mut Vec<Item>) {
    out.clear();
    for (n, layer) in scene.layers.iter().enumerate() {
        for (side, quads) in [(0u8, &layer.under), (2, &layer.over)] {
            for quad in quads {
                let mut hasher = DefaultHasher::new();
                (n, side, rect_bits(quad.rect), quad.color).hash(&mut hasher);
                out.push(Item {
                    hash: hasher.finish(),
                    rect: quad.rect,
                });
            }
        }
        for run in &layer.text {
            for (k, index) in run.lines.clone().enumerate() {
                let y = run.origin.1 + k as f32 * line_height;
                let line = text.visible_line(index).map_or("", |line| line.text());
                let mut hasher = DefaultHasher::new();
                (n, 1u8, line, run.origin.0.to_bits(), y.to_bits()).hash(&mut hasher);
                (run.color, rect_bits(run.clip)).hash(&mut hasher);
                let band = Rect::new(run.clip.x, y, run.clip.width, line_height);
                if let Some(rect) = intersection(band, run.clip) {
                    out.push(Item {
                        hash: hasher.finish(),
                        rect,
                    });
                }
            }
        }
    }
    out.sort_unstable_by_key(|item| item.hash);
}

/// The union of the items only one of the sorted lists has.
fn damage(previous: &[Item], next: &[Item]) -> Option<Rect> {
    let (mut i, mut j) = (0, 0);
    let mut union: Option<Rect> = None;
    let mut add = |rect: Rect| union = Some(union.map_or(rect, |u| bounding(u, rect)));
    while i < previous.len() && j < next.len() {
        match previous[i].hash.cmp(&next[j].hash) {
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => {
                add(previous[i].rect);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                add(next[j].rect);
                j += 1;
            }
        }
    }
    previous[i..]
        .iter()
        .chain(&next[j..])
        .for_each(|item| add(item.rect));
    union
}

fn bounding(a: Rect, b: Rect) -> Rect {
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Rect::new(left, top, right - left, bottom - top)
}

fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (right > left && bottom > top).then(|| Rect::new(left, top, right - left, bottom - top))
}

/// What `scene` draws inside `damage`: the background as the first quad,
/// the quads and images that reach into it and the text lines whose band reaches
/// within one line of it, so glyphs overhanging a band are drawn too.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn reduced(scene: &Scene, damage: Rect, line_height: f32) -> Scene {
    let reaches = |quad: &&Quad| intersection(quad.rect, damage).is_some();
    let top = damage.y - line_height;
    let bottom = damage.y + damage.height + line_height;
    let layers = scene
        .layers
        .iter()
        .enumerate()
        .map(|(n, layer)| {
            let mut under: Vec<Quad> = Vec::new();
            if n == 0 {
                under.push(Quad {
                    rect: damage,
                    color: scene.background,
                });
            }
            under.extend(layer.under.iter().filter(reaches).copied());
            let text = layer
                .text
                .iter()
                .filter_map(|run| {
                    let y = |k: usize| run.origin.1 + k as f32 * line_height;
                    let count = run.lines.len();
                    let first = (0..count).find(|&k| y(k) + line_height > top)?;
                    let end = (first..count).find(|&k| y(k) >= bottom).unwrap_or(count);
                    (end > first).then(|| TextRun {
                        lines: run.lines.start + first..run.lines.start + end,
                        origin: (run.origin.0, y(first)),
                        clip: run.clip,
                        color: run.color,
                    })
                })
                .collect();
            Layer {
                under,
                images: layer
                    .images
                    .iter()
                    .filter(|draw| intersection(draw.rect, damage).is_some())
                    .copied()
                    .collect(),
                shapes: layer.shapes.clone(),
                text,
                over: layer.over.iter().filter(reaches).copied().collect(),
            }
        })
        .collect();
    Scene {
        background: scene.background,
        layers,
    }
}

/// `damage` in whole pixels of a `size` target at scale 1, rounded out.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn scissor(damage: Rect, (width, height): (u32, u32)) -> Option<[u32; 4]> {
    let clamp = |v: f32, max: u32| (v.max(0.0) as u32).min(max);
    let left = clamp(damage.x.floor(), width);
    let top = clamp(damage.y.floor(), height);
    let right = clamp((damage.x + damage.width).ceil(), width);
    let bottom = clamp((damage.y + damage.height).ceil(), height);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

fn texture(gpu: &Gpu, (width, height): (u32, u32), usage: TextureUsages) -> Texture {
    gpu.device().create_texture(&TextureDescriptor {
        label: Some("typing"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: FORMAT,
        usage,
        view_formats: &[],
    })
}

/// The pixels of `texture`, row by row with no padding.
fn read(gpu: &Gpu, texture: &Texture) -> Vec<u8> {
    let (width, height) = (texture.width(), texture.height());
    let row = width * 4;
    let padded = row.div_ceil(COPY_BYTES_PER_ROW_ALIGNMENT) * COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = gpu.device().create_buffer(&BufferDescriptor {
        label: Some("read back"),
        size: u64::from(padded) * u64::from(height),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device()
        .create_command_encoder(&CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    gpu.queue().submit([encoder.finish()]);
    let (sender, receiver) = mpsc::channel();
    buffer.slice(..).map_async(MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    gpu.device()
        .poll(PollType::wait_indefinitely())
        .expect("poll");
    receiver.recv().expect("mapped").expect("mapped");
    let mapped = buffer.slice(..).get_mapped_range().expect("mapped range");
    mapped
        .chunks(padded as usize)
        .flat_map(|line| &line[..row as usize])
        .copied()
        .collect()
}

/// Per-iteration times of the parts of a frame, reported as medians.
#[derive(Debug)]
struct Parts {
    labels: &'static [&'static str],
    rows: Vec<[Duration; 5]>,
    damaged: f64,
}

impl Parts {
    fn new(labels: &'static [&'static str]) -> Self {
        Self {
            labels,
            rows: Vec::new(),
            damaged: 0.0,
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn report(&mut self, name: &str) -> Duration {
        let mut line = format!("{name}:");
        let mut total = Duration::ZERO;
        for (column, label) in self.labels.iter().enumerate() {
            let mut times: Vec<Duration> = self.rows.iter().map(|row| row[column]).collect();
            times.sort_unstable();
            let median = times.get(times.len() / 2).copied().unwrap_or_default();
            total += median;
            let _ = write!(line, " {label} {} µs,", median.as_micros());
        }
        let _ = write!(line, " sum {} µs", total.as_micros());
        if self.damaged > 0.0 {
            let share = 100.0 * self.damaged / self.rows.len().max(1) as f64;
            let _ = write!(line, ", damaged {share:.1} % of the target");
        }
        eprintln!("{line} ({} iterations)", self.rows.len());
        total
    }
}

#[derive(Debug)]
struct Typing {
    gpu: Gpu,
    text: TextSystem,
    editor: Editor,
    compositor: Compositor,
    renderer: Renderer,
    size: (u32, u32),
    case: Case,
    step: usize,
    scene: Scene,
    full: OffscreenTarget,
    retained: Texture,
    retained_view: TextureView,
    presented: Texture,
    previous: Vec<Item>,
    next: Vec<Item>,
}

impl Typing {
    fn new(case: Case, size: (u32, u32)) -> Self {
        let hardware = env::var(GPU_ENV).is_ok_and(|value| value == "hardware");
        let gpu = Gpu::headless(!hardware).expect("a headless GPU adapter");
        let text = TextSystem::bundled_only(TextSettings {
            family: FAMILY.to_owned(),
            font_size: FONT_SIZE,
            line_height: LINE_HEIGHT,
            tab_width: TAB_WIDTH,
            ligatures: true,
        });
        assert!(text.family().is_some(), "{FAMILY} is not bundled");
        let (editor, compositor) = editor_and_compositor();
        let renderer = Renderer::new(&gpu, FORMAT);
        let full = OffscreenTarget::new(&gpu, size, FORMAT);
        let retained = texture(
            &gpu,
            size,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        );
        let retained_view = retained.create_view(&TextureViewDescriptor::default());
        let presented = texture(
            &gpu,
            size,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        );
        let mut typing = Self {
            gpu,
            text,
            editor,
            compositor,
            renderer,
            size,
            case,
            step: 0,
            scene: Scene::default(),
            full,
            retained,
            retained_view,
            presented,
            previous: Vec::new(),
            next: Vec::new(),
        };
        typing.place_cursor();
        typing.scene = typing.frame();
        let scene = typing.scene.clone();
        typing.prepare(&scene);
        typing.draw(&scene, true);
        let line_height = typing.line_height();
        items(&scene, &typing.text, line_height, &mut typing.previous);
        typing
    }

    fn line_height(&self) -> f32 {
        self.text.settings().line_height
    }

    /// Middle row for typing and moving, bottom row for scrolling.
    fn place_cursor(&mut self) {
        self.frame();
        let view = self.editor.focused();
        let rows = self.editor.focused_view().height();
        let text = self.editor.focused_document().text().clone();
        let pos = match self.case {
            Case::TypeChar | Case::MoveCursor => {
                let line = (rows / 2..rows)
                    .find(|&line| text.line(line).len_chars() > 30)
                    .expect("a long line in the middle");
                text.line_to_char(line) + 10
            }
            Case::ScrollLine => text.line_to_char(rows - 1),
        };
        self.editor
            .set_selection(view, Selection::point(pos))
            .expect("selection");
        if self.case == Case::TypeChar {
            self.editor.set_mode(Mode::Insert);
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn frame(&mut self) -> Scene {
        let input = FrameInput {
            size: (self.size.0 as f32, self.size.1 as f32),
            cursor_visible: true,
        };
        for PaneViewport {
            view,
            rows,
            columns,
        } in self.compositor.viewports(&self.editor, &self.text, input)
        {
            self.editor
                .set_view_size(view, rows, columns)
                .expect("view size");
        }
        self.compositor.frame(&self.editor, &mut self.text, input)
    }

    fn key(&mut self) {
        let press = self.case.press(self.step);
        self.step += 1;
        self.editor
            .key(&press, Instant::now())
            .expect("key handled");
    }

    fn prepare(&mut self, scene: &Scene) {
        self.renderer
            .prepare(
                &self.gpu,
                &mut self.text,
                scene,
                Viewport {
                    size: self.size,
                    scale: 1.0,
                },
            )
            .expect("prepare");
    }

    /// A full redraw into the offscreen target, or into the retained
    /// texture when `retained`.
    fn draw(&self, scene: &Scene, retained: bool) {
        let view = if retained {
            &self.retained_view
        } else {
            self.full.view()
        };
        let renderer = &self.renderer;
        let mut result = Ok(());
        self.gpu.draw(view, FORMAT, scene.background, |pass| {
            result = renderer.render(pass);
        });
        result.expect("render");
        self.gpu
            .device()
            .poll(PollType::wait_indefinitely())
            .expect("poll");
    }

    /// Draws the prepared scene into the retained texture inside
    /// `scissor`, keeping the rest, then copies the whole texture into
    /// the stand-in for the swapchain image.
    fn draw_damaged(&self, scissor: Option<[u32; 4]>) {
        let device = self.gpu.device();
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("damage"),
        });
        if let Some([x, y, width, height]) = scissor {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("damage"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &self.retained_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    },
                })],
                ..RenderPassDescriptor::default()
            });
            pass.set_scissor_rect(x, y, width, height);
            self.renderer.render(&mut pass).expect("render");
        }
        encoder.copy_texture_to_texture(
            self.retained.as_image_copy(),
            self.presented.as_image_copy(),
            self.retained.size(),
        );
        self.gpu.queue().submit([encoder.finish()]);
        device.poll(PollType::wait_indefinitely()).expect("poll");
    }

    fn step_full(&mut self) -> [Duration; 5] {
        let start = Instant::now();
        self.key();
        let keyed = Instant::now();
        let scene = self.frame();
        let framed = Instant::now();
        self.prepare(&scene);
        let prepared = Instant::now();
        self.draw(&scene, false);
        self.renderer.trim();
        let drawn = Instant::now();
        self.scene = scene;
        [
            keyed - start,
            framed - keyed,
            prepared - framed,
            drawn - prepared,
            Duration::ZERO,
        ]
    }

    /// One damage frame; also the share of the target it redrew.
    #[allow(clippy::cast_precision_loss)]
    fn step_damaged(&mut self) -> ([Duration; 5], f64) {
        let start = Instant::now();
        self.key();
        let keyed = Instant::now();
        let scene = self.frame();
        let framed = Instant::now();
        let line_height = self.line_height();
        items(&scene, &self.text, line_height, &mut self.next);
        let damaged = damage(&self.previous, &self.next);
        std::mem::swap(&mut self.previous, &mut self.next);
        let reduced = damaged.map(|rect| reduced(&scene, rect, line_height));
        let diffed = Instant::now();
        if let Some(reduced) = &reduced {
            self.prepare(reduced);
        }
        let prepared = Instant::now();
        let scissor = damaged.and_then(|rect| scissor(rect, self.size));
        self.draw_damaged(scissor);
        self.renderer.trim();
        let drawn = Instant::now();
        self.scene = scene;
        let area = scissor.map_or(0.0, |[_, _, width, height]| {
            f64::from(width) * f64::from(height)
        });
        let share = area / (f64::from(self.size.0) * f64::from(self.size.1));
        (
            [
                keyed - start,
                framed - keyed,
                diffed - framed,
                prepared - diffed,
                drawn - prepared,
            ],
            share,
        )
    }

    /// Damage frames, then the stand-in image against a full redraw of
    /// the same scene.
    fn check(&mut self) {
        for _ in 0..CHECK_STEPS {
            self.step_damaged();
            let presented = read(&self.gpu, &self.presented);
            let scene = self.scene.clone();
            self.prepare(&scene);
            self.draw(&scene, false);
            let full = self.full.read(&self.gpu).expect("read back");
            let worst = presented
                .iter()
                .zip(&full)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or_default();
            let wrong = presented
                .iter()
                .zip(&full)
                .filter(|(a, b)| a.abs_diff(**b) > TOLERANCE)
                .count();
            assert!(
                worst <= TOLERANCE,
                "{:?} step {}: damage frame differs from a full redraw by up to {worst} in {wrong} channels",
                self.case,
                self.step
            );
        }
    }
}

fn label(size: (u32, u32)) -> &'static str {
    if size == UHD { "4k" } else { "1080p" }
}

fn full(bencher: Bencher, case: &str, size: (u32, u32)) {
    let mut typing = Typing::new(Case::parse(case), size);
    let mut parts = Parts::new(&["key", "frame", "prepare", "draw"]);
    bencher.bench_local(|| parts.rows.push(typing.step_full()));
    let info = typing.gpu.adapter_info();
    let sum = parts.report(&format!("full {case} {} on {}", label(size), info.name));
    let backend = if info.device_type == wgpu::DeviceType::Cpu {
        Backend::Software
    } else {
        Backend::Hardware
    };
    if budgets_on()
        && let Some(budget) = budget(backend, size)
        && sum > budget
        && let Ok(mut misses) = MISSES.lock()
    {
        misses.push(format!(
            "full {case} {} on {}: {} µs, budget {} µs",
            label(size),
            info.name,
            sum.as_micros(),
            budget.as_micros()
        ));
    }
    eprintln!(
        "  top line {}, glyphs {}",
        typing.editor.focused_view().top(),
        typing.renderer.glyphs()
    );
}

fn damaged(bencher: Bencher, case: &str, size: (u32, u32)) {
    let mut typing = Typing::new(Case::parse(case), size);
    typing.check();
    let mut parts = Parts::new(&["key", "frame", "diff", "prepare", "draw+copy"]);
    bencher.bench_local(|| {
        let (row, share) = typing.step_damaged();
        parts.rows.push(row);
        parts.damaged += share;
    });
    let _ = parts.report(&format!(
        "damage {case} {} on {}",
        label(size),
        typing.gpu.adapter_info().name
    ));
    eprintln!(
        "  top line {}, glyphs {}",
        typing.editor.focused_view().top(),
        typing.renderer.glyphs()
    );
}

#[divan::bench(args = CASES, sample_count = 50)]
fn full_1080p(bencher: Bencher, case: &str) {
    full(bencher, case, HD);
}

#[divan::bench(args = CASES, sample_count = 50)]
fn full_4k(bencher: Bencher, case: &str) {
    full(bencher, case, UHD);
}

#[divan::bench(args = CASES, sample_count = 50)]
fn damage_1080p(bencher: Bencher, case: &str) {
    damaged(bencher, case, HD);
}

#[divan::bench(args = CASES, sample_count = 50)]
fn damage_4k(bencher: Bencher, case: &str) {
    damaged(bencher, case, UHD);
}

/// Hashing every quad and line of a 4K scene after one key and the
/// union of what changed.
#[divan::bench(args = CASES)]
fn diff_4k(bencher: Bencher, case: &str) {
    let mut typing = Typing::new(Case::parse(case), UHD);
    let line_height = typing.line_height();
    let previous = typing.previous.clone();
    typing.key();
    let scene = typing.frame();
    let mut next = Vec::new();
    bencher.bench_local(|| {
        items(&scene, &typing.text, line_height, &mut next);
        black_box(damage(&previous, &next))
    });
    eprintln!("diff {case} 4k: {} items", next.len());
}

/// Hit tests over a 4K frame of two side-by-side panes, one point in
/// each pane's text, gutter, scrollbar and status line and the tab bar,
/// per iteration.
#[divan::bench]
#[allow(clippy::cast_precision_loss)]
fn hit_4k(bencher: Bencher) {
    let mut text = TextSystem::bundled_only(TextSettings {
        family: FAMILY.to_owned(),
        font_size: FONT_SIZE,
        line_height: LINE_HEIGHT,
        tab_width: TAB_WIDTH,
        ligatures: true,
    });
    let (mut editor, mut compositor) = editor_and_compositor();
    editor.split_view(Axis::Vertical).expect("a split");
    let input = FrameInput {
        size: (UHD.0 as f32, UHD.1 as f32),
        cursor_visible: true,
    };
    for PaneViewport {
        view,
        rows,
        columns,
    } in compositor.viewports(&editor, &text, input)
    {
        editor
            .set_view_size(view, rows, columns)
            .expect("view size");
    }
    compositor.frame(&editor, &mut text, input);
    let (width, height) = input.size;
    let half = width / 2.0;
    let points: Vec<(f32, f32)> = [0.0, half]
        .into_iter()
        .flat_map(|left| {
            [
                (left + 400.0, 900.0),
                (left + 1500.0, 30.0),
                (left + 5.0, 600.0),
                (left + half - 5.0, 1000.0),
                (left + 300.0, height - 40.0),
            ]
        })
        .chain([(200.0, 5.0)])
        .collect();
    bencher.bench_local(|| {
        for &point in &points {
            black_box(compositor.hit(&editor, &text, point));
        }
    });
}

/// The whole-texture copy of the damage path alone, no pass.
#[divan::bench(sample_count = 50)]
fn copy_4k(bencher: Bencher) {
    let typing = Typing::new(Case::TypeChar, UHD);
    bencher.bench_local(|| typing.draw_damaged(None));
}

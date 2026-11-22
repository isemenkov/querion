#![allow(clippy::expect_used)]

mod research;

use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::hint::black_box;
use std::ops;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use divan::Bencher;
use glyph_config::keymap::defaults;
use glyph_config::{Key, KeyCode, KeymapFile, Languages, Modifiers};
use glyph_core::search::{Query, find_all};
use glyph_core::{ChangeSet, Edit, Range, Rope, Selection};
use glyph_editor::{
    Axis, DockSide, Editor, HIT_CAP, Invocation, KeyPress, Keymap, Mode, Request, ViewId,
};
use glyph_render::{
    Base, Gpu, Image, ImageDraw, Layer, OffscreenTarget, Quad, Rect, Renderer, Rgba, Scene, Shape,
    TextRun, TextSettings, TextSystem, Viewport,
};
use glyph_syntax::{Grammar, Syntax, changed_bytes, highlights, input_edits, parse};
use glyph_ui::{
    Component, Compositor, Frame, FrameInput, Hit, Lines, Minibuffer, Panes, Picker, Shaped, Size,
    TabBar, Theme, Viewport as PaneViewport,
};
use research::text_prepare::{
    Changes, KeptModel, Lines as ModelLines, TextModel, Trim, Way, changes, layer_keys,
};
use research::{Chunked, Pending, map_now, map_window, shift_spans};
use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, COPY_BYTES_PER_ROW_ALIGNMENT, CommandEncoderDescriptor,
    Extent3d, LoadOp, MapMode, Operations, Origin3d, PollType, RenderPassColorAttachment,
    RenderPassDescriptor, StoreOp, TexelCopyBufferInfo, TexelCopyBufferLayout,
    TexelCopyTextureInfo, Texture, TextureAspect, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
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
const TEXT_CASES: [&str; 7] = [
    "type_char",
    "move_cursor",
    "blink",
    "scroll_line",
    "wheel",
    "two_panes",
    "picker",
];
const WHEEL_LINES: isize = 3;
const SECOND_TOP: usize = 2_000;
const CHECK_STEPS: usize = 6;
const TOLERANCE: u8 = 2;
const GPU_ENV: &str = "GLYPH_BENCH_GPU";
const BUDGET_ENV: &str = "GLYPH_BENCH_BUDGET";
const RESOLVE_ENV: &str = "GLYPH_BENCH_RESOLVE";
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
    let misses = MISSES.lock().map_or_default(|m| m.clone());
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
    /// Nothing but the cursor's visibility changes.
    Blink,
    /// Three lines down per step, as a wheel notch.
    Wheel,
    /// A char typed in one of two side-by-side panes, the other showing
    /// another part of the document.
    TwoPanes,
    /// A char typed into the command palette's query over the pane.
    Picker,
}

impl Case {
    fn parse(name: &str) -> Self {
        match name {
            "type_char" => Self::TypeChar,
            "move_cursor" => Self::MoveCursor,
            "scroll_line" => Self::ScrollLine,
            "blink" => Self::Blink,
            "wheel" => Self::Wheel,
            "two_panes" => Self::TwoPanes,
            "picker" => Self::Picker,
            _ => panic!("unknown case {name}"),
        }
    }

    /// Typing alternates a char and backspace, a cursor move `l` and `h`,
    /// so the line and the cursor stay put; a scroll is `j` on the bottom
    /// row each time.
    fn press(self, step: usize) -> KeyPress {
        let (code, text) = match (self, step % 2) {
            (Self::TypeChar | Self::TwoPanes | Self::Picker, 0) => (KeyCode::Char('x'), Some("x")),
            (Self::TypeChar | Self::TwoPanes | Self::Picker, _) => (KeyCode::Backspace, None),
            (Self::MoveCursor, 0) => (KeyCode::Char('l'), Some("l")),
            (Self::MoveCursor, _) => (KeyCode::Char('h'), Some("h")),
            (Self::ScrollLine | Self::Blink | Self::Wheel, _) => (KeyCode::Char('j'), Some("j")),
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
    search_with(editor, pattern, |text, pattern| {
        let query = Query::new(pattern).expect("a pattern");
        let all = find_all(text.slice(..), &query, usize::MAX, HIT_CAP);
        (all.ranges, all.capped)
    });
}

/// Searches for `pattern` and takes `hits` of the text, and whether they
/// are capped, as its answer, then leaves the cursor where it was.
fn search_with(
    editor: &mut Editor,
    pattern: &str,
    hits: impl Fn(&Rope, &str) -> (Vec<Range>, bool),
) {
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
            let (ranges, capped) = hits(&text, &pattern);
            editor.search_result(document, version, generation, ranges, capped);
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
        for (side, quads) in [
            (3u8, &layer.base.quads),
            (0, &layer.under),
            (2, &layer.over),
        ] {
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
                under.push(Quad::new(damage, scene.background));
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
                base: Base {
                    color: layer.base.color,
                    quads: layer.base.quads.iter().filter(reaches).copied().collect(),
                },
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
    resolve: bool,
    probe: Buffer,
    cursor_visible: bool,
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
        let (mut editor, mut compositor) = editor_and_compositor();
        match case {
            Case::TwoPanes => {
                let first = editor.focused();
                let second = editor.split_view(Axis::Vertical).expect("a split");
                let other = if editor.focused() == second {
                    first
                } else {
                    second
                };
                editor.scroll_view_to(other, SECOND_TOP).expect("scrolled");
            }
            Case::Picker => compositor.push(Box::new(Picker::new())),
            _ => {}
        }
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
        let probe = gpu.device().create_buffer(&BufferDescriptor {
            label: Some("resolve probe"),
            size: u64::from(COPY_BYTES_PER_ROW_ALIGNMENT),
            usage: BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
            resolve: env::var(RESOLVE_ENV).is_ok_and(|value| value == "1"),
            probe,
            cursor_visible: true,
        };
        typing.place_cursor();
        if case == Case::Picker {
            typing
                .editor
                .run("command_palette", Invocation::new(Instant::now()))
                .expect("the command palette");
            let _ = typing.editor.take_requests();
        }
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
            Case::TypeChar
            | Case::MoveCursor
            | Case::Blink
            | Case::Wheel
            | Case::TwoPanes
            | Case::Picker => {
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
        if matches!(self.case, Case::TypeChar | Case::TwoPanes) {
            self.editor.set_mode(Mode::Insert);
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn frame(&mut self) -> Scene {
        let input = FrameInput {
            size: (self.size.0 as f32, self.size.1 as f32),
            cursor_visible: self.cursor_visible,
        };
        for PaneViewport {
            view,
            rows,
            columns,
            width,
        } in self.compositor.viewports(&self.editor, &self.text, input)
        {
            self.editor
                .set_view_size(view, rows, columns)
                .expect("view size");
            self.editor.set_view_width(view, width).expect("view width");
        }
        self.compositor.frame(&self.editor, &mut self.text, input)
    }

    fn key(&mut self) {
        let press = self.case.press(self.step);
        self.step += 1;
        match self.case {
            Case::Blink => self.cursor_visible = !self.cursor_visible,
            Case::Wheel => {
                let view = self.editor.focused();
                self.editor
                    .scroll_view(view, WHEEL_LINES)
                    .expect("scrolled");
            }
            _ => {
                self.editor
                    .key(&press, Instant::now())
                    .expect("key handled");
                if self.case == Case::Picker {
                    let _ = self.editor.take_requests();
                }
            }
        }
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
        if self.resolve && !retained {
            self.copy_one_pixel();
        }
        self.gpu
            .device()
            .poll(PollType::wait_indefinitely())
            .expect("poll");
    }

    /// Copies one pixel out of the target, which makes RADV resolve its
    /// fast clear as presenting the frame does.
    fn copy_one_pixel(&self) {
        let mut encoder = self
            .gpu
            .device()
            .create_command_encoder(&CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            TexelCopyTextureInfo {
                texture: self.full.texture(),
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            TexelCopyBufferInfo {
                buffer: &self.probe,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(COPY_BYTES_PER_ROW_ALIGNMENT),
                    rows_per_image: Some(1),
                },
            },
            Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        self.gpu.queue().submit([encoder.finish()]);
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
        width,
    } in compositor.viewports(&editor, &text, input)
    {
        editor
            .set_view_size(view, rows, columns)
            .expect("view size");
        editor.set_view_width(view, width).expect("view width");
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

const HIT_COUNTS: [usize; 4] = [0, 1_000, 10_000, 100_000];
const HIGHLIGHT_LINES: usize = 200;
const WINDOW_LINES: usize = 60;

/// `n` two-char hits spread evenly over `len` chars.
fn spread_hits(len: usize, n: usize) -> Vec<Range> {
    let step = len / n.max(1);
    (0..n).map(|i| Range::new(i * step, i * step + 2)).collect()
}

/// Medians of rows of timings, one column per label, on one line.
fn report_medians(name: &str, labels: &[&str], rows: &[Vec<Duration>]) {
    let mut line = format!("{name}:");
    for (column, label) in labels.iter().enumerate() {
        let mut times: Vec<Duration> = rows.iter().map(|row| row[column]).collect();
        times.sort_unstable();
        let median = times.get(times.len() / 2).copied().unwrap_or_default();
        let _ = write!(line, " {label} {:.1} µs,", median.as_secs_f64() * 1e6);
    }
    eprintln!("{line} ({} iterations)", rows.len());
}

/// The typing bench's editor without a GPU: a 4K frame laid out by the
/// binary's components, the cursor in insert mode on the middle row.
#[derive(Debug)]
struct Session {
    editor: Editor,
    compositor: Compositor,
    text: TextSystem,
    step: usize,
}

impl Session {
    fn new(hits: Option<usize>, path: Option<&str>) -> Self {
        let mut editor = Editor::with_builtin_commands();
        let keymap = Keymap::resolve(&defaults(), &KeymapFile::default(), editor.registry())
            .expect("the default keymap");
        editor.set_keymap(keymap);
        editor.set_languages(Languages::builtin());
        let empty = editor.focused_view().document();
        let document = editor.open_document(Rope::from_str(&document()), path.map(PathBuf::from));
        editor.open_view(document).expect("a view");
        editor.close_document(empty).expect("closed scratch");
        let mut session = Self {
            editor,
            compositor: Compositor::new(Theme::default()),
            text: TextSystem::bundled_only(TextSettings {
                family: FAMILY.to_owned(),
                font_size: FONT_SIZE,
                line_height: LINE_HEIGHT,
                tab_width: TAB_WIDTH,
                ligatures: true,
            }),
            step: 0,
        };
        session.answer();
        if let Some(n) = hits {
            search_with(&mut session.editor, "fn ", |text, _| {
                (spread_hits(text.len_chars(), n), false)
            });
        }
        session.compositor.push(Box::new(TabBar::new()));
        session.compositor.push(Box::new(Panes::new()));
        session.compositor.push(Box::new(Minibuffer::new()));
        session.frame();
        let view = session.editor.focused();
        let rows = session.editor.focused_view().height();
        let text = session.editor.focused_document().text().clone();
        let line = (rows / 2..rows)
            .find(|&line| text.line(line).len_chars() > 30)
            .expect("a long line in the middle");
        session
            .editor
            .set_selection(view, Selection::point(text.line_to_char(line) + 10))
            .expect("selection");
        session.editor.set_mode(Mode::Insert);
        session
    }

    #[allow(clippy::cast_precision_loss)]
    fn frame(&mut self) -> Scene {
        let input = FrameInput {
            size: (UHD.0 as f32, UHD.1 as f32),
            cursor_visible: true,
        };
        for PaneViewport {
            view,
            rows,
            columns,
            width,
        } in self.compositor.viewports(&self.editor, &self.text, input)
        {
            self.editor
                .set_view_size(view, rows, columns)
                .expect("view size");
            self.editor.set_view_width(view, width).expect("view width");
        }
        self.compositor.frame(&self.editor, &mut self.text, input)
    }

    fn key(&mut self) {
        let press = Case::TypeChar.press(self.step);
        self.step += 1;
        self.editor
            .key(&press, Instant::now())
            .expect("key handled");
    }

    /// Answers the parses asked for as the worker would, on a thread of
    /// their own, dropping every other request; the time the parses
    /// took. The trees given back are freed on a thread too, as the app
    /// does: parsing and freeing on the bench's thread would leave its
    /// allocator to tidy up in the next frame, which the app never sees.
    fn answer(&mut self) -> Duration {
        let mut worker = Duration::ZERO;
        for request in self.editor.take_requests() {
            if let Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } = request
            {
                let (tree, changed, took) = thread::spawn(move || {
                    let start = Instant::now();
                    let tree = parse(grammar, &text, old.as_ref()).expect("a tree");
                    let changed = old.as_ref().map(|old| changed_bytes(old, &tree));
                    (tree, changed, start.elapsed())
                })
                .join()
                .expect("the parse thread");
                worker += took;
                let freed = match self.editor.parse_result(document, version, tree, changed) {
                    Ok(replaced) => replaced,
                    Err(tree) => Some(tree),
                };
                thread::spawn(move || drop(freed));
            }
        }
        worker
    }

    /// The highlight lines a 200-line view at the cursor asks for.
    fn highlight_lines(&self) -> ops::Range<usize> {
        let view = self.editor.focused_view();
        let text = self.editor.focused_document().text();
        let line = text.char_to_line(view.selection().primary().head);
        let top = line.saturating_sub(HIGHLIGHT_LINES / 2);
        top..top + HIGHLIGHT_LINES
    }
}

/// R1: one typed char, then the frame, with `hits` search hits spread
/// over the 100 000 lines; the frame maps the shown ones.
#[divan::bench(args = HIT_COUNTS, sample_count = 50)]
fn hits_type_char(bencher: Bencher, hits: usize) {
    let mut session = Session::new(Some(hits), None);
    let mut rows = Vec::new();
    bencher.bench_local(|| {
        let start = Instant::now();
        session.key();
        let keyed = Instant::now();
        drop(session.editor.take_requests());
        let drained = Instant::now();
        black_box(session.frame());
        rows.push(vec![keyed - start, drained.elapsed()]);
    });
    report_medians(&format!("hits_type_char {hits}"), &["key", "frame"], &rows);
}

/// R1: the worker's find-all on the 100 000 lines, how long mapped hits
/// stay provisional after a key; `e` stops at `HIT_CAP`.
#[divan::bench(args = ["fn ", "e"], sample_count = 20)]
fn hits_worker_find_all(bencher: Bencher, pattern: &str) {
    let rope = Rope::from_str(&document());
    let query = Query::new(pattern).expect("a pattern");
    let found = find_all(rope.slice(..), &query, usize::MAX, HIT_CAP);
    eprintln!(
        "find_all {pattern:?}: {} hits, capped {}",
        found.ranges.len(),
        found.capped
    );
    bencher.bench(|| find_all(black_box(rope.slice(..)), &query, usize::MAX, HIT_CAP));
}

/// The document, its `hits` spread hits and one char typed where the
/// typing bench types (line 25) or in the middle.
fn remap_input(hits: usize, middle: bool) -> (Rope, Vec<Range>, ChangeSet, ops::Range<usize>) {
    let rope = Rope::from_str(&document());
    let line = if middle { rope.len_lines() / 2 } else { 25 };
    let at = rope.line_to_char(line) + 10;
    let changes =
        ChangeSet::from_edits(rope.len_chars(), [Edit::insert(at, "x")]).expect("an edit");
    let window = rope.line_to_char(line.saturating_sub(WINDOW_LINES / 2))
        ..rope.line_to_char(line + WINDOW_LINES / 2);
    let ranges = spread_hits(rope.len_chars(), hits);
    (rope, ranges, changes, window)
}

fn in_window(hits: &[Range], window: &ops::Range<usize>) -> Vec<Range> {
    research::overlapping(hits, window.clone()).to_vec()
}

/// R1 (a): every hit mapped, as the editor does now.
#[divan::bench(args = HIT_COUNTS)]
fn remap_a_now(bencher: Bencher, hits: usize) {
    let (_, ranges, changes, _) = remap_input(hits, false);
    bencher.bench(|| map_now(black_box(&ranges), &changes));
}

/// R1 (b): hits in 1024-hit chunks, those before the edit shared, those
/// after it shifted; typed at line 25 and in the middle.
#[divan::bench(args = HIT_COUNTS)]
fn remap_b_chunked(bencher: Bencher, hits: usize) {
    remap_chunked(bencher, hits, false);
}

#[divan::bench(args = HIT_COUNTS)]
fn remap_b_chunked_middle(bencher: Bencher, hits: usize) {
    remap_chunked(bencher, hits, true);
}

fn remap_chunked(bencher: Bencher, hits: usize, middle: bool) {
    let (_, ranges, changes, _) = remap_input(hits, middle);
    let chunked = Chunked::new(&ranges);
    assert_eq!(chunked.map(&changes).ranges(), map_now(&ranges, &changes));
    bencher.bench(|| black_box(&chunked).map(&changes));
}

/// R1 (c): only the hits of a 60-line window around the edit mapped.
#[divan::bench(args = HIT_COUNTS)]
fn remap_c_window(bencher: Bencher, hits: usize) {
    let (_, ranges, changes, window) = remap_input(hits, false);
    let all = map_now(&ranges, &changes);
    let mapped_window = changes.map_pos(window.start, glyph_core::Assoc::Before)
        ..changes.map_pos(window.end, glyph_core::Assoc::After);
    assert_eq!(
        in_window(
            &map_window(&ranges, window.clone(), &changes),
            &mapped_window
        ),
        in_window(&all, &mapped_window)
    );
    bencher.bench(|| map_window(black_box(&ranges), window.clone(), &changes));
}

/// R1 (d): the edit kept with the hits, the key's whole cost.
#[divan::bench(args = HIT_COUNTS)]
fn remap_d_pending_edit(bencher: Bencher, hits: usize) {
    let (_, ranges, changes, _) = remap_input(hits, false);
    let pending = Pending::new(&ranges);
    bencher
        .with_inputs(|| pending.clone())
        .bench_local_refs(|pending| pending.push(&changes));
}

/// R1 (d): a frame's read of the window's hits through 1 and 8 kept
/// edits, each one char typed after the last.
#[divan::bench(args = HIT_COUNTS, consts = [1, 8])]
fn remap_d_pending_read<const EDITS: usize>(bencher: Bencher, hits: usize) {
    let (rope, ranges, _, window) = remap_input(hits, false);
    let mut pending = Pending::new(&ranges);
    let mut now = ranges.clone();
    for k in 0..EDITS {
        let len = rope.len_chars() + k;
        let changes = ChangeSet::from_edits(len, [Edit::insert(window.start + 400 + k, "x")])
            .expect("an edit");
        pending.push(&changes);
        now = map_now(&now, &changes);
    }
    let shown = window.start..window.end + EDITS;
    assert_eq!(pending.overlapping(shown.clone()), in_window(&now, &shown));
    bencher.bench(|| black_box(&pending).overlapping(shown.clone()));
}

/// R3 (a): one typed char in a Rust document, the 200 lines' highlights
/// the next frame asks for, the worker's reparse and the highlights
/// again with the new tree.
#[divan::bench(sample_count = 30)]
fn highlight_type_char(bencher: Bencher) {
    let mut session = Session::new(None, Some("bench.rs"));
    let view = session.editor.focused();
    assert!(
        session
            .editor
            .focused_document()
            .syntax()
            .and_then(Syntax::tree)
            .is_some(),
        "the Rust document has a tree"
    );
    let lines = session.highlight_lines();
    black_box(session.editor.highlights(view, lines.clone()));
    let mut rows = Vec::new();
    bencher.bench_local(|| {
        let start = Instant::now();
        session.key();
        let keyed = Instant::now();
        black_box(session.editor.highlights(view, lines.clone()));
        let highlighted = Instant::now();
        let reparse = session.answer();
        let answered = Instant::now();
        black_box(session.editor.highlights(view, lines.clone()));
        let again = Instant::now();
        rows.push(vec![
            keyed - start,
            highlighted - keyed,
            reparse,
            again - answered,
        ]);
    });
    report_medians(
        "highlight_type_char",
        &[
            "key",
            "highlight",
            "reparse (worker)",
            "highlight after parse",
        ],
        &rows,
    );
}

/// The typing document as Rust with its tree, one char typed at the
/// middle of 200 lines, the text after it and the tree edited for it.
struct Respan {
    rope: Rope,
    syntax: Syntax,
    changes: ChangeSet,
    after: Rope,
    edited: Syntax,
    lines: ops::Range<usize>,
    line: usize,
}

fn respan_input() -> Respan {
    let rope = Rope::from_str(&document());
    let mut syntax = Syntax::new(Grammar::Rust);
    syntax.set_tree(parse(Grammar::Rust, &rope, None).expect("a tree"));
    let line = (HIGHLIGHT_LINES..rope.len_lines())
        .find(|&line| rope.line(line).len_chars() > 30)
        .expect("a long line");
    let at = rope.line_to_char(line) + 10;
    let changes =
        ChangeSet::from_edits(rope.len_chars(), [Edit::insert(at, "x")]).expect("an edit");
    let mut after = rope.clone();
    changes.apply(&mut after).expect("applies");
    let mut edited = syntax.clone();
    edited.edit(&input_edits(&changes, &rope));
    let top = line - HIGHLIGHT_LINES / 2;
    Respan {
        rope,
        syntax,
        changes,
        after,
        edited,
        lines: top..top + HIGHLIGHT_LINES,
        line,
    }
}

fn line_bytes(rope: &Rope, lines: ops::Range<usize>) -> ops::Range<usize> {
    rope.line_to_byte(lines.start)..rope.line_to_byte(lines.end)
}

/// R3 (a) alone: the 200 lines queried with the edited tree.
#[divan::bench]
fn respan_a_all_lines(bencher: Bencher) {
    let input = respan_input();
    let bytes = line_bytes(&input.after, input.lines);
    bencher.bench(|| highlights(&input.edited, &input.after, black_box(bytes.clone())));
}

/// R3 (b): only the edited line queried; the other lines keep their
/// spans, held per line relative to its start.
#[divan::bench]
fn respan_b_edited_line(bencher: Bencher) {
    let input = respan_input();
    let bytes = line_bytes(&input.after, input.line..input.line + 1);
    bencher.bench(|| highlights(&input.edited, &input.after, black_box(bytes.clone())));
}

/// R3 (b) after the reparse: the ranges whose syntax changed, which
/// (b) would query again inside the 200 lines.
#[divan::bench(sample_count = 20, sample_size = 1)]
fn respan_b_changed_ranges(bencher: Bencher) {
    let input = respan_input();
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&Grammar::Rust.language())
        .expect("the Rust grammar");
    let mut old = parser.parse(input.rope.to_string(), None).expect("a tree");
    for edit in input_edits(&input.changes, &input.rope) {
        old.edit(&edit);
    }
    let new = parser
        .parse(input.after.to_string(), Some(&old))
        .expect("a tree");
    let ranges: Vec<_> = old.changed_ranges(&new).collect();
    let bytes: usize = ranges.iter().map(|r| r.end_byte - r.start_byte).sum();
    eprintln!(
        "changed_ranges after one char: {} ranges, {bytes} bytes",
        ranges.len()
    );
    bencher.bench(|| old.changed_ranges(black_box(&new)).count());
}

/// R3 (c): the shown spans moved through the edit while the worker
/// queries; the key's whole highlight cost.
#[divan::bench]
fn respan_c_shift(bencher: Bencher) {
    let input = respan_input();
    let spans = highlights(
        &input.syntax,
        &input.rope,
        line_bytes(&input.rope, input.lines),
    );
    let at = input
        .rope
        .char_to_byte(input.rope.line_to_char(input.line) + 10);
    eprintln!("respan_c_shift: {} spans on 200 lines", spans.len());
    bencher.bench(|| shift_spans(black_box(&spans), at, 1));
}

/// One component's `lines` and `render` timed for the frame split.
#[derive(Debug)]
struct Timed {
    inner: Box<dyn Component>,
    times: Rc<Cell<(Duration, Duration)>>,
}

impl Component for Timed {
    fn size(&self, editor: &Editor, frame: &Frame<'_>) -> Size {
        self.inner.size(editor, frame)
    }

    fn viewports(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        out: &mut Vec<PaneViewport>,
    ) {
        self.inner.viewports(editor, area, frame, out);
    }

    fn picker_rows(&self, area: Rect, frame: &Frame<'_>) -> Option<(usize, Option<usize>)> {
        self.inner.picker_rows(area, frame)
    }

    fn popup_size(&self, area: Rect, frame: &Frame<'_>) -> Option<(usize, usize)> {
        self.inner.popup_size(area, frame)
    }

    fn place(&self, editor: &Editor, text: &TextSystem, view: ViewId, pos: usize) -> Option<Rect> {
        self.inner.place(editor, text, view, pos)
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let start = Instant::now();
        self.inner.lines(editor, area, frame, lines);
        let (_, render) = self.times.get();
        self.times.set((start.elapsed(), render));
    }

    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let start = Instant::now();
        self.inner.render(editor, area, frame, shaped, layer);
        let (lines, _) = self.times.get();
        self.times.set((lines, start.elapsed()));
    }

    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        self.inner.caret(editor, area, frame, shaped)
    }

    fn hit(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        self.inner.hit(editor, area, frame, text, point)
    }

    fn text_at(
        &self,
        editor: &Editor,
        text: &TextSystem,
        view: ViewId,
        point: (f32, f32),
    ) -> Option<usize> {
        self.inner.text_at(editor, text, view, point)
    }

    fn text_area(&self, view: ViewId) -> Option<Rect> {
        self.inner.text_area(view)
    }

    fn dock_size(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
    ) -> Option<(DockSide, usize, usize)> {
        self.inner.dock_size(editor, area, frame)
    }

    fn dock_cells(
        &self,
        side: DockSide,
        area: Rect,
        frame: &Frame<'_>,
        point: (f32, f32),
    ) -> Option<u16> {
        self.inner.dock_cells(side, area, frame, point)
    }

    fn scrollbar_top(&self, view: ViewId, y: f32, grab: f32) -> Option<usize> {
        self.inner.scrollbar_top(view, y, grab)
    }
}

/// `scene` with every layer but `keep` emptied.
fn only_layer(scene: &Scene, keep: usize) -> Scene {
    Scene {
        background: scene.background,
        layers: scene
            .layers
            .iter()
            .enumerate()
            .map(|(n, layer)| {
                if n == keep {
                    layer.clone()
                } else {
                    Layer::default()
                }
            })
            .collect(),
    }
}

/// R4: the full-redraw 4K frame split: each component's lines and
/// render, the rest of the frame (layout, places, shaping), `prepare`
/// of each component's layer alone, then the whole `prepare` and draw.
#[divan::bench(args = CASES, sample_count = 50)]
fn split_4k(bencher: Bencher, case: &str) {
    let mut typing = Typing::new(Case::parse(case), UHD);
    let names = ["tab bar", "panes", "minibuffer"];
    let clocks: Vec<Rc<Cell<(Duration, Duration)>>> = names.iter().map(|_| Rc::default()).collect();
    let mut compositor = Compositor::new(Theme::default());
    let inner: [Box<dyn Component>; 3] = [
        Box::new(TabBar::new()),
        Box::new(Panes::new()),
        Box::new(Minibuffer::new()),
    ];
    for (component, clock) in inner.into_iter().zip(&clocks) {
        compositor.push(Box::new(Timed {
            inner: component,
            times: Rc::clone(clock),
        }));
    }
    typing.compositor = compositor;
    let scene = typing.frame();
    typing.prepare(&scene);
    typing.draw(&scene, false);
    let mut labels: Vec<String> = vec!["key".into(), "frame".into()];
    for name in names {
        labels.push(format!("{name} lines"));
        labels.push(format!("{name} render"));
    }
    labels.push("layout+shape".into());
    for name in names {
        labels.push(format!("prepare {name} layer"));
    }
    labels.push("prepare".into());
    labels.push("draw".into());
    let mut rows = Vec::new();
    bencher.bench_local(|| {
        let start = Instant::now();
        typing.key();
        let keyed = Instant::now();
        let scene = typing.frame();
        let framed = Instant::now();
        let mut row = vec![keyed - start, framed - keyed];
        let mut parts = Duration::ZERO;
        for clock in &clocks {
            let (lines, render) = clock.get();
            parts += lines + render;
            row.extend([lines, render]);
        }
        row.push((framed - keyed).saturating_sub(parts));
        for n in 0..scene.layers.len().min(names.len()) {
            let alone = only_layer(&scene, n);
            let at = Instant::now();
            typing.prepare(&alone);
            row.push(at.elapsed());
        }
        let at = Instant::now();
        typing.prepare(&scene);
        row.push(at.elapsed());
        let at = Instant::now();
        typing.draw(&scene, false);
        typing.renderer.trim();
        row.push(at.elapsed());
        rows.push(row);
    });
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    report_medians(
        &format!("split {case} 4k on {}", typing.gpu.adapter_info().name),
        &labels,
        &rows,
    );
    for (n, layer) in typing.scene.layers.iter().enumerate() {
        eprintln!(
            "  layer {n}: {} quads in the base, {} under, {} over, {} text runs, {} lines",
            layer.base.quads.len(),
            layer.under.len(),
            layer.over.len(),
            layer.text.len(),
            layer.text.iter().map(|run| run.lines.len()).sum::<usize>()
        );
    }
}

/// Change 105: one renderer, a 4K target and a scene of at most one
/// item, its `prepare` timed apart from the draw that follows it.
#[derive(Debug)]
struct Alone {
    gpu: Gpu,
    text: TextSystem,
    renderer: Renderer,
    target: OffscreenTarget,
    scene: Scene,
}

impl Alone {
    fn new(kind: &str) -> Self {
        let hardware = env::var(GPU_ENV).is_ok_and(|value| value == "hardware");
        let gpu = Gpu::headless(!hardware).expect("a headless GPU adapter");
        let mut text = TextSystem::bundled_only(TextSettings {
            family: FAMILY.to_owned(),
            font_size: FONT_SIZE,
            line_height: LINE_HEIGHT,
            tab_width: TAB_WIDTH,
            ligatures: true,
        });
        let mut renderer = Renderer::new(&gpu, FORMAT);
        let target = OffscreenTarget::new(&gpu, UHD, FORMAT);
        let mut layer = Layer::default();
        let rect = Rect::new(10.0, 10.0, 64.0, 64.0);
        let color = Rgba::rgb(200, 100, 50);
        let mut layers = 1;
        match kind {
            "nothing" => layers = 0,
            "empty" => {}
            "three_empty" => layers = 3,
            "quad" => layer.under.push(Quad::new(rect, color)),
            "image" => {
                let image = Image::new(64, 64, vec![255; 64 * 64 * 4]).expect("an image");
                let image = renderer.add_image(&gpu, &image);
                layer.images.push(ImageDraw { image, rect });
            }
            "shape" => layer.shapes.push(Shape::Circle {
                center: (40.0, 40.0),
                radius: 30.0,
                ring: None,
                color,
            }),
            "text" => {
                text.shape_visible([(0, "fn main() {}")]);
                layer.text.push(TextRun {
                    lines: 0..1,
                    origin: (10.0, 10.0),
                    clip: Rect::new(0.0, 0.0, 400.0, 40.0),
                    color,
                });
            }
            _ => {
                let lines: usize = kind
                    .strip_prefix("visible_")
                    .and_then(|n| n.parse().ok())
                    .unwrap_or_else(|| panic!("unknown scene {kind}"));
                let shown: Vec<String> =
                    (0..lines).map(|n| format!("let line_{n} = {n};")).collect();
                text.shape_visible(shown.iter().enumerate().map(|(n, s)| (n, s.as_str())));
            }
        }
        let scene = Scene {
            background: Rgba::rgb(0, 0, 0),
            layers: vec![layer; layers],
        };
        Self {
            gpu,
            text,
            renderer,
            target,
            scene,
        }
    }

    fn prepare(&mut self) -> Duration {
        let start = Instant::now();
        self.renderer
            .prepare(
                &self.gpu,
                &mut self.text,
                &self.scene,
                Viewport {
                    size: UHD,
                    scale: 1.0,
                },
            )
            .expect("prepare");
        start.elapsed()
    }

    fn draw(&mut self) {
        let renderer = &self.renderer;
        let mut result = Ok(());
        self.gpu
            .draw(self.target.view(), FORMAT, self.scene.background, |pass| {
                result = renderer.render(pass);
            });
        result.expect("render");
        self.gpu
            .device()
            .poll(PollType::wait_indefinitely())
            .expect("poll");
        self.renderer.trim();
    }
}

/// Change 105: `prepare` of a scene of at most one item at 4K, each
/// followed by an untimed draw; `visible_N` is one empty layer with N
/// lines shaped.
#[divan::bench(
    args = ["nothing", "empty", "three_empty", "quad", "image", "shape", "text", "visible_1", "visible_110", "visible_400"],
    sample_count = 100
)]
fn prepare_alone_4k(bencher: Bencher, kind: &str) {
    let mut alone = Alone::new(kind);
    alone.prepare();
    alone.draw();
    let mut rows = Vec::new();
    bencher.bench_local(|| {
        rows.push(vec![alone.prepare()]);
        alone.draw();
    });
    report_medians(
        &format!(
            "prepare alone {kind} 4k on {}",
            alone.gpu.adapter_info().name
        ),
        &["prepare"],
        &rows,
    );
}

/// `scene` with each layer cut to the parts `keep` leaves.
fn keep_parts(scene: &Scene, keep: impl Fn(&Layer) -> Layer) -> Scene {
    Scene {
        background: scene.background,
        layers: scene.layers.iter().map(keep).collect(),
    }
}

/// Change 105: the typing scene's `prepare` split by its sub-prepares:
/// the scene with every layer emptied, then with only its quads, images,
/// shapes or text, then whole; the text system holds the frame's lines.
#[divan::bench(args = CASES, sample_count = 50)]
fn prepare_split_4k(bencher: Bencher, case: &str) {
    let mut typing = Typing::new(Case::parse(case), UHD);
    let line_height = typing.line_height();
    let labels = [
        "empty",
        "quads",
        "images",
        "shapes",
        "text",
        "text one run per line",
        "whole",
    ];
    let mut rows = Vec::new();
    bencher.bench_local(|| {
        typing.key();
        let scene = typing.frame();
        let parts = [
            keep_parts(&scene, |_| Layer::default()),
            keep_parts(&scene, |layer| Layer {
                base: layer.base.clone(),
                under: layer.under.clone(),
                over: layer.over.clone(),
                ..Layer::default()
            }),
            keep_parts(&scene, |layer| Layer {
                images: layer.images.clone(),
                ..Layer::default()
            }),
            keep_parts(&scene, |layer| Layer {
                shapes: layer.shapes.clone(),
                ..Layer::default()
            }),
            keep_parts(&scene, |layer| Layer {
                text: layer.text.clone(),
                ..Layer::default()
            }),
            keep_parts(&scene, |layer| Layer {
                text: per_line(&layer.text, line_height),
                ..Layer::default()
            }),
            scene.clone(),
        ];
        let mut row = Vec::new();
        for part in &parts {
            let at = Instant::now();
            typing.prepare(part);
            row.push(at.elapsed());
        }
        typing.draw(&scene, false);
        typing.renderer.trim();
        rows.push(row);
        typing.scene = scene;
    });
    report_medians(
        &format!(
            "prepare split {case} 4k on {}",
            typing.gpu.adapter_info().name
        ),
        &labels,
        &rows,
    );
    let layers = &typing.scene.layers;
    eprintln!(
        "  {} layers, {} quads, {} images, {} shapes, {} text runs, {} shaped lines",
        layers.len(),
        layers
            .iter()
            .map(|l| l.base.quads.len() + l.under.len() + l.over.len())
            .sum::<usize>(),
        layers.iter().map(|l| l.images.len()).sum::<usize>(),
        layers.iter().map(|l| l.shapes.len()).sum::<usize>(),
        layers.iter().map(|l| l.text.len()).sum::<usize>(),
        typing.text.visible_len()
    );
}

/// Change 105: one `Queue::write_buffer` of `bytes` into a kept buffer,
/// the call each sub-prepare makes per frame, then an untimed submit.
#[divan::bench(args = [16, 4096, 65_536, 1_048_576], sample_count = 100)]
fn prepare_write_buffer(bencher: Bencher, bytes: usize) {
    let hardware = env::var(GPU_ENV).is_ok_and(|value| value == "hardware");
    let gpu = Gpu::headless(!hardware).expect("a headless GPU adapter");
    let buffer = gpu.device().create_buffer(&BufferDescriptor {
        label: Some("bench"),
        size: bytes as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let data = vec![7u8; bytes];
    let mut rows = Vec::new();
    bencher.bench_local(|| {
        let at = Instant::now();
        gpu.queue().write_buffer(&buffer, 0, &data);
        rows.push(vec![at.elapsed()]);
        gpu.queue().submit([]);
        gpu.device()
            .poll(PollType::wait_indefinitely())
            .expect("poll");
    });
    report_medians(
        &format!("write_buffer {bytes} B on {}", gpu.adapter_info().name),
        &["write"],
        &rows,
    );
}

/// `runs` split into one run per line, each drawn where it was.
#[allow(clippy::cast_precision_loss)]
fn per_line(runs: &[TextRun], line_height: f32) -> Vec<TextRun> {
    runs.iter()
        .flat_map(|run| {
            run.lines.clone().enumerate().map(move |(k, line)| TextRun {
                lines: line..line + 1,
                origin: (run.origin.0, run.origin.1 + k as f32 * line_height),
                ..run.clone()
            })
        })
        .collect()
}

/// Change 165: frames between which a skipping candidate forgets the
/// glyphs in use and prepares every renderer.
const TRIM_EVERY: u32 = 64;
/// Change 165: the same, short enough that the image check crosses it.
const CHECK_TRIM_EVERY: u32 = 4;
const TEXT_CHECK_STEPS: usize = 12;
const WAYS: [(Way, &str); 3] = [
    (Way::Now, "(a)"),
    (Way::SkipLayer, "(b)"),
    (Way::SkipGroup, "(c)"),
];

/// Change 165: the text candidates over one typing session's frames,
/// each with its own renderers and atlas, drawing text alone.
#[derive(Debug)]
struct TextBench {
    lines: ModelLines,
    models: Vec<TextModel>,
    kept: KeptModel,
    target: OffscreenTarget,
    previous: Vec<Vec<research::text_prepare::AreaKey>>,
    changes: Vec<Changes>,
    renderers: [usize; 3],
    skipped: [usize; 3],
    glyphs: [usize; 3],
    fresh: [usize; 3],
    shaped: usize,
    written: usize,
    frames: usize,
}

impl TextBench {
    fn new(typing: &Typing, trim_every: u32) -> Self {
        let models = WAYS
            .iter()
            .map(|&(way, _)| {
                let trim = if way == Way::Now {
                    Trim::EveryFrame
                } else {
                    Trim::Every(trim_every)
                };
                TextModel::new(&typing.gpu, FORMAT, way, trim)
            })
            .collect();
        Self {
            lines: ModelLines::new(&typing.text),
            models,
            kept: KeptModel::new(&typing.gpu),
            target: OffscreenTarget::new(&typing.gpu, typing.size, FORMAT),
            previous: Vec::new(),
            changes: Vec::new(),
            renderers: [0; 3],
            skipped: [0; 3],
            glyphs: [0; 3],
            fresh: [0; 3],
            shaped: 0,
            written: 0,
            frames: 0,
        }
    }

    /// Forgets the counts so far, keeping the last frame's areas.
    fn reset(&mut self) {
        self.changes.clear();
        self.renderers = [0; 3];
        self.skipped = [0; 3];
        self.glyphs = [0; 3];
        self.fresh = [0; 3];
        self.shaped = 0;
        self.written = 0;
        self.frames = 0;
    }

    fn draw(&self, gpu: &Gpu, model: usize, background: Rgba) {
        let model = &self.models[model];
        gpu.draw(self.target.view(), FORMAT, background, |pass| {
            model.render(pass);
        });
        gpu.device()
            .poll(PollType::wait_indefinitely())
            .expect("poll");
    }

    /// One frame through every candidate: per way its `prepare` and
    /// draw, then (d)'s `prepare`; with `images`, each way's image after
    /// its draw.
    fn step(
        &mut self,
        typing: &Typing,
        scene: &Scene,
        images: bool,
    ) -> (Vec<Duration>, Vec<Vec<u8>>) {
        let gpu = &typing.gpu;
        self.shaped += self.lines.sync(&typing.text);
        let layers: Vec<&[TextRun]> = scene.layers.iter().map(|l| l.text.as_slice()).collect();
        let keys = layer_keys(&layers, &self.lines, 1.0);
        self.changes.resize(keys.len(), Changes::default());
        for (n, next) in keys.iter().enumerate() {
            let counted = changes(self.previous.get(n).map_or(&[], Vec::as_slice), next);
            let total = &mut self.changes[n];
            total.equal += counted.equal;
            total.moved += counted.moved;
            total.changed += counted.changed;
        }
        self.previous = keys;
        let mut row = Vec::new();
        let mut shots = Vec::new();
        for n in 0..self.models.len() {
            let at = Instant::now();
            let prepared = self.models[n].prepare(gpu, &mut self.lines, &layers, typing.size, 1.0);
            row.push(at.elapsed());
            let at = Instant::now();
            self.draw(gpu, n, scene.background);
            row.push(at.elapsed());
            if images {
                shots.push(self.target.read(gpu).expect("read back"));
            }
            self.models[n].trim();
            self.renderers[n] += prepared.renderers;
            self.skipped[n] += prepared.skipped;
            self.glyphs[n] += prepared.glyphs;
            self.fresh[n] += prepared.fresh;
        }
        let at = Instant::now();
        self.kept
            .prepare(gpu, &mut self.lines, &layers, typing.size, 1.0);
        row.push(at.elapsed());
        gpu.queue().submit([]);
        self.written += self.kept.written;
        self.frames += 1;
        (row, shots)
    }

    /// Frames whose images from (b) and (c) must equal (a)'s.
    fn check(typing: &mut Typing) {
        let mut bench = Self::new(typing, CHECK_TRIM_EVERY);
        for _ in 0..TEXT_CHECK_STEPS {
            typing.key();
            let scene = typing.frame();
            let (_, shots) = bench.step(typing, &scene, true);
            for (n, shot) in shots.iter().enumerate().skip(1) {
                let worst = shot
                    .iter()
                    .zip(&shots[0])
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or_default();
                assert!(
                    worst <= TOLERANCE,
                    "{:?} step {}: {} differs from (a) by up to {worst}",
                    typing.case,
                    typing.step,
                    WAYS[n].1
                );
            }
            typing.scene = scene;
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn report(&self, name: &str, rows: &[Vec<Duration>]) {
        let mut labels = Vec::new();
        for (_, way) in WAYS {
            labels.push(format!("{way} prepare"));
            labels.push(format!("{way} draw"));
        }
        labels.push("(d) prepare".to_owned());
        labels.push("product text prepare".to_owned());
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        report_medians(name, &labels, rows);
        let frames = self.frames.max(1) as f64;
        let mean = |column: usize| {
            rows.iter()
                .map(|row| row[column].as_secs_f64())
                .sum::<f64>()
                * 1e6
                / rows.len().max(1) as f64
        };
        let mut line = String::from("  means:");
        for (n, label) in labels.iter().enumerate() {
            let _ = write!(line, " {label} {:.0} µs,", mean(n));
        }
        eprintln!("{line}");
        for (n, total) in self.changes.iter().enumerate() {
            eprintln!(
                "  layer {n} areas per frame: {:.1} equal, {:.1} moved, {:.1} changed",
                total.equal as f64 / frames,
                total.moved as f64 / frames,
                total.changed as f64 / frames
            );
        }
        for (n, (_, way)) in WAYS.iter().enumerate() {
            eprintln!(
                "  {way}: {:.1} renderers, {:.1} skipped, {:.0} of {:.0} glyphs prepared per frame, {} KiB kept",
                self.renderers[n] as f64 / frames,
                self.skipped[n] as f64 / frames,
                self.fresh[n] as f64 / frames,
                self.glyphs[n] as f64 / frames,
                self.models[n].kept_bytes() / 1024
            );
        }
        eprintln!(
            "  (d): {:.0} B written per frame, {} KiB kept; {:.2} new lines per frame, {} visible",
            self.written as f64 / frames,
            self.kept.kept_bytes() / 1024,
            self.shaped as f64 / frames,
            self.lines.visible_len()
        );
    }
}

fn text_prepare(bencher: Bencher, case: &str, size: (u32, u32)) {
    let mut typing = Typing::new(Case::parse(case), size);
    TextBench::check(&mut typing);
    let mut bench = TextBench::new(&typing, TRIM_EVERY);
    let scene = typing.scene.clone();
    bench.step(&typing, &scene, false);
    bench.reset();
    let mut rows = Vec::new();
    bencher.bench_local(|| {
        typing.key();
        let scene = typing.frame();
        let (mut row, _) = bench.step(&typing, &scene, false);
        let text = keep_parts(&scene, |layer| Layer {
            text: layer.text.clone(),
            ..Layer::default()
        });
        let at = Instant::now();
        typing.prepare(&text);
        row.push(at.elapsed());
        typing.renderer.trim();
        rows.push(row);
        typing.scene = scene;
    });
    bench.report(
        &format!(
            "text prepare {case} {} on {}",
            label(size),
            typing.gpu.adapter_info().name
        ),
        &rows,
    );
}

/// Change 165: each text candidate's `prepare` and draw of the 4K
/// frame after each step of `case`, (d)'s `prepare`, and the product's
/// text-only `prepare`; before timing, (b) and (c) are checked against
/// (a)'s images.
#[divan::bench(args = TEXT_CASES, sample_count = 50)]
fn text_prepare_4k(bencher: Bencher, case: &str) {
    text_prepare(bencher, case, UHD);
}

/// Change 165: as `text_prepare_4k` at 1080p.
#[divan::bench(args = TEXT_CASES, sample_count = 50)]
fn text_prepare_1080p(bencher: Bencher, case: &str) {
    text_prepare(bencher, case, HD);
}

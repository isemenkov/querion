use std::ffi::OsStr;
use std::sync::Arc;
use std::time::Instant;

use glyph_config::Config;
use glyph_render::{
    Drawn, Gpu, Layer, Quad, Rect, Renderer, Rgba, Scene, TextRun, TextSettings, TextSystem,
    Viewport, WindowSurface,
};
use log::{debug, info, warn};
use wgpu::PresentMode;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::Key;
use winit::window::{Window, WindowId};

use crate::blink::Blink;
use crate::sample::Sample;

const BACKGROUND: Rgba = Rgba::rgb(0x27, 0x30, 0x3f);
const CURRENT_LINE: Rgba = Rgba::rgb(0x31, 0x3c, 0x4e);
const CURSOR: Rgba = Rgba::new(0xd4, 0xd4, 0xd4, 0xa0);
const FOREGROUND: Rgba = Rgba::rgb(0xd4, 0xd4, 0xd4);
const LINE_HEIGHT_FACTOR: f32 = 1.43;
const TAB_WIDTH: u16 = 4;
const TEXT_ORIGIN: (f32, f32) = (8.0, 4.0);
const FALLBACK_CELL_FACTOR: f32 = 0.6;

pub(crate) fn run(
    started: Instant,
    forced: Option<PresentMode>,
    config: &Config,
) -> Result<(), String> {
    let event_loop =
        EventLoop::new().map_err(|e| format!("cannot connect to the Wayland display: {e}"))?;
    let mut app = App {
        started,
        forced,
        settings: text_settings(config),
        running: None,
        blink: Blink::new(Instant::now()),
        sample: Sample::new(),
        key_at: None,
        first_frame_shown: false,
        fatal: None,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("the event loop failed: {e}"))?;
    app.fatal.map_or(Ok(()), Err)
}

/// `font-size × 1.43` rounded to whole logical pixels.
pub(crate) fn line_height(font_size: f32) -> f32 {
    (font_size * LINE_HEIGHT_FACTOR).round()
}

pub(crate) fn text_settings(config: &Config) -> TextSettings {
    TextSettings {
        family: config.font_family.clone(),
        font_size: config.font_size,
        line_height: line_height(config.font_size),
        tab_width: TAB_WIDTH,
        ligatures: config.ligatures,
    }
}

/// `None` when unset or empty.
pub(crate) fn parse_present_mode(value: Option<&OsStr>) -> Result<Option<PresentMode>, String> {
    match value {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(value) => match value.to_str().map(str::to_ascii_lowercase).as_deref() {
            Some("mailbox") => Ok(Some(PresentMode::Mailbox)),
            Some("fifo") => Ok(Some(PresentMode::Fifo)),
            _ => Err(value.to_string_lossy().into_owned()),
        },
    }
}

/// The stand-in frame until the compositor draws panes: the shaped lines
/// in one run, the top line highlighted, and a block cursor over its
/// first cell when `cursor` is set.
pub(crate) fn stand_in_scene(
    logical: (f32, f32),
    lines: usize,
    line_height: f32,
    cell: f32,
    cursor: bool,
) -> Scene {
    let (origin_x, origin_y) = TEXT_ORIGIN;
    let over = if cursor {
        vec![Quad {
            rect: Rect::new(origin_x, origin_y, cell, line_height),
            color: CURSOR,
        }]
    } else {
        Vec::new()
    };
    Scene {
        background: BACKGROUND,
        layers: vec![Layer {
            under: vec![Quad {
                rect: Rect::new(0.0, origin_y, logical.0, line_height),
                color: CURRENT_LINE,
            }],
            text: vec![TextRun {
                lines: 0..lines,
                origin: TEXT_ORIGIN,
                clip: Rect::new(0.0, 0.0, logical.0, logical.1),
                color: FOREGROUND,
            }],
            over,
        }],
    }
}

#[derive(Debug)]
struct App {
    started: Instant,
    forced: Option<PresentMode>,
    settings: TextSettings,
    running: Option<Running>,
    blink: Blink,
    sample: Sample,
    key_at: Option<Instant>,
    first_frame_shown: bool,
    fatal: Option<String>,
}

#[derive(Debug)]
struct Running {
    surface: WindowSurface<Arc<Window>>,
    gpu: Gpu,
    window: Arc<Window>,
    text: TextSystem,
    renderer: Renderer,
    scale: f32,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, message: String) {
        self.fatal.get_or_insert(message);
        self.running = None;
        event_loop.exit();
    }

    fn open(&self, event_loop: &ActiveEventLoop) -> Result<Running, String> {
        let window = event_loop
            .create_window(Window::default_attributes().with_title("Glyph"))
            .map_err(|e| format!("cannot open a window: {e}"))?;
        let window = Arc::new(window);
        let size = window.inner_size();
        let (gpu, surface) = WindowSurface::open(
            Box::new(event_loop.owned_display_handle()),
            Arc::clone(&window),
            (size.width, size.height),
            self.forced,
        )
        .map_err(|e| e.to_string())?;
        let text = TextSystem::new(self.settings.clone());
        let renderer = Renderer::new(&gpu, surface.format());
        #[allow(clippy::cast_possible_truncation)]
        let scale = window.scale_factor() as f32;
        debug!("scale factor {scale}");
        Ok(Running {
            surface,
            gpu,
            window,
            text,
            renderer,
            scale,
        })
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let cursor = self.blink.visible();
        let Some(running) = &mut self.running else {
            return;
        };
        let size = running.surface.size();
        let scale = running.scale;
        #[allow(clippy::cast_precision_loss)]
        let logical = (size.0 as f32 / scale, size.1 as f32 / scale);
        let line_height = running.text.settings().line_height;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rows = (logical.1 / line_height).ceil() as usize;
        let stats = running.text.shape_visible(self.sample.visible(rows));
        let cell = running
            .text
            .visible_line(0)
            .map(|line| line.carets())
            .filter(|carets| !carets.is_empty())
            .map_or(
                running.text.settings().font_size * FALLBACK_CELL_FACTOR,
                |carets| (carets.x(1) - carets.x(0)).abs(),
            );
        let scene = stand_in_scene(
            logical,
            running.text.visible_len(),
            line_height,
            cell,
            cursor,
        );
        let prepared = running.renderer.prepare(
            &running.gpu,
            &mut running.text,
            &scene,
            Viewport { size, scale },
        );
        if stats.shaped > 0 {
            debug!(
                "top line {}: shaped {} lines ({} cached, {} evicted), {} lines in the cache, {} glyphs",
                self.sample.top(),
                stats.shaped,
                stats.hits,
                stats.evicted,
                running.text.cached_lines(),
                running.renderer.glyphs()
            );
        }
        let window = &running.window;
        let renderer = &running.renderer;
        let mut render_result = Ok(());
        let drawn = running.surface.draw(
            &running.gpu,
            scene.background,
            |pass| render_result = renderer.render(pass),
            || window.pre_present_notify(),
        );
        if let Err(error) = prepared.and(render_result) {
            warn!("{error}");
        }
        running.renderer.trim();
        match drawn {
            Ok(Drawn::Presented) => {
                let now = Instant::now();
                if let Some(key_at) = self.key_at.take() {
                    debug!(
                        "key to present {} µs",
                        now.duration_since(key_at).as_micros()
                    );
                }
                if !self.first_frame_shown {
                    self.first_frame_shown = true;
                    debug!(
                        "startup to first frame {} µs",
                        now.duration_since(self.started).as_micros()
                    );
                }
            }
            Ok(Drawn::Skipped) => {}
            Ok(Drawn::Retry) => window.request_redraw(),
            Err(error) => self.fail(event_loop, error.to_string()),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() || self.fatal.is_some() {
            return;
        }
        match self.open(event_loop) {
            Ok(running) => {
                running.window.request_redraw();
                self.running = Some(running);
            }
            Err(message) => self.fail(event_loop, message),
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                info!("window closed");
                self.running = None;
                event_loop.exit();
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            WindowEvent::Resized(size) => {
                if let Some(running) = &mut self.running {
                    running
                        .surface
                        .resize(&running.gpu, (size.width, size.height));
                    running.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                debug!("scale factor {scale_factor}");
                if let Some(running) = &mut self.running {
                    #[allow(clippy::cast_possible_truncation)]
                    let scale = scale_factor as f32;
                    running.scale = scale;
                    let size = running.window.inner_size();
                    running
                        .surface
                        .resize(&running.gpu, (size.width, size.height));
                    running.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let now = Instant::now();
                self.key_at.get_or_insert(now);
                match event.logical_key.as_ref() {
                    Key::Character("j") => {
                        self.sample.scroll_down();
                    }
                    Key::Character("k") => {
                        self.sample.scroll_up();
                    }
                    _ => {}
                }
                self.blink.on_input(now);
                if let Some(running) = &self.running {
                    running.window.request_redraw();
                }
            }
            WindowEvent::Occluded(occluded) => debug!("window occluded {occluded}"),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.blink.on_time(Instant::now())
            && let Some(running) = &self.running
        {
            running.window.request_redraw();
        }
        event_loop.set_control_flow(match self.blink.next_deadline() {
            Some(deadline) => ControlFlow::WaitUntil(deadline),
            None => ControlFlow::Wait,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_height_is_derived_from_the_font_size() {
        assert!((line_height(14.0) - 20.0).abs() < f32::EPSILON);
        assert!((line_height(6.0) - 9.0).abs() < f32::EPSILON);
        assert!((line_height(72.0) - 103.0).abs() < f32::EPSILON);
    }

    #[test]
    fn config_maps_to_text_settings() {
        let config = Config {
            font_family: "Iosevka".to_owned(),
            font_size: 16.0,
            ligatures: false,
            ..Config::defaults()
        };
        assert_eq!(
            text_settings(&config),
            TextSettings {
                family: "Iosevka".to_owned(),
                font_size: 16.0,
                line_height: 23.0,
                tab_width: TAB_WIDTH,
                ligatures: false,
            }
        );
        assert!(text_settings(&Config::defaults()).ligatures);
    }

    #[test]
    fn stand_in_scene_has_the_cursor_only_when_visible() {
        let shown = stand_in_scene((200.0, 100.0), 5, 20.0, 8.4, true);
        let layer = &shown.layers[0];
        assert_eq!(layer.text[0].lines, 0..5);
        assert_eq!(layer.under[0].rect, Rect::new(0.0, 4.0, 200.0, 20.0));
        assert_eq!(layer.over[0].rect, Rect::new(8.0, 4.0, 8.4, 20.0));
        let hidden = stand_in_scene((200.0, 100.0), 5, 20.0, 8.4, false);
        assert_eq!(hidden.layers[0].over, []);
        assert_eq!(hidden.layers[0].under, layer.under);
    }

    #[test]
    fn present_mode_names() {
        for (text, mode) in [
            ("mailbox", PresentMode::Mailbox),
            ("fifo", PresentMode::Fifo),
            ("FIFO", PresentMode::Fifo),
            ("Mailbox", PresentMode::Mailbox),
        ] {
            assert_eq!(
                parse_present_mode(Some(OsStr::new(text))),
                Ok(Some(mode)),
                "{text}"
            );
        }
    }

    #[test]
    fn present_mode_unset_or_empty_is_none() {
        assert_eq!(parse_present_mode(None), Ok(None));
        assert_eq!(parse_present_mode(Some(OsStr::new(""))), Ok(None));
    }

    #[test]
    fn present_mode_garbage_returns_the_value() {
        assert_eq!(
            parse_present_mode(Some(OsStr::new("immediate"))),
            Err("immediate".to_owned())
        );
    }
}

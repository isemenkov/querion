use std::ffi::OsStr;
use std::sync::Arc;
use std::time::Instant;

use glyph_render::{Drawn, Gpu, TextFrame, TextPass, TextSettings, TextSystem, WindowSurface};
use log::{debug, info, warn};
use wgpu::{Color, PresentMode};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::Key;
use winit::window::{Window, WindowId};

use crate::blink::Blink;
use crate::sample::Sample;

const BACKGROUND: Color = Color {
    r: 0.02,
    g: 0.03,
    b: 0.05,
    a: 1.0,
};
const FOREGROUND: [u8; 3] = [0xd4, 0xd4, 0xd4];
const FONT_FAMILY: &str = "JetBrains Mono";
const FONT_SIZE: f32 = 14.0;
const LINE_HEIGHT: f32 = 20.0;
const TAB_WIDTH: u16 = 4;
const TEXT_ORIGIN: (f32, f32) = (8.0, 4.0);
const BLINK_OFF_SCALE: f64 = 0.5;

pub(crate) fn run(started: Instant, forced: Option<PresentMode>) -> Result<(), String> {
    let event_loop =
        EventLoop::new().map_err(|e| format!("cannot connect to the Wayland display: {e}"))?;
    let mut app = App {
        started,
        forced,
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

#[derive(Debug)]
struct App {
    started: Instant,
    forced: Option<PresentMode>,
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
    pass: TextPass,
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
        let text = TextSystem::new(TextSettings {
            family: FONT_FAMILY.to_owned(),
            font_size: FONT_SIZE,
            line_height: LINE_HEIGHT,
            tab_width: TAB_WIDTH,
        });
        let pass = TextPass::new(&gpu, surface.format(), &text);
        Ok(Running {
            surface,
            gpu,
            window,
            text,
            pass,
        })
    }

    fn color(&self) -> Color {
        let base = BACKGROUND;
        if self.blink.visible() {
            base
        } else {
            Color {
                r: base.r * BLINK_OFF_SCALE,
                g: base.g * BLINK_OFF_SCALE,
                b: base.b * BLINK_OFF_SCALE,
                a: base.a,
            }
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let color = self.color();
        let Some(running) = &mut self.running else {
            return;
        };
        let size = running.surface.size();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let rows = (size.1 as f32 / LINE_HEIGHT).ceil() as usize;
        let stats = running.text.shape_visible(self.sample.visible(rows));
        let prepared = running.pass.prepare(
            &running.gpu,
            &mut running.text,
            TextFrame {
                size,
                origin: TEXT_ORIGIN,
                color: FOREGROUND,
            },
        );
        if stats.shaped > 0 {
            debug!(
                "top line {}: shaped {} lines ({} cached, {} evicted), {} lines in the cache, {} glyphs",
                self.sample.top(),
                stats.shaped,
                stats.hits,
                stats.evicted,
                running.text.cached_lines(),
                running.pass.glyphs()
            );
        }
        let window = &running.window;
        let pass = &running.pass;
        let mut rendered = Ok(());
        let drawn = running.surface.draw(
            &running.gpu,
            color,
            |render| {
                if prepared.is_ok() {
                    rendered = pass.render(render);
                }
            },
            || window.pre_present_notify(),
        );
        if let Err(error) = prepared.and(rendered) {
            warn!("text not drawn: {error}");
        }
        running.pass.trim();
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

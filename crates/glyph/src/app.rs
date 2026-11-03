use std::ffi::OsStr;
use std::sync::Arc;
use std::time::Instant;

use glyph_config::Config;
use glyph_core::Rope;
use glyph_editor::{Editor, Invocation, Mode};
use glyph_render::{Drawn, Gpu, Renderer, TextSettings, TextSystem, Viewport, WindowSurface};
use glyph_ui::{Compositor, EditorPane, FrameInput, StatusBar, Theme};
use log::{debug, info, warn};
use wgpu::PresentMode;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

use crate::blink::Blink;
use crate::sample;

const LINE_HEIGHT_FACTOR: f32 = 1.43;
const TAB_WIDTH: u16 = 4;

pub(crate) fn run(
    started: Instant,
    forced: Option<PresentMode>,
    config: &Config,
) -> Result<(), String> {
    let event_loop =
        EventLoop::new().map_err(|e| format!("cannot connect to the Wayland display: {e}"))?;
    let (editor, compositor) = sample_editor();
    let mut app = App {
        started,
        forced,
        settings: text_settings(config),
        running: None,
        blink: Blink::new(Instant::now()),
        editor,
        compositor,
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

/// The compiled-in sample as a scratch document in the focused view, shown
/// by a pane and a status bar.
fn sample_editor() -> (Editor, Compositor) {
    let mut editor = Editor::with_builtin_commands();
    let empty = editor.focused_view().document();
    let document = editor.open_document(Rope::from_str(&sample::text()), None);
    let view = editor.open_view(document);
    debug_assert!(view.is_ok(), "{view:?}");
    let closed = editor.close_document(empty);
    debug_assert!(closed.is_ok(), "{closed:?}");
    let mut compositor = Compositor::new(Theme::default());
    compositor.push(Box::new(EditorPane::new(editor.focused())));
    compositor.push(Box::new(StatusBar::new()));
    (editor, compositor)
}

/// Stand-in keys until the keymap maps them.
pub(crate) fn stand_in_command(mode: Mode, key: &Key) -> Option<&'static str> {
    match (mode, key.as_ref()) {
        (Mode::Normal, Key::Character("j")) => Some("move_line_down"),
        (Mode::Normal, Key::Character("k")) => Some("move_line_up"),
        (Mode::Normal, Key::Character("i")) => Some("insert_mode"),
        (Mode::Insert, Key::Named(NamedKey::Escape)) => Some("normal_mode"),
        _ => None,
    }
}

/// The text a key types in insert mode; none for control characters.
pub(crate) fn typed(mode: Mode, text: Option<&str>) -> Option<&str> {
    text.filter(|text| {
        mode == Mode::Insert && !text.is_empty() && !text.chars().any(char::is_control)
    })
}

#[derive(Debug)]
struct App {
    started: Instant,
    forced: Option<PresentMode>,
    settings: TextSettings,
    running: Option<Running>,
    blink: Blink,
    editor: Editor,
    compositor: Compositor,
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

    fn key(&mut self, event: &KeyEvent, now: Instant) {
        let mode = self.editor.mode();
        if let Some(name) = stand_in_command(mode, &event.logical_key) {
            if let Err(error) = self.editor.run(name, Invocation::new(now)) {
                warn!("{name}: {error}");
            }
        } else if let Some(text) = typed(mode, event.text.as_deref())
            && let Err(error) = self.editor.insert_text(text, now)
        {
            warn!("typing: {error}");
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let cursor_visible = self.blink.visible();
        let Some(running) = &mut self.running else {
            return;
        };
        let size = running.surface.size();
        let scale = running.scale;
        #[allow(clippy::cast_precision_loss)]
        let logical = (size.0 as f32 / scale, size.1 as f32 / scale);
        let input = FrameInput {
            size: logical,
            cursor_visible,
        };
        for (view, rows) in self.compositor.viewports(&running.text, input) {
            if let Err(error) = self.editor.set_view_height(view, rows) {
                warn!("{error}");
            }
        }
        let scene = self
            .compositor
            .frame(&self.editor, &mut running.text, input);
        let stats = self.compositor.stats();
        let prepared = running.renderer.prepare(
            &running.gpu,
            &mut running.text,
            &scene,
            Viewport { size, scale },
        );
        if stats.shaped > 0 {
            debug!(
                "top line {}: shaped {} lines ({} cached, {} evicted), {} lines in the cache, {} glyphs",
                self.editor.focused_view().top(),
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
                self.key(&event, now);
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
    fn stand_in_keys_run_commands() {
        let n = Mode::Normal;
        let i = Mode::Insert;
        let ch = |c: &str| Key::Character(c.into());
        let esc = Key::Named(NamedKey::Escape);
        assert_eq!(stand_in_command(n, &ch("j")), Some("move_line_down"));
        assert_eq!(stand_in_command(n, &ch("k")), Some("move_line_up"));
        assert_eq!(stand_in_command(n, &ch("i")), Some("insert_mode"));
        assert_eq!(stand_in_command(i, &esc), Some("normal_mode"));
        assert_eq!(stand_in_command(i, &ch("j")), None);
        assert_eq!(stand_in_command(n, &esc), None);
        assert_eq!(stand_in_command(n, &ch("x")), None);
    }

    #[test]
    fn insert_mode_types_printable_text_only() {
        assert_eq!(typed(Mode::Insert, Some("a")), Some("a"));
        assert_eq!(typed(Mode::Insert, Some(" ")), Some(" "));
        assert_eq!(typed(Mode::Insert, Some("é")), Some("é"));
        assert_eq!(typed(Mode::Insert, Some("\r")), None);
        assert_eq!(typed(Mode::Insert, Some("\u{1b}")), None);
        assert_eq!(typed(Mode::Insert, Some("")), None);
        assert_eq!(typed(Mode::Insert, None), None);
        assert_eq!(typed(Mode::Normal, Some("a")), None);
    }

    #[test]
    fn sample_editor_shows_the_sample_in_a_scratch_view() {
        let (editor, _) = sample_editor();
        assert_eq!(editor.documents().count(), 1);
        let document = editor.focused_document();
        assert!(document.path().is_none());
        assert!(document.text().len_lines() > 300);
        assert_eq!(editor.focused_view().top(), 0);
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

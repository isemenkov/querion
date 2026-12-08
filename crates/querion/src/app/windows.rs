use std::sync::Arc;
use std::time::Instant;

use log::{debug, info, warn};
use querion_editor::{Place, PromptKind, Request};
use querion_render::{Renderer, WindowSurface};
use winit::event_loop::ActiveEventLoop;
use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::window::{ActivationToken, Window, WindowId};

use crate::disk::QuitStep;

use super::{App, TITLE};
use querion_render::convert;

#[derive(Debug)]
pub(super) struct Running {
    pub(super) surface: WindowSurface<Arc<Window>>,
    pub(super) window: Arc<Window>,
    pub(super) renderer: Renderer,
    pub(super) scale: f32,
}

impl App {
    pub(super) fn open(
        &mut self,
        event_loop: &ActiveEventLoop,
        token: Option<ActivationToken>,
    ) -> Result<Running, String> {
        let mut attributes = Window::default_attributes()
            .with_title(TITLE)
            .with_name("querion", "querion");
        if let Some(token) = token {
            attributes = attributes.with_activation_token(token);
        }
        let window = event_loop
            .create_window(attributes)
            .map_err(|e| format!("cannot open a window: {e}"))?;
        let window = Arc::new(window);
        let size = window.inner_size();
        let size = (size.width, size.height);
        let surface = if let Some(gpu) = &self.gpu {
            WindowSurface::attach(gpu, Arc::clone(&window), size, self.forced)
                .map_err(|e| e.to_string())?
        } else {
            let (gpu, surface) = WindowSurface::open(
                Box::new(event_loop.owned_display_handle()),
                Arc::clone(&window),
                size,
                self.forced,
            )
            .map_err(|e| e.to_string())?;
            self.gpu = Some(gpu);
            surface
        };
        let Some(gpu) = &self.gpu else {
            return Err("no GPU device".to_owned());
        };
        let renderer = Renderer::new(gpu, surface.format());
        let scale = convert::f32_from_f64(window.scale_factor());
        debug!("scale factor {scale}");
        Ok(Running {
            surface,
            window,
            renderer,
            scale,
        })
    }

    /// Opens the OS window; the start fails when it cannot.
    pub(super) fn open_window(&mut self, event_loop: &ActiveEventLoop) {
        let token = self.activation.take();
        match self.open(event_loop, token) {
            Ok(running) => {
                running.window.request_redraw();
                self.running = Some(running);
            }
            Err(message) => self.fail(event_loop, message),
        }
    }

    /// Opens a start's files that joined, the first focused and the
    /// others as tabs, and raises the window.
    pub(super) fn joined(&mut self, joined: &crate::instance::Joined) {
        info!("another start joined with {} files", joined.files.len());
        for (n, file) in joined.files.iter().enumerate() {
            let place = if n == 0 { Place::Focused } else { Place::Tab };
            self.editor.request(Request::Open {
                path: file.clone(),
                place,
            });
        }
        if let Some(running) = &self.running {
            running.window.focus_window();
        }
        self.requests();
    }

    /// Whether the OS window has the id.
    pub(super) fn is_window(&self, id: WindowId) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| running.window.id() == id)
    }

    /// Exits for a pending quit once no save runs, unless it is not
    /// forced and documents are still modified, which cancels it.
    pub(super) fn settle_quit(&mut self, event_loop: &ActiveEventLoop) {
        let Some(force) = self.quitting else {
            return;
        };
        match self.disk.quit_step(&self.editor, force) {
            QuitStep::Wait => {}
            QuitStep::Exit => self.exit(event_loop),
            QuitStep::Cancel(names) => {
                let message = format!("not quit: {names} not saved");
                info!("{message}");
                self.quitting = None;
                self.editor.set_message(message);
                self.redraw_soon();
            }
        }
    }

    pub(super) fn exit(&mut self, event_loop: &ActiveEventLoop) {
        info!("quit");
        self.quit_write = self.saver.quit(&self.editor);
        self.quitting = None;
        self.running = None;
        event_loop.exit();
    }

    /// Closing the window asks as `:quit-all` does; closing it again
    /// while that question is open or a quit waits for saves exits at
    /// once.
    pub(super) fn close_requested(&mut self, event_loop: &ActiveEventLoop) {
        let asking = self.editor.prompt().is_some_and(|prompt| {
            matches!(
                prompt.kind(),
                PromptKind::Quit { .. }
                    | PromptKind::DatabaseRollback(querion_editor::RollbackThen::Quit)
                    | PromptKind::DropChanges(querion_editor::DropThen::Quit)
            )
        });
        if asking || self.quitting.is_some() {
            warn!("window closed again, quitting without waiting");
            self.exit(event_loop);
            return;
        }
        let now = Instant::now();
        if let Err(error) = self.editor.run_typed("quit-all", now) {
            warn!("quit: {error}");
            self.editor.set_message(error.to_string());
        }
        self.after_input(now);
    }
}

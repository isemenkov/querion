use std::collections::BTreeMap;
use std::time::Instant;

use log::{debug, warn};
use querion_editor::DocumentId;
use querion_render::{Drawn, Viewport};
use querion_ui::{FrameInput, Viewport as PaneViewport};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event_loop::ActiveEventLoop;

use crate::activity::Handle;
use crate::logo;

use super::{App, Outcome, SPIN_STEP};
use querion_render::Image;

/// What waits for the saves running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SaveWait {
    #[default]
    Nothing,
    Quit,
}

impl SaveWait {
    pub(super) fn label(self, name: &str) -> String {
        match self {
            Self::Nothing => format!("saving {name}"),
            Self::Quit => format!("quitting once {name} is saved"),
        }
    }
}

/// The saves running by document, with the file's name and what says so.
#[derive(Debug, Default)]
pub(super) struct Saves {
    pub(super) wait: SaveWait,
    pub(super) running: BTreeMap<DocumentId, (String, Handle)>,
}

impl App {
    /// Starts decoding the logo when the dashboard shows, resizes it to
    /// the pixels the dashboard covers in a frame of `input`, hands each
    /// copy to the renderer in place of the last and frees it when the
    /// dashboard closes.
    pub(super) fn sync_logo(&mut self, input: FrameInput) {
        let (Some(running), Some(gpu)) = (&mut self.running, &self.gpu) else {
            return;
        };
        self.compositor.set_logo_source(self.logo.source_size());
        let wanted = self
            .text
            .as_ref()
            .and_then(|text| self.compositor.logo_size(&self.editor, text, input));
        match self.logo.step(self.editor.dashboard().is_some(), wanted) {
            logo::Step::Nothing => {}
            logo::Step::Decode => {
                let started = self.workers.blocking(
                    move || Outcome::Logo(logo::builtin()),
                    move |message| Outcome::Logo(Err(message)),
                );
                if let Err(message) = started {
                    self.logo.decoded(Err(message));
                }
            }
            logo::Step::Resize(source, size) => {
                let started = self.workers.blocking(
                    move || {
                        let image = querion_render::resize(&source, size.0, size.1);
                        Outcome::LogoResized(size, Ok(image))
                    },
                    move |message| Outcome::LogoResized(size, Err(message)),
                );
                if let Err(message) = started {
                    self.logo.resized(size, Err(message));
                }
            }
            logo::Step::Upload(image) => {
                let id = running.renderer.add_image(gpu, &image);
                if let Some(old) = self.logo.uploaded(id) {
                    running.renderer.remove_image(old);
                }
                self.compositor.set_logo(Some(id));
            }
            logo::Step::Remove(id) => {
                running.renderer.remove_image(id);
                self.compositor.set_logo(None);
            }
        }
    }

    /// Logs how long the newest key took to show.
    pub(super) fn presented(&mut self) {
        if let Some(key_at) = self.input.key_at.take() {
            debug!("key to present {} µs", key_at.elapsed().as_micros());
        }
    }

    pub(super) fn redraw_soon(&self) {
        if let Some(running) = &self.running {
            running.window.request_redraw();
        }
    }

    /// Goes on with a waiting quit.
    pub(super) fn settle(&mut self, event_loop: &ActiveEventLoop) {
        self.settle_quit(event_loop);
        self.say_saves();
    }

    /// What waits for the saves running says so in their place.
    pub(super) fn say_saves(&mut self) {
        let wait = if self.quitting.is_some() {
            SaveWait::Quit
        } else {
            SaveWait::Nothing
        };
        if std::mem::replace(&mut self.saves.wait, wait) != wait {
            for (name, says) in self.saves.running.values() {
                says.progress(wait.label(name));
            }
        }
    }

    /// Gives the job runners what shows their work.
    pub(super) fn share_loader(&mut self) {
        self.database.set_loader(self.loader.clone());
    }

    /// Starts and ends what shows while input waits for a paste.
    pub(super) fn follow(&mut self) {
        if self.paste.deadline.is_none() {
            self.paste.guard = None;
        } else if self.paste.guard.is_none() {
            self.paste.guard = Some(self.loader.start("pasting"));
        }
    }

    /// Brings the loader and what loads up to `now` and asks for a frame
    /// of the focused window every `SPIN_STEP` while a spinner shows;
    /// every window gets one when what is said changed.
    pub(super) fn animate(&mut self, now: Instant) {
        let changed = self.editor.tick_activities(now);
        if changed {
            self.redraw_soon();
        }
        if !self.editor.is_animated() {
            self.spin = None;
        } else if self.spin.is_none_or(|due| due <= now) {
            self.spin = Some(now + SPIN_STEP);
            self.redraw_soon();
        }
    }

    /// The step of the spinners at `now`.
    pub(super) fn spinner(&self, now: Instant) -> usize {
        let steps = now.saturating_duration_since(self.started).as_millis() / SPIN_STEP.as_millis();
        usize::try_from(steps % querion_ui::SPINNER_STEPS as u128).unwrap_or_default()
    }

    pub(super) fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let start = Instant::now();
        let cursor_visible = self.blink.visible();
        let spinner = self.spinner(start);
        let Some(input) = self.frame_input(cursor_visible, spinner) else {
            return;
        };
        self.sync_logo(input);
        let (Some(running), Some(text), Some(gpu)) = (&mut self.running, &mut self.text, &self.gpu)
        else {
            return;
        };
        let size = running.surface.size();
        let scale = running.scale;
        for (side, rows, columns) in self.compositor.dock_sizes(&self.editor, text, input) {
            self.editor.set_dock_size(side, rows, columns);
        }
        for PaneViewport {
            view,
            rows,
            columns,
            width,
        } in self.compositor.viewports(&self.editor, text, input)
        {
            if let Err(error) = self.editor.set_view_size(view, rows, columns) {
                warn!("{error}");
            }
            if let Err(error) = self.editor.set_view_width(view, width) {
                warn!("{error}");
            }
        }
        if let Some(rows) = self.compositor.picker_rows(&self.editor, text, input) {
            self.editor.set_picker_room(rows);
        }
        if let Some((columns, rows)) = self.compositor.popup_size(&self.editor, text, input) {
            self.editor.set_popup_size(columns, rows);
        }
        self.compositor.shape(&self.editor, text, input);
        for (view, measured) in self.compositor.follows(&self.editor, text) {
            if let Err(error) = self.editor.follow_x(view, measured) {
                warn!("{error}");
            }
        }
        let scene = self.compositor.render(&self.editor, text);
        let caret = self.compositor.caret();
        if self.input.ime.allowed
            && caret != self.input.ime.area
            && let Some(rect) = caret
        {
            running.window.set_ime_cursor_area(
                LogicalPosition::new(rect.x, rect.y),
                LogicalSize::new(rect.width, rect.height),
            );
            self.input.ime.area = caret;
        }
        let stats = self.compositor.stats();
        let prepared = running
            .renderer
            .prepare(gpu, text, &scene, Viewport { size, scale });
        if stats.shaped > 0 {
            debug!(
                "top line {}: shaped {} lines ({} cached, {} evicted), {} lines in the cache, {} glyphs",
                self.editor.focused_view().top(),
                stats.shaped,
                stats.hits,
                stats.evicted,
                text.cached_lines(),
                running.renderer.glyphs()
            );
        }
        let window = &running.window;
        let renderer = &running.renderer;
        let mut render_result = Ok(());
        let drawn = running.surface.draw(
            gpu,
            scene.background,
            |pass| render_result = renderer.render(pass),
            || window.pre_present_notify(),
        );
        if let Err(error) = prepared.and(render_result) {
            warn!("{error}");
        }
        match drawn {
            Ok(Drawn::Presented) => self.presented(),
            Ok(Drawn::Skipped) => {}
            Ok(Drawn::Retry) => window.request_redraw(),
            Err(error) => self.fail(event_loop, error.to_string()),
        }
    }

    pub(super) fn logo_decoded(&mut self, result: Result<Image, String>) {
        self.logo.decoded(result);
        self.redraw_soon();
    }

    pub(super) fn logo_resized(&mut self, size: (u32, u32), result: Result<Image, String>) {
        self.logo.resized(size, result);
        self.redraw_soon();
    }
}

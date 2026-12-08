use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use log::{LevelFilter, info, warn};
use querion_config::{Color, Colors, Config, Languages, LineNumbers, PanelDock, TabBar, Threshold};
use querion_editor::{
    CompletionSettings, DockSide, Editor, InlineDiagnostics, Measure, PanelSettings, Severity,
};
use querion_render::{Rgba, TextSettings, TextSystem};
use querion_ui::{LineNumbers as UiLineNumbers, Options, TabBarMode, Theme};

use crate::config_files::{self, Changes, ConfigPart, Loaded as ConfigLoaded, Read, Settings};
use crate::config_watch::{self, ConfigKey, Reloads};
use crate::log_file;
use crate::watch::{self, Changed, Watcher};

use super::{App, ConfigFiles, Outcome, TAB_WIDTH};

/// `font-size × line-height` rounded to whole logical pixels.
pub(crate) fn line_height(font_size: f32, factor: f32) -> f32 {
    (font_size * factor).round()
}

pub(crate) fn text_settings(config: &Config) -> TextSettings {
    TextSettings {
        family: config.font.family.clone(),
        font_size: config.font.size,
        line_height: line_height(config.font.size, config.font.line_height),
        tab_width: TAB_WIDTH,
        ligatures: config.font.ligatures,
    }
}

/// How the editor measures text for wrapping, as `text` lays it out.
pub(super) fn measure(text: &TextSystem) -> Measure {
    let advances = Arc::new(text.advances());
    let (tab, cell) = (advances.tab(), advances.cell());
    Measure::new(move |grapheme| advances.advance(grapheme), tab, cell)
}

pub(super) fn completion_settings(config: &Config) -> CompletionSettings {
    CompletionSettings {
        auto: config.completion.auto,
        trigger_len: usize::from(config.completion.trigger_len),
        delay: Duration::from_millis(u64::from(config.completion.delay)),
    }
}

pub(crate) fn theme(
    colors: &Colors,
    syntax: &BTreeMap<String, querion_config::SyntaxStyle>,
) -> Theme {
    const fn rgba(Color(channels): Color) -> Rgba {
        Rgba(channels)
    }
    Theme {
        syntax: syntax
            .iter()
            .map(|(name, style)| {
                let style = querion_ui::SyntaxStyle {
                    color: style.color.map(rgba),
                    bold: style.bold,
                    italic: style.italic,
                };
                (name.clone(), style)
            })
            .collect(),
        background: rgba(colors.background),
        foreground: rgba(colors.foreground),
        current_line: rgba(colors.current_line),
        selection: rgba(colors.selection),
        search_hit: rgba(colors.search_hit),
        cursor: rgba(colors.cursor),
        secondary_cursor: rgba(colors.secondary_cursor),
        status_background: rgba(colors.status_background),
        status_foreground: rgba(colors.status_foreground),
        status_inactive_foreground: rgba(colors.status_inactive_foreground),
        separator: rgba(colors.separator),
        border: rgba(colors.border),
        error: rgba(colors.error),
        warning: rgba(colors.warning),
        info: rgba(colors.info),
        hint: rgba(colors.hint),
        picker_background: rgba(colors.picker_background),
        picker_match: rgba(colors.picker_match),
        gutter_background: rgba(colors.gutter_background),
        line_number: rgba(colors.line_number),
        line_number_current: rgba(colors.line_number_current),
        scrollbar: rgba(colors.scrollbar),
        scrollbar_focused: rgba(colors.scrollbar_focused),
        scrollbar_hit: rgba(colors.scrollbar_hit),
        popup_background: rgba(colors.popup_background),
        panel_background: rgba(colors.panel_background),
        grid_changed: rgba(colors.grid_changed),
        grid_added: rgba(colors.grid_added),
        grid_deleted: rgba(colors.grid_deleted),
        file_icons: [
            rgba(colors.file_icon),
            rgba(colors.file_icon_config),
            rgba(colors.file_icon_json),
        ],
    }
}

/// The `[panels]` settings of `config.toml`.
/// Hands `editor` the settings of `config` it reads.
pub(super) fn apply_settings(editor: &mut Editor, config: &Config) {
    editor.set_primary_selection(config.primary_selection);
    editor.set_auto_pairs(config.editing.auto_pairs);
    editor.set_soft_wrap(config.editing.soft_wrap);
    editor.set_dashboard_on_last_close(config.dashboard_on_last_close);
    editor.set_auto_format(config.editing.auto_format);
    editor.set_panel_settings(panel_settings(config));
    editor.set_completion_settings(completion_settings(config));
    editor.set_inline_diagnostics(inline_diagnostics(config));
    editor.set_experiments(config.experimental.clone());
}

/// The `[diagnostics]` settings of `config.toml`.
pub(crate) const fn inline_diagnostics(config: &Config) -> InlineDiagnostics {
    const fn lowest(threshold: Threshold) -> Option<Severity> {
        match threshold {
            Threshold::Error => Some(Severity::Error),
            Threshold::Warning => Some(Severity::Warning),
            Threshold::Info => Some(Severity::Info),
            Threshold::Hint => Some(Severity::Hint),
            Threshold::Off => None,
        }
    }
    let diagnostics = &config.diagnostics;
    InlineDiagnostics {
        cursor_line: lowest(diagnostics.cursor_line),
        other_lines: lowest(diagnostics.other_lines),
        end_of_line: lowest(diagnostics.end_of_line),
    }
}

pub(crate) const fn panel_settings(config: &Config) -> PanelSettings {
    const fn side(dock: PanelDock) -> DockSide {
        match dock {
            PanelDock::Left => DockSide::Left,
            PanelDock::Right => DockSide::Right,
            PanelDock::Bottom => DockSide::Bottom,
        }
    }
    let panels = &config.panels;
    PanelSettings {
        left_size: panels.left_size,
        right_size: panels.right_size,
        bottom_size: panels.bottom_size,
        database: side(panels.database),
    }
}

/// The drawing settings of `config.toml`.
pub(crate) const fn options(config: &Config) -> Options {
    Options {
        line_numbers: match config.ui.line_numbers {
            LineNumbers::Absolute => UiLineNumbers::Absolute,
            LineNumbers::Relative => UiLineNumbers::Relative,
            LineNumbers::Off => UiLineNumbers::Off,
        },
        tab_bar: match config.ui.tab_bar {
            TabBar::Multiple => TabBarMode::Multiple,
            TabBar::Always => TabBarMode::Always,
            TabBar::Never => TabBarMode::Never,
        },
        picker_hints: config.ui.picker_hints,
        icons: config.ui.icons,
    }
}

/// The settings in use and what reloads them.
#[derive(Debug)]
pub(super) struct ConfigState {
    pub(super) settings: Settings,
    /// The languages as the files give them, which a reload reads over;
    /// the editor has them with what experiments add.
    pub(super) languages: Languages,
    pub(super) dir: Option<PathBuf>,
    pub(super) env_level: Option<LevelFilter>,
    pub(super) reloads: Reloads,
    pub(super) watcher: Option<Watcher<ConfigKey>>,
    /// Raised by each `:theme` and config reload; an older theme read is
    /// dropped.
    pub(super) theme_seq: u64,
}

impl ConfigState {
    pub(super) fn new(files: ConfigFiles) -> Self {
        Self {
            settings: files.settings,
            languages: files.languages,
            dir: files.dir,
            env_level: files.env_level,
            reloads: Reloads::default(),
            watcher: None,
            theme_seq: 0,
        }
    }
}

impl App {
    /// Watches the config dir, unless there is none.
    pub(super) fn watch_config(&mut self) {
        let Some(dir) = self.config.dir.clone() else {
            return;
        };
        let spawner = self.workers.spawner();
        let sink: watch::Sink<ConfigKey> =
            Arc::new(move |changed| spawner.deliver(Outcome::ConfigWatched(changed)));
        match Watcher::start(sink) {
            Ok((watcher, task)) => {
                self.workers.spawn(
                    async move {
                        task.await;
                        Outcome::ConfigWatched(Changed::Stopped)
                    },
                    |_| Outcome::ConfigWatched(Changed::Stopped),
                );
                watcher.watch(ConfigKey(dir.clone()), config_watch::spec(&dir));
                self.config.watcher = Some(watcher);
            }
            Err(err) => warn!("cannot watch the config dir, use :config-reload: {err}"),
        }
    }

    /// A config file changed; a new `themes` dir is watched too.
    pub(super) fn config_watched(&mut self, changed: Changed<ConfigKey>) {
        match changed {
            Changed::Paths(key, paths) => {
                if paths.contains(&key.0.join(config_files::THEMES_DIR))
                    && let Some(watcher) = &self.config.watcher
                {
                    let spec = config_watch::spec(&key.0);
                    watcher.watch(key, spec);
                }
                self.reload_config(false);
            }
            Changed::Overflow => self.reload_config(false),
            Changed::Stopped => {
                if self.config.watcher.take().is_some() {
                    warn!("config files are no longer watched, use :config-reload");
                }
            }
        }
    }

    /// Reads the config files again on a worker; `asked` by a command.
    pub(super) fn reload_config(&mut self, asked: bool) {
        if self.config.dir.is_none() {
            if asked {
                self.editor.set_message("no config dir, nothing to reload");
            }
            return;
        }
        if let Some(asked) = self.config.reloads.request(asked) {
            self.start_reload(asked);
        }
    }

    pub(super) fn start_reload(&mut self, asked: bool) {
        let mut next = Some(asked);
        while let Some(asked) = next.take() {
            self.config.theme_seq += 1;
            let dir = self.config.dir.clone();
            let previous = self.config.settings.clone();
            let languages = self.config.languages.clone();
            let databases = self.editor.databases().clone();
            let started = self.workers.blocking(
                move || {
                    let read =
                        config_files::read_all(dir.as_deref(), &previous, &languages, &databases);
                    Outcome::ConfigRead {
                        asked,
                        read: Ok(Box::new(read)),
                    }
                },
                move |message| Outcome::ConfigRead {
                    asked,
                    read: Err(message),
                },
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.config.reloads.finished();
                }
            }
        }
    }

    /// Applies a config read, then starts the one waiting, which reads
    /// over what this one applied.
    pub(super) fn config_read(&mut self, asked: bool, read: Result<Box<Read>, String>) {
        match read {
            Ok(read) => self.apply_read(*read, asked),
            Err(message) => {
                warn!("cannot read the config files: {message}");
                self.editor
                    .set_message(format!("cannot read the config files: {message}"));
            }
        }
        if let Some(next) = self.config.reloads.finished() {
            self.start_reload(next);
        }
        self.requests();
        self.redraw_soon();
    }

    pub(super) fn apply_read(&mut self, read: Read, asked: bool) {
        let loaded = config_files::resolve(read, self.editor.registry(), self.editor.keymap());
        for problem in &loaded.problems {
            warn!("{problem}");
        }
        let changes = Changes::between(
            &loaded,
            &self.config.settings,
            self.editor.keymap(),
            &self.config.languages,
            self.editor.databases(),
        );
        let ConfigLoaded {
            settings,
            keymap,
            languages,
            databases,
            theme_names,
            problems,
            ..
        } = loaded;
        let theme = settings.config.theme.clone();
        self.apply_config(settings);
        if changes.has(ConfigPart::Keymap) {
            self.editor.set_keymap(keymap);
        }
        if languages != *self.editor.languages() {
            self.editor.set_languages(languages.clone());
        }
        self.config.languages = languages;
        self.editor.set_databases(databases);
        self.editor.set_theme_names(theme_names);
        let message = config_files::reload_message(&problems, changes, &theme, asked);
        if changes != Changes::default()
            && let Some(message) = &message
        {
            info!("{message}");
        }
        if let Some(message) = message {
            self.editor.set_message(message);
        }
    }

    /// Takes `settings` in place of the ones in use, handing on what
    /// changed.
    pub(super) fn apply_config(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.config.settings, settings);
        let config = self.config.settings.config.clone();
        if old.config != config {
            apply_settings(&mut self.editor, &config);
            log::set_max_level(log_file::effective_level(
                self.config.env_level,
                config.log_level,
            ));
            self.input.pointer_on = config.mouse.enabled;
            self.input.scroll_lines = config.mouse.scroll_lines;
            self.saver.set_restore(config.restore_session);
            if let Some(text) = &mut self.text
                && text_settings(&old.config) != text_settings(&config)
            {
                text.set_settings(text_settings(&config));
                self.editor.set_measure(measure(text));
            }
            let ui_options = options(&config);
            if ui_options != self.compositor.options() {
                self.compositor.set_options(ui_options);
            }
        }
        if old.config.colors != config.colors || old.syntax != self.config.settings.syntax {
            let theme = theme(&config.colors, &self.config.settings.syntax);
            self.compositor.set_theme(theme);
        }
        self.editor.set_theme_name(config.theme);
    }

    /// Reads the theme `name` on a worker for `:theme`.
    pub(super) fn switch_theme(&mut self, name: String) {
        self.config.theme_seq += 1;
        let seq = self.config.theme_seq;
        let dir = self.config.dir.clone();
        let job_name = name.clone();
        let started = self.workers.blocking(
            move || {
                let result = config_files::switch_theme(dir.as_deref(), &job_name);
                Outcome::ThemeRead {
                    seq,
                    name: job_name,
                    result,
                }
            },
            move |message| Outcome::ThemeRead {
                seq,
                name,
                result: Err(vec![message]),
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            self.editor.set_message(message);
        }
    }

    /// The theme of the newest `:theme` goes under the `[colors]` of
    /// `config.toml` until the next config reload.
    pub(super) fn theme_read(
        &mut self,
        seq: u64,
        name: &str,
        result: Result<querion_config::Theme, Vec<String>>,
    ) {
        if seq != self.config.theme_seq {
            return;
        }
        match result {
            Ok(theme) => {
                let settings = self.config.settings.with_theme(name, theme);
                self.apply_config(settings);
                self.editor.set_message(format!("theme {name}"));
            }
            Err(problems) => {
                for problem in &problems {
                    warn!("{problem}");
                }
                if let Some(message) = config_files::startup_message(&problems) {
                    self.editor.set_message(message);
                }
            }
        }
        self.redraw_soon();
    }
}

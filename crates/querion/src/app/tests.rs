use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::PathBuf;

use querion_config::{Color, Colors, Config, Font, LineNumbers, PanelDock, TabBar, Threshold, Ui};
use querion_core::Rope;
use querion_editor::{
    DockSide, Editor, InlineDiagnostics, PanelSettings, Place, PromptKind, Request, Severity,
    Workspace,
};
use querion_render::{Rgba, TextSettings};
use querion_ui::{LineNumbers as UiLineNumbers, Options, TabBarMode, Theme};
use wgpu::PresentMode;

use crate::config_files::Settings;

use super::config::{
    apply_settings, inline_diagnostics, line_height, options, panel_settings, text_settings, theme,
};
use super::input::ime_prompt;
use super::*;

#[test]
fn the_input_method_takes_text_prompts_only() {
    use querion_editor::SearchKind;

    for kind in [
        PromptKind::Command,
        PromptKind::Search(SearchKind::Forward),
        PromptKind::Answer,
    ] {
        assert!(ime_prompt(&kind), "{kind:?}");
    }
    for kind in [
        PromptKind::Quit { save: true },
        PromptKind::Recover,
        PromptKind::Secret,
        PromptKind::FormSecret(querion_editor::FormSecret::Url),
        PromptKind::KeepPassword,
        PromptKind::ForgetPassword(querion_db_protocol::KeyringItem::default()),
    ] {
        assert!(!ime_prompt(&kind), "{kind:?}");
    }
}

#[test]
fn line_height_is_the_font_size_times_the_factor() {
    for (size, factor, height) in [
        (11.5, 1.2, 14.0),
        (14.0, 1.2, 17.0),
        (6.0, 1.2, 7.0),
        (72.0, 1.2, 86.0),
        (11.5, 1.4, 16.0),
        (11.5, 2.0, 23.0),
        (6.0, 1.0, 6.0),
    ] {
        assert!(
            (line_height(size, factor) - height).abs() < f32::EPSILON,
            "{size} × {factor}"
        );
    }
}

#[test]
fn config_maps_to_text_settings() {
    let config = Config {
        font: Font {
            family: "Iosevka".to_owned(),
            size: 16.0,
            ligatures: false,
            ..Config::defaults().font
        },
        ..Config::defaults()
    };
    assert_eq!(
        text_settings(&config),
        TextSettings {
            family: "Iosevka".to_owned(),
            font_size: 16.0,
            line_height: 19.0,
            tab_width: TAB_WIDTH,
            ligatures: false,
        }
    );
    assert!(text_settings(&Config::defaults()).ligatures);
    assert!((text_settings(&Config::defaults()).line_height - 14.0).abs() < f32::EPSILON);
    let tall = Config {
        font: Font {
            line_height: 1.5,
            ..config.font.clone()
        },
        ..config
    };
    assert!((text_settings(&tall).line_height - 24.0).abs() < f32::EPSILON);
}

#[test]
fn default_colors_are_the_default_theme() {
    assert_eq!(
        theme(&Colors::default(), &BTreeMap::new()),
        Theme::default()
    );
    let defaults = Settings::defaults();
    assert_eq!(
        theme(&defaults.config.colors, &BTreeMap::new()),
        Theme::default()
    );
}

#[test]
fn inline_diagnostics_come_from_the_config_and_reload_keeps_the_toggle() {
    let mut editor = Editor::with_builtin_commands();
    let mut config = Config::defaults();
    apply_settings(&mut editor, &config);
    assert_eq!(editor.inline_diagnostics(), InlineDiagnostics::default());
    config.diagnostics = querion_config::Diagnostics {
        cursor_line: Threshold::Hint,
        other_lines: Threshold::Error,
        end_of_line: Threshold::Off,
    };
    editor.set_inline_diagnostics_shown(false);
    apply_settings(&mut editor, &config);
    assert_eq!(
        editor.inline_diagnostics(),
        InlineDiagnostics {
            cursor_line: Some(Severity::Hint),
            other_lines: Some(Severity::Error),
            end_of_line: None,
        }
    );
    assert!(!editor.inline_diagnostics_shown());
    config.diagnostics.other_lines = Threshold::Info;
    config.diagnostics.cursor_line = Threshold::Warning;
    assert_eq!(
        inline_diagnostics(&config).other_lines,
        Some(Severity::Info)
    );
    assert_eq!(
        inline_diagnostics(&config).cursor_line,
        Some(Severity::Warning)
    );
}

#[test]
fn panel_settings_come_from_the_config() {
    assert_eq!(
        panel_settings(&Config::defaults()),
        PanelSettings::default()
    );
    let config = Config {
        panels: querion_config::Panels {
            left_size: 20,
            right_size: 50,
            bottom_size: 8,
            database: PanelDock::Bottom,
        },
        ..Config::defaults()
    };
    assert_eq!(
        panel_settings(&config),
        PanelSettings {
            left_size: 20,
            right_size: 50,
            bottom_size: 8,
            database: DockSide::Bottom,
        }
    );
}

#[test]
fn drawing_options_come_from_the_config() {
    assert_eq!(options(&Config::defaults()), Options::default());
    let config = Config {
        ui: Ui {
            line_numbers: LineNumbers::Relative,
            tab_bar: TabBar::Always,
            ..Config::defaults().ui
        },
        ..Config::defaults()
    };
    assert_eq!(
        options(&config),
        Options {
            line_numbers: UiLineNumbers::Relative,
            tab_bar: TabBarMode::Always,
            picker_hints: true,
            icons: true,
        }
    );
    let config = Config {
        ui: Ui {
            line_numbers: LineNumbers::Off,
            tab_bar: TabBar::Never,
            picker_hints: false,
            icons: false,
        },
        ..Config::defaults()
    };
    assert_eq!(
        options(&config),
        Options {
            line_numbers: UiLineNumbers::Off,
            tab_bar: TabBarMode::Never,
            picker_hints: false,
            icons: false,
        }
    );
    assert_eq!(
        options(&Config {
            ui: Ui {
                tab_bar: TabBar::Multiple,
                line_numbers: LineNumbers::Absolute,
                ..Config::defaults().ui
            },
            ..Config::defaults()
        }),
        Options::default()
    );
}

#[test]
fn syntax_styles_map_by_name() {
    let syntax = BTreeMap::from([
        (
            "keyword".to_owned(),
            querion_config::SyntaxStyle::from(Color::rgba(1, 2, 3, 4)),
        ),
        (
            "constant".to_owned(),
            querion_config::SyntaxStyle {
                color: None,
                bold: true,
                italic: true,
            },
        ),
    ]);
    let theme = theme(&Colors::default(), &syntax);
    assert_eq!(
        theme.syntax_style("keyword.control"),
        Some(querion_ui::SyntaxStyle::from(Rgba::new(1, 2, 3, 4)))
    );
    assert_eq!(
        theme.syntax_style("constant"),
        Some(querion_ui::SyntaxStyle {
            color: None,
            bold: true,
            italic: true,
        })
    );
    assert_eq!(theme.syntax.len(), 2);
}

#[test]
fn each_color_maps_to_its_theme_field() {
    let colors = Colors {
        background: Color::rgba(1, 0, 0, 1),
        foreground: Color::rgba(2, 0, 0, 2),
        current_line: Color::rgba(3, 0, 0, 3),
        selection: Color::rgba(4, 0, 0, 4),
        search_hit: Color::rgba(9, 0, 0, 9),
        cursor: Color::rgba(5, 0, 0, 5),
        secondary_cursor: Color::rgba(6, 0, 0, 6),
        status_background: Color::rgba(7, 0, 0, 7),
        status_foreground: Color::rgba(8, 0, 0, 8),
        status_inactive_foreground: Color::rgba(16, 0, 0, 16),
        separator: Color::rgba(17, 0, 0, 17),
        border: Color::rgba(66, 0, 0, 66),
        error: Color::rgba(10, 0, 0, 10),
        warning: Color::rgba(11, 0, 0, 11),
        info: Color::rgba(12, 0, 0, 12),
        hint: Color::rgba(13, 0, 0, 13),
        picker_background: Color::rgba(14, 0, 0, 14),
        picker_match: Color::rgba(15, 0, 0, 15),
        gutter_background: Color::rgba(65, 0, 0, 65),
        line_number: Color::rgba(18, 0, 0, 18),
        line_number_current: Color::rgba(19, 0, 0, 19),
        scrollbar: Color::rgba(21, 0, 0, 21),
        scrollbar_focused: Color::rgba(22, 0, 0, 22),
        scrollbar_hit: Color::rgba(23, 0, 0, 23),
        popup_background: Color::rgba(24, 0, 0, 24),
        panel_background: Color::rgba(32, 0, 0, 32),
        file_icon: Color::rgba(67, 0, 0, 67),
        file_icon_config: Color::rgba(68, 0, 0, 68),
        file_icon_json: Color::rgba(69, 0, 0, 69),
        grid_changed: Color::rgba(70, 0, 0, 70),
        grid_added: Color::rgba(71, 0, 0, 71),
        grid_deleted: Color::rgba(72, 0, 0, 72),
    };
    assert_eq!(
        theme(&colors, &BTreeMap::new()),
        Theme {
            background: Rgba::new(1, 0, 0, 1),
            foreground: Rgba::new(2, 0, 0, 2),
            current_line: Rgba::new(3, 0, 0, 3),
            selection: Rgba::new(4, 0, 0, 4),
            search_hit: Rgba::new(9, 0, 0, 9),
            cursor: Rgba::new(5, 0, 0, 5),
            secondary_cursor: Rgba::new(6, 0, 0, 6),
            status_background: Rgba::new(7, 0, 0, 7),
            status_foreground: Rgba::new(8, 0, 0, 8),
            status_inactive_foreground: Rgba::new(16, 0, 0, 16),
            separator: Rgba::new(17, 0, 0, 17),
            border: Rgba::new(66, 0, 0, 66),
            error: Rgba::new(10, 0, 0, 10),
            warning: Rgba::new(11, 0, 0, 11),
            info: Rgba::new(12, 0, 0, 12),
            hint: Rgba::new(13, 0, 0, 13),
            picker_background: Rgba::new(14, 0, 0, 14),
            picker_match: Rgba::new(15, 0, 0, 15),
            gutter_background: Rgba::new(65, 0, 0, 65),
            line_number: Rgba::new(18, 0, 0, 18),
            line_number_current: Rgba::new(19, 0, 0, 19),
            scrollbar: Rgba::new(21, 0, 0, 21),
            scrollbar_focused: Rgba::new(22, 0, 0, 22),
            scrollbar_hit: Rgba::new(23, 0, 0, 23),
            popup_background: Rgba::new(24, 0, 0, 24),
            panel_background: Rgba::new(32, 0, 0, 32),
            grid_changed: Rgba::new(70, 0, 0, 70),
            grid_added: Rgba::new(71, 0, 0, 71),
            grid_deleted: Rgba::new(72, 0, 0, 72),
            file_icons: std::array::from_fn(|n| {
                let n = u8::try_from(n).map_or(0, |n| n + 67);
                Rgba::new(n, 0, 0, n)
            }),
            syntax: BTreeMap::new(),
        }
    );
}

#[test]
fn a_file_on_the_command_line_is_opened_instead_of_the_dashboard() {
    let editor = Editor::with_builtin_commands();
    let keymap = crate::config_files::builtin_keymap(editor.registry());
    let path = PathBuf::from("/tmp/a.txt");
    let (mut editor, _) = start_editor(editor, keymap, Theme::default(), Some(path.clone()), None);
    assert_eq!(editor.focused_document().text().len_chars(), 0);
    assert_eq!(
        editor.take_requests(),
        [Request::Open {
            path,
            place: Place::Focused
        }]
    );
}

#[test]
fn a_bare_start_shows_the_dashboard_over_an_empty_scratch() {
    let editor = Editor::with_builtin_commands();
    let keymap = crate::config_files::builtin_keymap(editor.registry());
    let (mut editor, compositor) = start_editor(editor, keymap, Theme::default(), None, None);
    assert!(editor.dashboard().is_some());
    assert_eq!(editor.take_requests(), Vec::new());
    assert_eq!(compositor.theme(), &Theme::default());
    assert!(!editor.keymap().is_empty());
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(editor.layout().leaves(), [editor.focused()]);
    let document = editor.focused_document();
    assert!(document.path().is_none());
    assert_eq!(document.text().len_chars(), 0);
}

fn saved_workspace(path: &str) -> Workspace {
    let mut saved = Editor::with_builtin_commands();
    saved.set_working_dir(PathBuf::from("/p"));
    saved.open_file(
        PathBuf::from(path),
        querion_editor::FileText::new(Rope::from_str("a\n")),
        Place::Focused,
    );
    saved.session().unwrap_or_else(|| panic!("no workspace"))
}

#[test]
fn a_workspace_is_restored_instead_of_the_dashboard() {
    let editor = Editor::with_builtin_commands();
    let keymap = crate::config_files::builtin_keymap(editor.registry());
    let workspace = saved_workspace("/p/a.txt");
    let (mut editor, _) = start_editor(editor, keymap, Theme::default(), None, Some(workspace));
    assert!(editor.is_restoring());
    assert_eq!(editor.focused_document().text().len_chars(), 0);
    assert_eq!(
        editor.take_requests(),
        [Request::Open {
            path: PathBuf::from("/p/a.txt"),
            place: Place::Restored
        }]
    );
}

#[test]
fn a_file_on_the_command_line_wins_over_the_workspace() {
    let editor = Editor::with_builtin_commands();
    let keymap = crate::config_files::builtin_keymap(editor.registry());
    let workspace = saved_workspace("/p/a.txt");
    let path = PathBuf::from("/tmp/b.txt");
    let (mut editor, _) = start_editor(
        editor,
        keymap,
        Theme::default(),
        Some(path.clone()),
        Some(workspace),
    );
    assert!(!editor.is_restoring());
    assert_eq!(
        editor.take_requests(),
        [Request::Open {
            path,
            place: Place::Focused
        }]
    );
}

#[test]
fn a_file_or_a_workspace_shows_no_dashboard() {
    let editor = Editor::with_builtin_commands();
    let keymap = crate::config_files::builtin_keymap(editor.registry());
    let path = PathBuf::from("/tmp/a.txt");
    let (editor, _) = start_editor(editor, keymap, Theme::default(), Some(path), None);
    assert!(editor.dashboard().is_none());
    let editor = Editor::with_builtin_commands();
    let keymap = crate::config_files::builtin_keymap(editor.registry());
    let workspace = saved_workspace("/p/a.txt");
    let (mut editor, _) = start_editor(editor, keymap, Theme::default(), None, Some(workspace));
    assert!(editor.dashboard().is_none());
    editor.take_requests();
    editor.restore_failed(std::path::Path::new("/p/a.txt"));
    assert!(editor.dashboard().is_some());
    assert_eq!(editor.focused_document().text().len_chars(), 0);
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

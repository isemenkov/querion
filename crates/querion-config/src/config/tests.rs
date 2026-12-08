use super::*;

const FILE: &str = "/c/querion/config.toml";
const KEYS: &str = "`log-level`, `font-family`, `font-size`, `line-height`, `ligatures`, `primary-selection`, `auto-pairs`, `soft-wrap`, `mouse`, `scroll-lines`, `auto-completion`, `completion-trigger-len`, `completion-delay`, `restore-session`, `dashboard-on-last-close`, `auto-format`, `line-numbers`, `tab-bar`, `picker-hints`, `icons`, `theme`, `colors`, `panels`, `diagnostics`, `experimental`";
const COLOR_KEYS: &str = "`background`, `foreground`, `current-line`, `selection`, `search-hit`, `cursor`, `secondary-cursor`, `status-background`, `status-foreground`, `status-inactive-foreground`, `separator`, `border`, `error`, `warning`, `info`, `hint`, `picker-background`, `picker-match`, `gutter-background`, `line-number`, `line-number-current`, `scrollbar`, `scrollbar-focused`, `scrollbar-hit`, `popup-background`, `panel-background`, `file-icon`, `file-icon-config`, `file-icon-json`, `grid-changed`, `grid-added`, `grid-deleted`";

fn parse(source: &str) -> Result<UserConfig, String> {
    match UserConfig::parse(source, Path::new(FILE)) {
        Ok((user, warnings)) => {
            assert_eq!(warnings, [], "{source}");
            Ok(user)
        }
        Err(error) => Err(error.to_string()),
    }
}

const KNOWN: &[Experiment] = &[
    Experiment {
        name: "a",
        about: "A.",
    },
    Experiment {
        name: "b",
        about: "B.",
    },
];

fn parse_known(source: &str) -> Result<(Config, Vec<String>), String> {
    let below = Config {
        experimental: Experiments::none(KNOWN),
        ..Config::defaults()
    };
    UserConfig::parse_known(source, Path::new(FILE), KNOWN)
        .map(|(user, warnings)| {
            (
                user.apply(&below),
                warnings.iter().map(ToString::to_string).collect(),
            )
        })
        .map_err(|error| error.to_string())
}

fn experiments_on(names: &[&str]) -> Experiments {
    let mut experiments = Experiments::none(KNOWN);
    for name in names {
        experiments.set(name, true);
    }
    experiments
}

#[test]
fn experiments_are_off_by_default() {
    assert_eq!(Config::defaults().experimental, Experiments::default());
    let (config, warnings) = parse_known("").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(config.experimental, Experiments::none(KNOWN));
    assert_eq!(warnings, Vec::<String>::new());
    let (config, warnings) = parse_known("[experimental]\n").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(config.experimental, Experiments::none(KNOWN));
    assert_eq!(warnings, Vec::<String>::new());
}

#[test]
fn experimental_names_turn_experiments_on_and_off() {
    let (config, warnings) =
        parse_known("[experimental]\na = true\nb = false\n").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(config.experimental, experiments_on(&["a"]));
    assert!(config.experimental.is_on("a"));
    assert!(!config.experimental.is_on("b"));
    assert_eq!(warnings, Vec::<String>::new());
    let (config, _) = parse_known("experimental.b = true\n").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(config.experimental, experiments_on(&["b"]));
}

#[test]
fn unknown_experiments_are_warnings_and_the_rest_applies() {
    let source = "font-size = 20\n\n[experimental]\nz = true\na = true\ny = false\n\n[colors]\ncursor = \"#ff0000\"\n";
    let (config, warnings) = parse_known(source).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        warnings,
        [
            format!("{FILE}:4: no experimental feature named z, ignored"),
            format!("{FILE}:6: no experimental feature named y, ignored"),
        ]
    );
    assert_eq!(
        config,
        Config {
            font: Font {
                size: 20.0,
                ..Config::defaults().font
            },
            colors: Colors {
                cursor: Color::rgb(0xff, 0, 0),
                ..Colors::default()
            },
            experimental: experiments_on(&["a"]),
            ..Config::defaults()
        }
    );
}

#[test]
fn parse_checks_names_against_the_known_list() {
    let name = "no_such_experiment";
    assert!(EXPERIMENTS.iter().all(|e| e.name != name));
    let (user, warnings) =
        UserConfig::parse(&format!("[experimental]\n{name} = true\n"), Path::new(FILE))
            .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
        [format!(
            "{FILE}:2: no experimental feature named {name}, ignored"
        )]
    );
    assert_eq!(
        user.apply(&Config::defaults()).experimental,
        Experiments::default()
    );
}

#[test]
fn promoted_features_are_no_experiments() {
    let names = [
        "explorer", "git", "git_diff", "git_log", "hex", "ssh", "symbols",
    ];
    assert!(EXPERIMENTS.iter().all(|e| !names.contains(&e.name)));
    let source = names
        .iter()
        .fold(String::from("[experimental]\n"), |mut source, name| {
            source.push_str(name);
            source.push_str(" = true\n");
            source
        });
    let (user, warnings) =
        UserConfig::parse(&source, Path::new(FILE)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
        names
            .iter()
            .zip(2..)
            .map(|(name, line)| format!(
                "{FILE}:{line}: no experimental feature named {name}, ignored"
            ))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        user.apply(&Config::defaults()).experimental,
        Experiments::default()
    );
}

#[test]
fn experiment_values_must_be_booleans() {
    assert_eq!(
        parse_known("log-level = \"warn\"\n[experimental]\na = 1\n"),
        Err(format!(
            "{FILE}:3: experimental.a: invalid type: integer `1`, expected a boolean"
        ))
    );
    assert_eq!(
        parse_known("[experimental]\nz = \"yes\"\n"),
        Err(format!(
            "{FILE}:2: experimental.z: invalid type: string \"yes\", expected a boolean"
        ))
    );
    assert_eq!(
        parse_known("experimental = 3\n"),
        Err(format!(
            "{FILE}:1: experimental: invalid type: integer `3`, expected a map"
        ))
    );
}

#[test]
fn defaults() {
    let config = Config::defaults();
    assert_eq!(config.log_level, LogLevel::Info);
    assert_eq!(config.font.family, "JetBrains Mono");
    assert!((config.font.size - 11.5).abs() < f32::EPSILON);
    assert!(config.font.ligatures);
    assert!(config.primary_selection);
    assert!(config.editing.auto_pairs);
    assert!(config.restore_session);
    assert!(config.dashboard_on_last_close);
    assert_eq!(config.ui.line_numbers, LineNumbers::Absolute);
    assert_eq!(config.ui.tab_bar, TabBar::Multiple);
    assert_eq!(config.theme, "dark");
    assert_eq!(Config::default(), config);
}

#[test]
fn default_colors_are_dark() {
    let colors = Config::defaults().colors;
    let hex = [
        colors.background,
        colors.foreground,
        colors.current_line,
        colors.selection,
        colors.search_hit,
        colors.cursor,
        colors.secondary_cursor,
        colors.status_background,
        colors.status_foreground,
        colors.status_inactive_foreground,
        colors.separator,
        colors.border,
        colors.error,
        colors.warning,
        colors.info,
        colors.hint,
        colors.picker_background,
        colors.picker_match,
        colors.gutter_background,
        colors.line_number,
        colors.line_number_current,
        colors.scrollbar,
        colors.scrollbar_focused,
        colors.scrollbar_hit,
    ]
    .map(|color| color.to_string());
    assert_eq!(
        hex,
        [
            "#1e1f22ff",
            "#bcbec4ff",
            "#26282eff",
            "#214283ff",
            "#114957ff",
            "#5a5d63ff",
            "#43454aff",
            "#2b2d30ff",
            "#9da0a8ff",
            "#6f737aff",
            "#393b40ff",
            "#43454aff",
            "#f75464ff",
            "#f2c55cff",
            "#56a8f5ff",
            "#868a91ff",
            "#2b2d30ff",
            "#548af7ff",
            "#1e1f22ff",
            "#4b5059ff",
            "#a1a3abff",
            "#ffffff26",
            "#ffffff4d",
            "#72d6d6ff",
        ]
    );
}

#[test]
fn partial_colors_table_overrides_only_its_keys() {
    let user = parse("[colors]\ncursor = \"#F5E0DC\"\nselection = \"#11223344\"\n");
    let config = user.map(|user| user.apply(&Config::defaults()));
    assert_eq!(
        config,
        Ok(Config {
            colors: Colors {
                cursor: Color::rgb(0xf5, 0xe0, 0xdc),
                selection: Color::rgba(0x11, 0x22, 0x33, 0x44),
                ..Colors::default()
            },
            ..Config::defaults()
        })
    );
}

#[test]
fn every_color_key_sets_its_color() {
    let keys = [
        "background",
        "foreground",
        "current-line",
        "selection",
        "search-hit",
        "cursor",
        "secondary-cursor",
        "status-background",
        "status-foreground",
        "status-inactive-foreground",
        "separator",
        "border",
        "error",
        "warning",
        "info",
        "hint",
        "picker-background",
        "picker-match",
        "gutter-background",
        "line-number",
        "line-number-current",
        "scrollbar",
        "scrollbar-focused",
        "scrollbar-hit",
    ];
    let red = Color::rgb(0xff, 0, 0);
    for key in keys {
        let user = parse(&format!("colors.{key} = \"#ff0000\"\n"));
        let colors = user.map(|user| user.apply(&Config::defaults()).colors);
        let Ok(colors) = colors else {
            panic!("{key}: {colors:?}");
        };
        let fields = [
            colors.background,
            colors.foreground,
            colors.current_line,
            colors.selection,
            colors.search_hit,
            colors.cursor,
            colors.secondary_cursor,
            colors.status_background,
            colors.status_foreground,
            colors.status_inactive_foreground,
            colors.separator,
            colors.border,
            colors.error,
            colors.warning,
            colors.info,
            colors.hint,
            colors.picker_background,
            colors.picker_match,
            colors.gutter_background,
            colors.line_number,
            colors.line_number_current,
            colors.scrollbar,
            colors.scrollbar_focused,
            colors.scrollbar_hit,
        ];
        let set: Vec<_> = keys
            .iter()
            .zip(fields)
            .filter(|(_, color)| *color == red)
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(set, [key], "{key}");
    }
}

#[test]
fn empty_colors_table_changes_nothing() {
    let user = parse("[colors]\n");
    assert_eq!(
        user.map(|user| user.apply(&Config::defaults())),
        Ok(Config::defaults())
    );
}

#[test]
fn bad_color_has_line_and_key() {
    assert_eq!(
        parse("log-level = \"warn\"\n\n[colors]\ncursor = \"#12345\"\n"),
        Err(format!(
            "{FILE}:4: colors.cursor: \"#12345\" is not a color, use #rrggbb or #rrggbbaa"
        ))
    );
    assert_eq!(
        parse("colors.background = 3\n"),
        Err(format!(
            "{FILE}:1: colors.background: invalid type: integer `3`, expected a string"
        ))
    );
    assert_eq!(
        parse("[colors]\nsearch-hit = true\n"),
        Err(format!(
            "{FILE}:2: colors.search-hit: invalid type: boolean `true`, expected a string"
        ))
    );
}

#[test]
fn unknown_color_key_names_the_color_keys() {
    assert_eq!(
        parse("[colors]\ncursor = \"#123456\"\ncaret = \"#123456\"\n"),
        Err(format!(
            "{FILE}:3: colors: unknown field `caret`, expected one of {COLOR_KEYS}"
        ))
    );
}

#[test]
fn the_old_border_keys_are_unknown() {
    for key in ["picker-border", "popup-border"] {
        assert_eq!(
            parse(&format!("[colors]\n{key} = \"#123456\"\n")),
            Err(format!(
                "{FILE}:2: colors: unknown field `{key}`, expected one of {COLOR_KEYS}"
            ))
        );
    }
}

#[test]
fn colors_of_the_wrong_type_have_line_and_key() {
    assert_eq!(
        parse("colors = 3\n"),
        Err(format!(
            "{FILE}:1: colors: invalid type: integer `3`, expected struct UserColors"
        ))
    );
}

#[test]
fn font_keys_apply_over_the_defaults() {
    let user = parse("font-family = \"Iosevka\"\nfont-size = 13.5\nligatures = false\n");
    let config = user.map(|user| user.apply(&Config::defaults()));
    assert_eq!(
        config,
        Ok(Config {
            font: Font {
                family: "Iosevka".to_owned(),
                size: 13.5,
                ligatures: false,
                ..Config::defaults().font
            },
            ..Config::defaults()
        })
    );
}

#[test]
fn integer_font_size_and_both_ends_are_accepted() {
    for (text, size) in [("16", 16.0), ("6", 6.0), ("72", 72.0), ("6.0", 6.0)] {
        let user = parse(&format!("font-size = {text}\n"));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).font.size),
            Ok(size),
            "{text}"
        );
    }
}

#[test]
fn font_size_out_of_range_has_line_and_key() {
    assert_eq!(
        parse("log-level = \"warn\"\n\nfont-size = 200\n"),
        Err(format!(
            "{FILE}:3: font-size: must be between 6 and 72, got 200"
        ))
    );
    assert_eq!(
        parse("font-size = 5.5\n"),
        Err(format!(
            "{FILE}:1: font-size: must be between 6 and 72, got 5.5"
        ))
    );
    assert_eq!(
        parse("font-size = 72.5\n"),
        Err(format!(
            "{FILE}:1: font-size: must be between 6 and 72, got 72.5"
        ))
    );
}

#[test]
fn line_height_defaults_to_today_and_applies_over_it() {
    assert!((Config::defaults().font.line_height - 1.2).abs() < f32::EPSILON);
    for (text, factor) in [("1.5", 1.5), ("1", 1.0), ("2", 2.0), ("1.0", 1.0)] {
        let user = parse(&format!("line-height = {text}\n"));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).font.line_height),
            Ok(factor),
            "{text}"
        );
    }
}

#[test]
fn line_height_out_of_range_has_line_and_key() {
    assert_eq!(
        parse("font-size = 12\n\nline-height = 2.5\n"),
        Err(format!(
            "{FILE}:3: line-height: must be between 1 and 2, got 2.5"
        ))
    );
    assert_eq!(
        parse("line-height = 0.9\n"),
        Err(format!(
            "{FILE}:1: line-height: must be between 1 and 2, got 0.9"
        ))
    );
    assert_eq!(
        parse("line-height = \"tall\"\n"),
        Err(format!(
            "{FILE}:1: line-height: invalid type: string \"tall\", expected f64"
        ))
    );
}

#[test]
fn font_keys_of_the_wrong_type_have_line_and_key() {
    assert_eq!(
        parse("font-family = 3\n"),
        Err(format!(
            "{FILE}:1: font-family: invalid type: integer `3`, expected a string"
        ))
    );
    assert_eq!(
        parse("font-size = \"big\"\n"),
        Err(format!(
            "{FILE}:1: font-size: invalid type: string \"big\", expected f64"
        ))
    );
    assert_eq!(
        parse("ligatures = \"no\"\n"),
        Err(format!(
            "{FILE}:1: ligatures: invalid type: string \"no\", expected a boolean"
        ))
    );
}

#[test]
fn theme_names_a_theme_file() {
    let user = parse("theme = \"latte\"\n");
    assert_eq!(
        user.map(|user| user.apply(&Config::defaults()).theme),
        Ok("latte".to_owned())
    );
    assert_eq!(
        parse("theme = 1\n"),
        Err(format!(
            "{FILE}:1: theme: invalid type: integer `1`, expected a string"
        ))
    );
}

#[test]
fn primary_selection_can_be_turned_off() {
    let user = parse("primary-selection = false\n");
    assert_eq!(
        user.map(|user| user.apply(&Config::defaults()).primary_selection),
        Ok(false)
    );
    assert_eq!(
        parse("\nprimary-selection = \"no\"\n"),
        Err(format!(
            "{FILE}:2: primary-selection: invalid type: string \"no\", expected a boolean"
        ))
    );
}

#[test]
fn mouse_can_be_turned_off() {
    let user = parse("mouse = false\n");
    assert_eq!(
        user.map(|user| user.apply(&Config::defaults()).mouse.enabled),
        Ok(false)
    );
    assert!(Config::defaults().mouse.enabled);
    assert_eq!(
        parse("mouse = 1\n"),
        Err(format!(
            "{FILE}:1: mouse: invalid type: integer `1`, expected a boolean"
        ))
    );
}

#[test]
fn panels_keys_apply_over_the_defaults() {
    let panels = Config::defaults().panels;
    assert_eq!(
        (panels.left_size, panels.right_size, panels.bottom_size),
        (32, 40, 12)
    );
    assert_eq!(panels.database, PanelDock::Left);
    let user = parse(
        "[panels]\nleft-size = 12\nright-size = 200\nbottom-size = 3\ndatabase = \"bottom\"\n",
    );
    assert_eq!(
        user.map(|user| user.apply(&Config::defaults()).panels),
        Ok(Panels {
            left_size: 12,
            right_size: 200,
            bottom_size: 3,
            database: PanelDock::Bottom,
        })
    );
    let user = parse("[panels]\ndatabase = \"right\"\n");
    let panels = user.map(|user| user.apply(&Config::defaults()).panels);
    assert_eq!(
        panels.map(|p| (p.database, p.bottom_size)),
        Ok((PanelDock::Right, 12))
    );
}

#[test]
fn bad_panels_keys_have_line_and_key() {
    for (text, error) in [
        (
            "left-size = 11",
            "panels.left-size: must be between 12 and 200, got 11",
        ),
        (
            "right-size = 201",
            "panels.right-size: must be between 12 and 200, got 201",
        ),
        (
            "bottom-size = 2",
            "panels.bottom-size: must be between 3 and 100, got 2",
        ),
        (
            "bottom-size = 101",
            "panels.bottom-size: must be between 3 and 100, got 101",
        ),
        (
            "database = \"top\"",
            "panels.database: \"top\" is not a dock, use left, right or bottom",
        ),
    ] {
        assert_eq!(
            parse(&format!("[panels]\n{text}\n")),
            Err(format!("{FILE}:2: {error}")),
            "{text}"
        );
    }
    assert!(parse("[panels]\nsize = 3\n").is_err());
}

#[test]
fn diagnostics_thresholds_default_and_apply() {
    assert_eq!(
        Config::defaults().diagnostics,
        Diagnostics {
            cursor_line: Threshold::Warning,
            other_lines: Threshold::Off,
            end_of_line: Threshold::Warning,
        }
    );
    for (word, threshold) in THRESHOLDS {
        let user = parse(&format!(
            "[diagnostics]\ncursor-line = \"{word}\"\nother-lines = \"{word}\"\nend-of-line = \"{word}\"\n"
        ));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).diagnostics),
            Ok(Diagnostics {
                cursor_line: threshold,
                other_lines: threshold,
                end_of_line: threshold,
            }),
            "{word}"
        );
    }
    let user = parse("[diagnostics]\nother-lines = \"hint\"\n");
    assert_eq!(
        user.map(|user| user.apply(&Config::defaults()).diagnostics),
        Ok(Diagnostics {
            other_lines: Threshold::Hint,
            ..Diagnostics::default()
        })
    );
}

#[test]
fn bad_diagnostics_keys_name_the_severities() {
    assert_eq!(
        parse("[diagnostics]\ncursor-line = \"warn\"\n"),
        Err(format!(
            "{FILE}:2: diagnostics.cursor-line: \"warn\" is not a severity, use error, warning, info, hint or off"
        ))
    );
    assert!(parse("[diagnostics]\nvirtual-lines = \"error\"\n").is_err());
}

#[test]
fn file_icon_colors_take_colors_overrides() {
    let user = parse("[colors]\nfile-icon-json = \"#102030\"\n");
    let colors = user.map(|user| user.apply(&Config::defaults()).colors);
    assert_eq!(
        colors,
        Ok(Colors {
            file_icon_json: Color::rgb(0x10, 0x20, 0x30),
            ..Colors::default()
        })
    );
}

#[test]
fn scroll_lines_takes_one_to_a_hundred() {
    assert_eq!(Config::defaults().mouse.scroll_lines, 3);
    for lines in [1, 7, 100] {
        let user = parse(&format!("scroll-lines = {lines}\n"));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).mouse.scroll_lines),
            Ok(lines)
        );
    }
    for (text, got) in [("0", "0"), ("101", "101"), ("-1", "-1"), ("300", "300")] {
        assert_eq!(
            parse(&format!("\nscroll-lines = {text}\n")),
            Err(format!(
                "{FILE}:2: scroll-lines: must be between 1 and 100, got {got}"
            ))
        );
    }
    assert_eq!(
        parse("scroll-lines = 2.5\n"),
        Err(format!(
            "{FILE}:1: scroll-lines: invalid type: floating point `2.5`, expected i64"
        ))
    );
}

#[test]
fn completion_keys_have_their_ranges() {
    let defaults = Config::defaults();
    assert!(defaults.completion.auto);
    assert_eq!(
        (defaults.completion.trigger_len, defaults.completion.delay),
        (2, 250)
    );
    let user =
        parse("auto-completion = false\ncompletion-trigger-len = 10\ncompletion-delay = 0\n");
    assert_eq!(
        user.map(|user| {
            let config = user.apply(&defaults);
            (
                config.completion.auto,
                config.completion.trigger_len,
                config.completion.delay,
            )
        }),
        Ok((false, 10, 0))
    );
    assert_eq!(
        parse("completion-delay = 2000\n").map(|user| user.apply(&defaults).completion.delay),
        Ok(2000)
    );
    for (source, error) in [
        (
            "completion-trigger-len = 0",
            "completion-trigger-len: must be between 1 and 10, got 0",
        ),
        (
            "completion-trigger-len = 11",
            "completion-trigger-len: must be between 1 and 10, got 11",
        ),
        (
            "completion-delay = 2001",
            "completion-delay: must be between 0 and 2000, got 2001",
        ),
        (
            "completion-delay = -1",
            "completion-delay: must be between 0 and 2000, got -1",
        ),
    ] {
        assert_eq!(
            parse(&format!("{source}\n")),
            Err(format!("{FILE}:1: {error}"))
        );
    }
}

#[test]
fn picker_hints_can_be_turned_off() {
    let defaults = Config::defaults();
    assert!(defaults.ui.picker_hints);
    let user = parse("picker-hints = false\n");
    assert_eq!(
        user.map(|user| user.apply(&defaults).ui.picker_hints),
        Ok(false)
    );
    assert_eq!(
        parse("picker-hints = \"no\"\n"),
        Err(format!(
            "{FILE}:1: picker-hints: invalid type: string \"no\", expected a boolean"
        ))
    );
}

#[test]
fn icons_can_be_turned_off() {
    assert!(Config::defaults().ui.icons);
    assert_eq!(
        parse("").map(|user| user.apply(&Config::defaults()).ui.icons),
        Ok(true)
    );
    let off = parse("icons = false\n").map(|user| user.apply(&Config::defaults()));
    assert_eq!(off.as_ref().map(|config| config.ui.icons), Ok(false));
    let on = parse("icons = true\n").map(|user| user.apply(&Config::defaults()).ui.icons);
    assert_eq!(on, Ok(true));
    assert_eq!(
        parse("icons = 1\n"),
        Err(format!(
            "{FILE}:1: icons: invalid type: integer `1`, expected a boolean"
        ))
    );
}

#[test]
fn dashboard_on_last_close_can_be_turned_off() {
    for (text, on) in [("false", false), ("true", true)] {
        let user = parse(&format!("dashboard-on-last-close = {text}\n"));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).dashboard_on_last_close),
            Ok(on)
        );
    }
    assert_eq!(
        parse("dashboard-on-last-close = \"no\"\n"),
        Err(format!(
            "{FILE}:1: dashboard-on-last-close: invalid type: string \"no\", expected a boolean"
        ))
    );
}

#[test]
fn restore_session_can_be_turned_off() {
    let user = parse("restore-session = false\n");
    assert_eq!(
        user.map(|user| user.apply(&Config::defaults()).restore_session),
        Ok(false)
    );
    assert_eq!(
        parse("\n\nrestore-session = 1\n"),
        Err(format!(
            "{FILE}:3: restore-session: invalid type: integer `1`, expected a boolean"
        ))
    );
}

#[test]
fn every_line_numbers_value() {
    for (text, value) in LINE_NUMBERS {
        let user = parse(&format!("line-numbers = \"{text}\"\n"));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).ui.line_numbers),
            Ok(value)
        );
    }
    assert_eq!(
        parse("\nline-numbers = \"hybrid\"\n"),
        Err(format!(
            "{FILE}:2: line-numbers: \"hybrid\" is not a line number style, use absolute, relative or off"
        ))
    );
    assert_eq!(
        parse("line-numbers = false\n"),
        Err(format!(
            "{FILE}:1: line-numbers: invalid type: boolean `false`, expected a string"
        ))
    );
}

#[test]
fn every_tab_bar_value() {
    for (text, value) in TAB_BARS {
        let user = parse(&format!("tab-bar = \"{text}\"\n"));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).ui.tab_bar),
            Ok(value)
        );
    }
    assert_eq!(
        parse("log-level = \"warn\"\ntab-bar = \"Always\"\n"),
        Err(format!(
            "{FILE}:2: tab-bar: \"Always\" is not a tab bar mode, use multiple, always or never"
        ))
    );
}

#[test]
fn auto_format_is_off_until_turned_on() {
    assert!(!Config::defaults().editing.auto_format);
    let user = parse("auto-format = true\n");
    assert_eq!(
        user.map(|user| user.apply(&Config::defaults()).editing.auto_format),
        Ok(true)
    );
    assert_eq!(
        parse("auto-format = 1\n"),
        Err(format!(
            "{FILE}:1: auto-format: invalid type: integer `1`, expected a boolean"
        ))
    );
}

#[test]
fn soft_wrap_is_off_until_turned_on() {
    assert!(!Config::defaults().editing.soft_wrap);
    for (text, on) in [("false", false), ("true", true)] {
        let user = parse(&format!("soft-wrap = {text}\n"));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).editing.soft_wrap),
            Ok(on)
        );
    }
    assert_eq!(
        parse("soft-wrap = 1\n"),
        Err(format!(
            "{FILE}:1: soft-wrap: invalid type: integer `1`, expected a boolean"
        ))
    );
}

#[test]
fn retired_keys_warn_and_the_rest_applies() {
    use std::fmt::Write as _;

    let mut source = String::from("font-size = 14\n");
    for key in RETIRED[0].1 {
        let _ = writeln!(source, "{key} = true");
    }
    source.push_str("[panels]\nproblems = \"left\"\nlocations = 3\npreview-panel-selection = false\ndatabase = \"right\"\n");
    source.push_str("[colors]\ncursor = \"#102030\"\n");
    for key in RETIRED_COLORS {
        let _ = writeln!(source, "{key} = \"#ffffff\"");
    }
    let (user, warnings) =
        UserConfig::parse(&source, Path::new(FILE)).unwrap_or_else(|e| panic!("{e}"));
    let config = user.apply(&Config::defaults());
    assert!((config.font.size - 14.0).abs() < f32::EPSILON);
    assert_eq!(config.panels.database, PanelDock::Right);
    assert_eq!(config.colors.cursor, Color::rgb(0x10, 0x20, 0x30));
    let mut expected = Vec::new();
    let mut line = 2;
    for key in RETIRED[0].1 {
        expected.push(format!("{FILE}:{line}: {key} is no longer used, ignored"));
        line += 1;
    }
    line += 1;
    for key in ["problems", "locations", "preview-panel-selection"] {
        expected.push(format!(
            "{FILE}:{line}: panels.{key} is no longer used, ignored"
        ));
        line += 1;
    }
    line += 3;
    for key in RETIRED_COLORS {
        expected.push(format!(
            "{FILE}:{line}: colors.{key} is no longer used, ignored"
        ));
        line += 1;
    }
    assert_eq!(
        warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        UserConfig::parse("colors.mark = \"#ffffff\"\n", Path::new(FILE))
            .map(|(_, warnings)| warnings.iter().map(ToString::to_string).collect::<Vec<_>>()),
        Ok(vec![format!(
            "{FILE}:1: colors.mark is no longer used, ignored"
        )])
    );
    assert_eq!(
        parse("breadcrumbs = 1\nfont-size = 1\n").map(|_| ()),
        Err(format!(
            "{FILE}:2: font-size: must be between 6 and 72, got 1"
        ))
    );
}

#[test]
fn auto_pairs_can_be_turned_off() {
    for (text, on) in [("false", false), ("true", true)] {
        let user = parse(&format!("auto-pairs = {text}\n"));
        assert_eq!(
            user.map(|user| user.apply(&Config::defaults()).editing.auto_pairs),
            Ok(on)
        );
    }
    assert_eq!(
        parse("auto-pairs = \"no\"\n"),
        Err(format!(
            "{FILE}:1: auto-pairs: invalid type: string \"no\", expected a boolean"
        ))
    );
}

#[test]
fn empty_file_changes_nothing() {
    assert_eq!(parse(""), Ok(UserConfig::default()));
    assert_eq!(parse("# nothing\n\n"), Ok(UserConfig::default()));
    assert_eq!(
        UserConfig::default().apply(&Config::defaults()),
        Config::defaults()
    );
}

#[test]
fn every_log_level() {
    for (text, level) in LEVELS {
        let user = parse(&format!("log-level = \"{text}\"\n"));
        assert_eq!(
            user,
            Ok(UserConfig {
                log_level: Some(level),
                ..UserConfig::default()
            })
        );
        let applied = user.map(|u| u.apply(&Config::defaults()).log_level);
        assert_eq!(applied, Ok(level));
    }
}

#[test]
fn unknown_key_has_line_and_key() {
    assert_eq!(
        parse("log-level = \"warn\"\n\ncolour = \"red\"\n"),
        Err(format!(
            "{FILE}:3: unknown field `colour`, expected one of {KEYS}"
        ))
    );
}

#[test]
fn wrong_type_has_line_and_key() {
    assert_eq!(
        parse("\nlog-level = 3\n"),
        Err(format!(
            "{FILE}:2: log-level: invalid type: integer `3`, expected a string"
        ))
    );
}

#[test]
fn bad_level_has_line_and_key() {
    assert_eq!(
        parse("log-level = \"loud\"\n"),
        Err(format!(
            "{FILE}:1: log-level: \"loud\" is not a log level, use off, error, warn, info, debug or trace"
        ))
    );
}

#[test]
fn level_is_lower_case() {
    assert_eq!(
        parse("log-level = \"Info\"\n"),
        Err(format!(
            "{FILE}:1: log-level: \"Info\" is not a log level, use off, error, warn, info, debug or trace"
        ))
    );
}

#[test]
fn unknown_table_is_an_unknown_key() {
    let error = parse("[ui]\nfont = \"x\"\n");
    assert_eq!(
        error,
        Err(format!(
            "{FILE}:1: unknown field `ui`, expected one of {KEYS}"
        ))
    );
}

#[test]
fn syntax_error_has_line() {
    assert_eq!(
        parse("log-level = \"warn\"\nlog-level =\n"),
        Err(format!(
            "{FILE}:2: string values must be quoted, expected literal string"
        ))
    );
}

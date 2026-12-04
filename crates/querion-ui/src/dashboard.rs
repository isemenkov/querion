use querion_core::RopeSlice;
use querion_core::grapheme::{snap_to_grapheme_next, snap_to_grapheme_prev};
use querion_editor::{CurrentProject, Dashboard, DashboardAction, DashboardRow, Editor};
use querion_render::{ColorSpan, Face, ImageDraw, Layer, Rect, TextRun, TextSystem};

use crate::component::{Component, Frame, Over, Size, is_empty, push_clipped};
use crate::hit::{Hit, contains};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};

const VERSION: &str = concat!("Querion ", env!("CARGO_PKG_VERSION"));
const HEADING: &str = "Recent projects";
const GAP: &str = "  ";
const LOGO_LINES: usize = 16;
const LOGO_SHARE: f32 = 0.35;
/// Fewer lines than this leave the logo out.
const LOGO_MIN_LINES: usize = 24;
/// Cells the selection reaches past the rows on each side.
const MARGIN: usize = 1;

/// The dashboard over the panes, centred in their area on the window's
/// background: the logo when the area has `LOGO_MIN_LINES` lines (at
/// most `LOGO_LINES` and `LOGO_SHARE` of them; its space kept while the
/// image is not there yet), the version, the open project with its
/// branch in `git-branch` when there is one (a remote Querion's connection
/// until its project is known, why there is none in `diagnostic-error`),
/// the menu, then the recent
/// projects under a heading, each after the folder icon, or the remote
/// icon for one on an ssh host, with icons on. A row is its key in
/// `picker-match`, its label and its keys in the status text color; the
/// selected row lies on the selection color. Lines that do not fit are
/// cut from the bottom, a label too long for the window from the left
/// after a `…`, a remote one after its `ssh://` authority; the project
/// line drops its branch first.
#[derive(Debug, Default, Clone, Copy)]
pub struct DashboardBox;

/// Where the parts go in an area, in lines from the top of the content.
#[derive(Debug, Clone, PartialEq)]
struct Plan {
    /// The logo's box, centred in a whole number of lines.
    logo: Option<LogoRect>,
    version_y: f32,
    /// The project line's y, when there is a project.
    project_y: Option<f32>,
    /// The rows' text column and the y of the first row line.
    x: f32,
    rows_y: f32,
    /// Row lines that fit: the menu rows, then a blank line, the heading
    /// and the project rows when there are projects.
    lines: usize,
    /// The cells a label is drawn in and those of the keys column.
    label_cells: usize,
    keys_cells: usize,
    width: f32,
    /// The cells a line has, the selection's margins left out.
    room: usize,
}

/// The lines the logo takes in an area `fit` lines high; 0 leaves it out.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn logo_lines(fit: usize) -> usize {
    if fit >= LOGO_MIN_LINES {
        LOGO_LINES.min((fit as f32 * LOGO_SHARE).floor() as usize)
    } else {
        0
    }
}

/// Where the logo is drawn: `rect` in logical pixels on whole physical
/// pixels, `size` its width and height in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LogoRect {
    rect: Rect,
    size: (u32, u32),
}

/// The logo in `lines` lines from `top`, as high as they are in whole
/// physical pixels unless the area is too narrow for its aspect, its
/// edges on physical pixels so a copy of `size` is drawn 1:1.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn logo_rect(area: Rect, top: f32, lines: usize, frame: &Frame<'_>) -> LogoRect {
    let scale = if frame.scale > 0.0 { frame.scale } else { 1.0 };
    let (source_width, source_height) = frame.logo_source.unwrap_or((1, 1));
    let aspect = f64::from(source_width) / f64::from(source_height.max(1));
    let box_height = lines as f32 * frame.line_height;
    let mut height = (f64::from(box_height * scale).round()).max(1.0);
    let mut width = (height * aspect).round().max(1.0);
    let room = f64::from(area.width * scale).floor().max(1.0);
    if width > room {
        width = room;
        height = (width / aspect).round().max(1.0);
    }
    let (width, height) = (width as f32, height as f32);
    let x = ((area.x + (area.width - width / scale) / 2.0) * scale).floor();
    let y = ((top + (box_height - height / scale) / 2.0) * scale).round();
    LogoRect {
        rect: Rect::new(x / scale, y / scale, width / scale, height / scale),
        size: (width as u32, height as u32),
    }
}

/// A line of the rows' block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Row(usize),
    Blank,
    Heading,
}

fn block(dashboard: &Dashboard) -> Vec<Line> {
    let menu = dashboard.menu().len();
    let mut lines: Vec<Line> = (0..menu).map(Line::Row).collect();
    if !dashboard.projects().is_empty() {
        lines.push(Line::Blank);
        lines.push(Line::Heading);
        lines.extend((menu..dashboard.rows().len()).map(Line::Row));
    }
    lines
}

impl DashboardBox {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn plan(dashboard: &Dashboard, project: bool, area: Rect, frame: &Frame<'_>) -> Option<Plan> {
        let line_height = frame.line_height;
        if is_empty(area) || line_height <= 0.0 {
            return None;
        }
        let fit = (area.height / line_height).floor() as usize;
        let logo_lines = logo_lines(fit);
        let block = block(dashboard);
        let head = if logo_lines > 0 { logo_lines + 1 } else { 0 };
        let above = head + 2 + usize::from(project);
        let total = above + block.len();
        let top = area.y + (fit.saturating_sub(total) / 2) as f32 * line_height;
        let logo = (logo_lines > 0).then(|| logo_rect(area, top, logo_lines, frame));
        let version_y = top + head as f32 * line_height;
        let project_y = project.then_some(version_y + line_height);
        let rows_y = top + above as f32 * line_height;
        let lines = block.len().min(fit.saturating_sub(above));
        let keys_cells = dashboard
            .rows()
            .iter()
            .map(|row| row.keys.chars().count())
            .max()
            .unwrap_or(0);
        let prefix = prefix_cells(frame);
        let longest = dashboard
            .menu()
            .iter()
            .map(|row| row.label.chars().count())
            .chain(
                dashboard
                    .projects()
                    .iter()
                    .map(|row| prefix + row.label.chars().count()),
            )
            .chain([HEADING.chars().count()])
            .max()
            .unwrap_or(0);
        let fixed = 1 + 2 * GAP.len() + keys_cells;
        let room = if frame.cell_width > 0.0 {
            ((area.width / frame.cell_width).floor() as usize).saturating_sub(2 * MARGIN)
        } else {
            usize::MAX
        };
        let label_cells = longest.min(room.saturating_sub(fixed)).max(1);
        let cells = fixed + label_cells;
        let width = cells as f32 * frame.cell_width;
        let x = area.x + ((area.width - width) / 2.0).max(0.0).floor();
        Some(Plan {
            logo,
            version_y,
            project_y,
            x,
            rows_y,
            lines,
            label_cells,
            keys_cells,
            width,
            room,
        })
    }

    /// The box a row's selection fills, before clipping.
    #[allow(clippy::cast_precision_loss)]
    fn row_rect(plan: &Plan, line: usize, frame: &Frame<'_>) -> Rect {
        let margin = MARGIN as f32 * frame.cell_width;
        Rect::new(
            plan.x - margin,
            plan.rows_y + line as f32 * frame.line_height,
            plan.width + 2.0 * margin,
            frame.line_height,
        )
    }

    fn row_text(
        row: &DashboardRow,
        project: bool,
        plan: &Plan,
        frame: &Frame<'_>,
    ) -> (String, Vec<ColorSpan>) {
        let mut text = String::new();
        text.push(row.key);
        let mut spans = vec![ColorSpan {
            bytes: 0..text.len(),
            color: frame.theme.picker_match,
            face: Face::Regular,
        }];
        text.push_str(GAP);
        let prefix_cells = if project && plan.label_cells > prefix_cells(frame) {
            prefix_cells(frame)
        } else {
            0
        };
        let remote = matches!(&row.action, DashboardAction::Project(at) if at.is_remote());
        if prefix_cells > 0 {
            let icon = if remote { Icon::Remote } else { Icon::Project };
            text.push_str(icon.show(true));
            text.push(' ');
        }
        let cells = plan.label_cells - prefix_cells;
        let label = if remote {
            cut_target(&row.label, cells)
        } else {
            cut_left(&row.label, cells)
        };
        let len = prefix_cells + label.chars().count();
        text.push_str(&label);
        if !row.keys.is_empty() {
            text.extend(std::iter::repeat_n(
                ' ',
                plan.label_cells.saturating_sub(len),
            ));
            text.push_str(GAP);
            let start = text.len();
            text.push_str(&row.keys);
            spans.push(ColorSpan {
                bytes: start..text.len(),
                color: frame.theme.status_foreground,
                face: Face::Regular,
            });
        }
        (text, spans)
    }
}

impl Component for DashboardBox {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Overlay(Over::Panes)
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(dashboard) = editor.dashboard() else {
            return;
        };
        let Some(plan) = Self::plan(dashboard, has_project(editor), area, frame) else {
            return;
        };
        lines.push(0, VERSION);
        if let Some((text, failed)) = editor.connection_line() {
            let text = cut_right(&text, plan.room);
            let spans = [ColorSpan {
                bytes: 0..text.len(),
                color: if failed {
                    frame.theme.error
                } else {
                    frame.theme.status_foreground
                },
                face: Face::Regular,
            }];
            lines.push_colored(1, RopeSlice::from(text.as_str()), spans);
        } else if let Some(project) = &editor.current_project() {
            let (text, spans) = project_text(project, plan.room, frame);
            lines.push_colored(1, RopeSlice::from(text.as_str()), spans);
        }
        let skip = first_row(&plan);
        for (n, line) in block(dashboard).into_iter().take(plan.lines).enumerate() {
            match line {
                Line::Row(row) => {
                    let project = row >= dashboard.menu().len();
                    let (text, spans) =
                        Self::row_text(&dashboard.rows()[row], project, &plan, frame);
                    lines.push_colored(n + skip, RopeSlice::from(text.as_str()), spans);
                }
                Line::Blank => lines.push(n + skip, ""),
                Line::Heading => {
                    let spans = [ColorSpan {
                        bytes: 0..HEADING.len(),
                        color: frame.theme.status_foreground,
                        face: Face::Regular,
                    }];
                    lines.push_colored(n + skip, RopeSlice::from(HEADING), spans);
                }
            }
        }
    }

    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let Some(dashboard) = editor.dashboard() else {
            return;
        };
        let project = has_project(editor);
        let Some(plan) = Self::plan(dashboard, project, area, frame) else {
            return;
        };
        push_clipped(&mut layer.under, area, frame.theme.background, area);
        if let (Some(logo), Some(image)) = (plan.logo, frame.logo) {
            layer.images.push(ImageDraw {
                image,
                rect: logo.rect,
            });
        }
        let first = shaped.lines().start;
        let Some(version) = shaped.get(0) else {
            return;
        };
        let version_x = area.x + ((area.width - version.width()) / 2.0).max(0.0).floor();
        layer.text.push(TextRun {
            lines: first..first + 1,
            origin: (version_x, plan.version_y),
            clip: area,
            color: frame.theme.foreground,
        });
        if let (Some(y), Some(line)) = (plan.project_y, shaped.get(1)) {
            let x = area.x + ((area.width - line.width()) / 2.0).max(0.0).floor();
            layer.text.push(TextRun {
                lines: first + 1..first + 2,
                origin: (x, y),
                clip: area,
                color: frame.theme.foreground,
            });
        }
        if let Some(line) = block(dashboard)
            .iter()
            .take(plan.lines)
            .position(|&line| line == Line::Row(dashboard.selected()))
        {
            push_clipped(
                &mut layer.under,
                Self::row_rect(&plan, line, frame),
                frame.theme.selection,
                area,
            );
        }
        let skip = first_row(&plan);
        if shaped.len() > skip {
            layer.text.push(TextRun {
                lines: first + skip..first + shaped.len(),
                origin: (plan.x, plan.rows_y),
                clip: area,
                color: frame.theme.foreground,
            });
        }
    }

    fn logo_size(&self, editor: &Editor, area: Rect, frame: &Frame<'_>) -> Option<(u32, u32)> {
        let dashboard = editor.dashboard()?;
        Self::plan(dashboard, has_project(editor), area, frame)?
            .logo
            .map(|logo| logo.size)
    }

    fn hit(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        _text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        let dashboard = editor.dashboard()?;
        if !contains(area, point) {
            return None;
        }
        let project = has_project(editor);
        let row = Self::plan(dashboard, project, area, frame).and_then(|plan| {
            block(dashboard)
                .into_iter()
                .take(plan.lines)
                .enumerate()
                .find_map(|(n, line)| match line {
                    Line::Row(row) if contains(Self::row_rect(&plan, n, frame), point) => Some(row),
                    Line::Row(_) | Line::Blank | Line::Heading => None,
                })
        });
        Some(Hit::Dashboard { row })
    }
}

/// Whether the project line is there: a project, or a remote Querion's
/// connection until its project is known.
fn has_project(editor: &Editor) -> bool {
    editor.connection_line().is_some() || editor.current_project().is_some()
}

/// The shaped line the rows start at: after the version and the project
/// line when there is one.
fn first_row(plan: &Plan) -> usize {
    if plan.project_y.is_some() { 2 } else { 1 }
}

/// The project line in at most `cells` chars: the folder icon, the root
/// and, when it fits, the branch after its icon. Too long without the
/// branch, the root is cut from the left after a `…`.
fn project_text(
    project: &CurrentProject,
    cells: usize,
    frame: &Frame<'_>,
) -> (String, Vec<ColorSpan>) {
    let icons = frame.options.icons;
    let prefix = prefix_cells(frame);
    let path = project.label.chars().count();
    let branch = project
        .head
        .as_ref()
        .map(|head| {
            let mut text = String::new();
            if icons {
                text.push_str(Icon::Branch.show(true));
                text.push(' ');
            }
            text.push_str(&head.label());
            text
        })
        .filter(|branch| prefix + path + GAP.len() + branch.chars().count() <= cells);
    let mut text = String::new();
    if icons {
        text.push_str(Icon::Project.show(true));
        text.push(' ');
    }
    text.push_str(&cut_left(
        &project.label,
        cells.saturating_sub(prefix).max(1),
    ));
    let mut spans = Vec::new();
    if let Some(branch) = branch {
        text.push_str(GAP);
        let start = text.len();
        text.push_str(&branch);
        spans.push(ColorSpan {
            bytes: start..text.len(),
            color: frame.theme.git_branch,
            face: Face::Regular,
        });
    }
    (text, spans)
}

/// The cells before a project's path: the folder icon and a space with
/// icons on, none with them off.
const fn prefix_cells(frame: &Frame<'_>) -> usize {
    if frame.options.icons { 2 } else { 0 }
}

/// `text` in at most `cells` chars, cut at the left after a `…`.
fn cut_left(text: &str, cells: usize) -> String {
    let len = text.chars().count();
    if len <= cells {
        return text.to_owned();
    }
    if cells <= 1 {
        return "…".to_owned();
    }
    let cut = snap_to_grapheme_next(RopeSlice::from(text), len - (cells - 1));
    let rest: String = text.chars().skip(cut).collect();
    format!("…{rest}")
}

/// `text` in at most `cells` chars, cut at the right before a `…`.
fn cut_right(text: &str, cells: usize) -> String {
    let len = text.chars().count();
    if len <= cells {
        return text.to_owned();
    }
    let kept = snap_to_grapheme_prev(RopeSlice::from(text), cells.saturating_sub(1));
    let mut shown: String = text.chars().take(kept).collect();
    shown.push('…');
    shown
}

/// An `ssh://` target in at most `cells` chars: its authority and the
/// `/` after it kept and the path cut from the left after a `…`, or the
/// whole cut so when the authority leaves no room.
fn cut_target(text: &str, cells: usize) -> String {
    let len = text.chars().count();
    if len <= cells {
        return text.to_owned();
    }
    let scheme = "ssh://";
    let head = text
        .strip_prefix(scheme)
        .and_then(|rest| rest.find('/'))
        .map(|slash| scheme.len() + slash + 1);
    match head {
        Some(head) if text[..head].chars().count() < cells => {
            let kept = text[..head].chars().count();
            format!("{}{}", &text[..head], cut_left(&text[head..], cells - kept))
        }
        _ => cut_left(text, cells),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use querion_editor::ProjectAt;

    use super::*;
    use crate::theme::Theme;

    fn frame(theme: &Theme, icons: bool) -> Frame<'_> {
        Frame {
            size: (800.0, 600.0),
            line_height: 20.0,
            cell_width: 10.0,
            cursor_visible: true,
            theme,
            options: crate::component::Options {
                icons,
                ..crate::component::Options::default()
            },
            places: crate::component::Places::default(),
            logo: None,
            logo_source: None,
            spinner: 0,
            scale: 1.0,
        }
    }

    fn row(label: &str, at: ProjectAt) -> DashboardRow {
        DashboardRow {
            key: '1',
            label: label.to_owned(),
            keys: String::new(),
            action: DashboardAction::Project(at),
        }
    }

    fn drawn(row: &DashboardRow, label_cells: usize, icons: bool) -> String {
        let theme = Theme::default();
        let frame = frame(&theme, icons);
        let plan = Plan {
            logo: None,
            version_y: 0.0,
            project_y: None,
            x: 0.0,
            rows_y: 0.0,
            lines: 1,
            label_cells,
            keys_cells: 0,
            width: 0.0,
            room: 80,
        };
        DashboardBox::row_text(row, true, &plan, &frame).0
    }

    #[test]
    fn a_remote_row_has_the_remote_icon_and_keeps_its_host_when_narrow() {
        let remote = row(
            "ssh://box/srv/x/app",
            ProjectAt::remote("ssh://box".to_owned(), PathBuf::from("/srv/x/app")),
        );
        assert_eq!(drawn(&remote, 21, true), "1  \u{eb3a} ssh://box/srv/x/app");
        assert_eq!(drawn(&remote, 17, true), "1  \u{eb3a} ssh://box/…/app");
        assert_eq!(drawn(&remote, 19, false), "1  ssh://box/srv/x/app");
        let local = row("/srv/x/app", ProjectAt::local(PathBuf::from("/srv/x/app")));
        assert_eq!(drawn(&local, 12, true), "1  \u{ea83} /srv/x/app");
        assert_eq!(drawn(&local, 8, true), "1  \u{ea83} …x/app");
    }

    #[test]
    fn a_remote_label_keeps_its_authority() {
        assert_eq!(cut_target("ssh://box/srv/x/app", 19), "ssh://box/srv/x/app");
        assert_eq!(cut_target("ssh://box/srv/x/app", 15), "ssh://box/…/app");
        assert_eq!(cut_target("ssh://box/srv/x/app", 11), "ssh://box/…");
        assert_eq!(cut_target("ssh://box/srv/x/app", 10), "…srv/x/app");
        assert_eq!(cut_target("ssh://box", 5), "…/box");
    }

    #[test]
    fn the_logo_takes_a_share_of_the_lines_up_to_sixteen() {
        assert_eq!(logo_lines(23), 0);
        assert_eq!(logo_lines(24), 8);
        assert_eq!(logo_lines(32), 11);
        assert_eq!(logo_lines(46), 16);
        assert_eq!(logo_lines(200), 16);
    }

    #[test]
    #[allow(
        clippy::cast_possible_wrap,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn the_logo_lies_on_whole_physical_pixels_with_the_art_aspect() {
        let theme = Theme::default();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let frame = Frame {
                scale,
                line_height: 19.3,
                logo_source: Some((1228, 1281)),
                ..frame(&theme, false)
            };
            let area = Rect::new(13.4, 7.7, 801.3, 655.0);
            let logo = logo_rect(area, 21.1, 16, &frame);
            let (width, height) = logo.size;
            assert_eq!(height, (16.0 * 19.3 * scale).round() as u32, "{scale}");
            let [left, top, right, bottom] = logo.rect.to_physical(scale);
            assert_eq!((right - left, bottom - top), (width as i32, height as i32));
            for edge in [logo.rect.x, logo.rect.y] {
                let physical = edge * scale;
                assert!(
                    (physical - physical.round()).abs() < 1e-3,
                    "{edge} at {scale}"
                );
            }
            let aspect = f64::from(width) / f64::from(height);
            assert!(
                (aspect - 1228.0 / 1281.0).abs() < 1.0 / f64::from(height),
                "{aspect}"
            );
            let centre = logo.rect.x + logo.rect.width / 2.0;
            assert!((centre - (area.x + area.width / 2.0)).abs() <= 1.0 / scale);
        }
    }

    #[test]
    fn a_narrow_area_shrinks_the_logo_to_its_width() {
        let theme = Theme::default();
        let frame = Frame {
            scale: 1.5,
            logo_source: Some((1228, 1281)),
            ..frame(&theme, false)
        };
        let logo = logo_rect(Rect::new(0.0, 0.0, 100.3, 600.0), 0.0, 16, &frame);
        assert_eq!(logo.size, (150, 156));
    }

    #[test]
    fn labels_are_cut_at_the_left() {
        assert_eq!(cut_left("/a/b/c", 6), "/a/b/c");
        assert_eq!(cut_left("/a/b/c", 4), "…b/c");
        assert_eq!(cut_left("/a/b/c", 1), "…");
        assert_eq!(cut_left("ae\u{301}bc", 3), "…bc");
    }
}

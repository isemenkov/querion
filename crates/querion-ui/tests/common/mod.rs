use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_config::keymap::{self, KeymapFile};
use querion_config::{KeyCode, KeySequence, Languages};
use querion_core::search::{self, Query};
use querion_core::{Rope, Selection};
use querion_editor::DockSide;
use querion_editor::{
    Base, Block, BlockSource, Changes, Editor, FileText, GitHead, HIT_CAP, Hunk, Inlay,
    InlaySource, KeyPress, Keymap, Measure, Mode, ObjectId, Place, RecentProjects, Repo, Request,
    Side, ViewId,
};
use querion_render::{
    CornerAt, ImageId, Quad, Rect, Rgba, Scene, Shape, ShapedLine, TextSettings, TextSystem,
};
use querion_ui::{
    Compositor, DashboardBox, DockPane, FrameInput, Hit, Minibuffer, Options, Panes, Picker, Popup,
    TabBar, Theme, Viewport,
};

#[allow(dead_code)]
pub(crate) mod png;

pub(crate) const SIZE: (f32, f32) = (400.0, 200.0);

/// The default options with text marks and no breadcrumbs, which the
/// scenes were drawn with before icons and breadcrumbs.
pub(crate) const TEXT_MARKS: Options = Options {
    line_numbers: querion_ui::LineNumbers::Absolute,
    tab_bar: querion_ui::TabBarMode::Multiple,
    breadcrumbs: querion_ui::BreadcrumbsMode::Off,
    picker_hints: true,
    icons: false,
};

/// An editor showing its views through the panes and the minibuffer,
/// one document in one view to start with.
pub(crate) struct Case {
    pub(crate) editor: Editor,
    compositor: Compositor,
    text: TextSystem,
    size: (f32, f32),
    scale: f32,
}

impl Case {
    pub(crate) fn new(text: &str, path: Option<&str>) -> Self {
        Self::sized(text, path, SIZE)
    }

    /// Opens the document and sets the view height from the layout, so
    /// later selections scroll as in the binary.
    pub(crate) fn sized(text: &str, path: Option<&str>, size: (f32, f32)) -> Self {
        Self::themed(text, path, size, Theme::default())
    }

    pub(crate) fn themed(text: &str, path: Option<&str>, size: (f32, f32), theme: Theme) -> Self {
        let mut editor = Editor::with_builtin_commands();
        editor.set_languages(without_servers());
        Self::open(editor, text, path, size, theme)
    }

    /// As `new` with a path, so the document asks for its repository.
    pub(crate) fn git(text: &str, path: &str, theme: Theme) -> Self {
        let mut editor = Editor::with_builtin_commands();
        editor.set_languages(without_servers());
        Self::open(editor, text, Some(path), SIZE, theme)
    }

    /// As `new`, with the built-in languages and their servers: the
    /// pane has a sign column for a language with one.
    pub(crate) fn served(text: &str, path: &str) -> Self {
        Self::open(
            Editor::with_builtin_commands(),
            text,
            Some(path),
            SIZE,
            Theme::default(),
        )
    }

    fn open(
        mut editor: Editor,
        text: &str,
        path: Option<&str>,
        size: (f32, f32),
        theme: Theme,
    ) -> Self {
        let scratch = editor.focused_view().document();
        let doc = editor.open_document(Rope::from_str(text), path.map(PathBuf::from));
        editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        editor
            .close_document(scratch)
            .unwrap_or_else(|err| panic!("{err}"));
        Self::show(editor, size, theme)
    }

    /// Opens `file` as `querion` does a file from disk.
    pub(crate) fn file(file: FileText, path: &str) -> Self {
        let mut editor = Editor::with_builtin_commands();
        editor.set_languages(without_servers());
        editor.open_file(PathBuf::from(path), file, Place::Focused);
        Self::show(editor, SIZE, Theme::default())
    }

    /// An empty scratch under the dashboard listing `projects`, newest
    /// first, drawn as the binary draws it, with the picker over it.
    /// The dashboard with no project open, so without the project line.
    pub(crate) fn dashboard(size: (f32, f32), projects: &[&str]) -> Self {
        let mut editor = Editor::with_builtin_commands();
        editor.set_languages(without_servers());
        let keymap = Keymap::resolve(
            &keymap::defaults(),
            &KeymapFile::default(),
            editor.registry(),
        )
        .unwrap_or_else(|err| panic!("{err:?}"));
        editor.set_keymap(keymap);
        editor.set_directories(PathBuf::from("/w"), PathBuf::new());
        editor.set_home(Some(PathBuf::from("/home/u")));
        let mut recent = RecentProjects::default();
        for (n, root) in projects.iter().rev().enumerate() {
            recent.touch(
                querion_editor::ProjectAt::local(PathBuf::from(root)),
                n as u64,
            );
        }
        editor.seed_projects(&recent, std::collections::BTreeSet::new());
        editor.show_dashboard();
        let mut case = Self::show(editor, size, Theme::default());
        let mut compositor = Compositor::new(Theme::default());
        compositor.set_options(TEXT_MARKS);
        compositor.push(Box::new(TabBar::new()));
        compositor.push(Box::new(Panes::new()));
        compositor.push(Box::new(DashboardBox::new()));
        compositor.push(Box::new(Minibuffer::new()));
        compositor.push(Box::new(Picker::new()));
        case.compositor = compositor;
        case.resize();
        case
    }

    /// The logo held as `logo`, drawn from art of its size.
    pub(crate) fn logo(mut self, logo: Option<ImageId>) -> Self {
        self.compositor.set_logo(logo);
        self.compositor.set_logo_source(logo.map(ImageId::size));
        self
    }

    /// Logo art of `size` decoded, no copy held yet.
    pub(crate) fn logo_source(mut self, size: (u32, u32)) -> Self {
        self.compositor.set_logo_source(Some(size));
        self
    }

    /// The physical size the dashboard's logo covers.
    pub(crate) fn logo_size(&mut self) -> Option<(u32, u32)> {
        self.resize();
        let input = FrameInput {
            size: self.size,
            cursor_visible: true,
            spinner: 0,
            scale: self.scale,
        };
        self.compositor.logo_size(&self.editor, &self.text, input)
    }

    /// Code blocks off, which the scenes were drawn without before
    /// them.
    fn show(mut editor: Editor, size: (f32, f32), theme: Theme) -> Self {
        editor.set_code_blocks(false);
        let mut compositor = Compositor::new(theme);
        compositor.set_options(TEXT_MARKS);
        compositor.push(Box::new(TabBar::new()));
        compositor.push(Box::new(Panes::new()));
        compositor.push(Box::new(Minibuffer::new()));
        let text = TextSystem::bundled_only(TextSettings {
            family: "JetBrains Mono".to_owned(),
            font_size: 14.0,
            line_height: 20.0,
            tab_width: 4,
            ligatures: true,
        });
        let mut case = Self {
            editor,
            compositor,
            text,
            size,
            scale: 1.0,
        };
        case.resize();
        case
    }

    /// Gives every view the size the layout has for it, as the binary does
    /// before each frame.
    pub(crate) fn resize(&mut self) {
        self.dock_sizes();
        let (viewports, _) = self.viewports();
        for Viewport {
            view,
            rows,
            columns,
            width,
        } in viewports
        {
            self.editor
                .set_view_size(view, rows, columns)
                .unwrap_or_else(|err| panic!("{err}"));
            self.editor
                .set_view_width(view, width)
                .unwrap_or_else(|err| panic!("{err}"));
        }
    }

    pub(crate) fn select(mut self, selection: Selection) -> Self {
        let view = self.editor.focused();
        self.editor
            .set_selection(view, selection)
            .unwrap_or_else(|err| panic!("{err}"));
        self
    }

    fn dock_sizes(&mut self) {
        let input = FrameInput {
            size: self.size,
            cursor_visible: true,
            spinner: 0,
            scale: self.scale,
        };
        for (side, rows, columns) in self.compositor.dock_sizes(&self.editor, &self.text, input) {
            self.editor.set_dock_size(side, rows, columns);
        }
    }

    /// Adds the three docks, as the binary does.
    pub(crate) fn with_docks(mut self) -> Self {
        for side in [DockSide::Left, DockSide::Right, DockSide::Bottom] {
            self.compositor.push(Box::new(DockPane::new(side)));
        }
        self.resize();
        self
    }

    /// Draws lines `line_height` high, as `line-height` in
    /// `config.toml` makes the binary do, and resizes the views to it.
    /// `root` open as the project, its `HEAD` read as `head`; `None`
    /// for a root outside any repository.
    pub(crate) fn project(mut self, root: &str, head: Option<GitHead>) -> Self {
        self.editor
            .set_directories(PathBuf::from("/w"), PathBuf::from(root));
        let seq = self
            .editor
            .take_requests()
            .into_iter()
            .find_map(|request| match request {
                Request::ProjectHead { seq, .. } => Some(seq),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no project read for {root}"));
        let read = head.map(|head| {
            let repo = Repo {
                root: PathBuf::from(root),
                git_dir: Path::new(root).join(".git"),
                common_dir: Path::new(root).join(".git"),
            };
            (repo, Some(head))
        });
        assert!(self.editor.set_project_head(seq, Path::new(root), read));
        self
    }

    pub(crate) fn line_height(mut self, line_height: f32) -> Self {
        let settings = TextSettings {
            line_height,
            ..self.text.settings().clone()
        };
        self.text.set_settings(settings);
        self.resize();
        self
    }

    /// Wraps long lines, measured with this case's fonts as the binary
    /// measures them.
    pub(crate) fn wrapped(mut self) -> Self {
        let advances = std::sync::Arc::new(self.text.advances());
        let (tab, cell) = (advances.tab(), advances.cell());
        self.editor
            .set_measure(Measure::new(move |g| advances.advance(g), tab, cell));
        self.editor.set_soft_wrap(true);
        self.resize();
        self
    }

    /// Tints code blocks, as the binary does by default.
    pub(crate) fn code_blocks(mut self) -> Self {
        self.editor.set_code_blocks(true);
        self
    }

    /// Adds the picker over the panes, as the binary does.
    pub(crate) fn with_picker(mut self) -> Self {
        self.compositor.push(Box::new(Picker::new()));
        self
    }

    /// The view sizes and picker rows of this layout.
    pub(crate) fn viewports(&mut self) -> (Vec<Viewport>, Option<(usize, Option<usize>)>) {
        let input = FrameInput {
            size: self.size,
            cursor_visible: true,
            spinner: 0,
            scale: self.scale,
        };
        (
            self.compositor.viewports(&self.editor, &self.text, input),
            self.compositor.picker_rows(&self.editor, &self.text, input),
        )
    }

    /// Draws with icons, the views sized again for them.
    pub(crate) fn icons(self) -> Self {
        let options = Options {
            icons: true,
            ..self.compositor.options()
        };
        self.options(options)
    }

    /// Draws with `options`, the views sized again for them.
    pub(crate) fn options(mut self, options: Options) -> Self {
        self.compositor.set_options(options);
        self.resize();
        self
    }

    /// Gives the focused document `hunks` as its git changes.
    pub(crate) fn hunks(mut self, hunks: Vec<Hunk>) -> Self {
        let document = self.editor.focused_view().document();
        let version = self.editor.focused_document().version();
        let changes = Changes {
            hunks,
            unstaged: Vec::new(),
            staged: Vec::new(),
            version,
        };
        assert!(
            self.editor
                .set_git_changes(document, version, 0, Some(changes))
        );
        self.resize();
        self
    }

    /// Puts the focused document of a `git` case in a repository with
    /// `head` at `HEAD` and `index` staged, diffs it and shows its changes
    /// inline.
    pub(crate) fn inline(mut self, head: &str, index: &str) -> Self {
        let document = self.editor.focused_view().document();
        let path = self
            .editor
            .focused_document()
            .path()
            .map_or_else(|| panic!("no path"), Path::to_path_buf);
        let repo = Repo {
            root: PathBuf::from("/"),
            git_dir: PathBuf::from("/.git"),
            common_dir: PathBuf::from("/.git"),
        };
        assert!(self.editor.set_git_repo(document, &path, Some(repo)));
        let side = |text: &str, digit: char| Side {
            oid: ObjectId::parse(&digit.to_string().repeat(40)).unwrap_or_else(|| panic!("id")),
            text: Some(Rope::from_str(text)),
        };
        let base = Base {
            head: Some(side(head, '1')),
            index: Some(side(index, if index == head { '1' } else { '2' })),
        };
        assert!(self.editor.set_git_base(document, 1, Some(base.clone())));
        let doc = self.editor.focused_document();
        let (version, generation) = (doc.version(), doc.git_base_generation());
        let changes = Changes::compute(&base, doc.text(), version);
        assert!(
            self.editor
                .set_git_changes(document, version, generation, changes)
        );
        let view = self.editor.focused();
        assert_eq!(self.editor.toggle_changes(view), Ok(true));
        self.resize();
        self
    }

    /// Gives the focused view `blocks` from the test source.
    pub(crate) fn blocks(mut self, blocks: Vec<Block>) -> Self {
        let view = self.editor.focused();
        assert_eq!(
            self.editor.set_blocks(view, BlockSource::Test, blocks),
            Ok(())
        );
        self
    }

    pub(crate) fn inlays(mut self, inlays: Vec<Inlay>) -> Self {
        let document = self.editor.focused_view().document();
        assert_eq!(
            self.editor.set_inlays(document, InlaySource::Test, inlays),
            Ok(())
        );
        self
    }

    pub(crate) fn mode(mut self, mode: Mode) -> Self {
        self.editor.set_mode(mode);
        self
    }

    /// Shows a result of `columns` and `rows` read from `shop.db`, more
    /// waiting, through the built-in keymap.
    pub(crate) fn grid(
        self,
        columns: Vec<querion_db_protocol::Column>,
        rows: Vec<Vec<querion_db_protocol::Cell>>,
    ) -> Self {
        use querion_db_protocol::{FromHelper, RunId};
        let mut case = self.keys("space q f");
        case.type_text("shop.db");
        let mut case = case.keys("ret space q i");
        case.type_text("select * from t");
        let mut case = case.keys("ret");
        case.editor.take_requests();
        let run = RunId(1);
        case.editor
            .database_message(FromHelper::Columns { run, columns });
        case.editor.database_message(FromHelper::Rows {
            run,
            rows,
            more: true,
        });
        case.resize();
        case
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let press = KeyPress {
                key: querion_config::Key::new(KeyCode::Char(c), querion_config::Modifiers::NONE),
                fallback: None,
                text: Some(c.to_string()),
            };
            self.editor
                .key(&press, Instant::now())
                .unwrap_or_else(|err| panic!("{err}"));
        }
    }

    /// Presses `keys`, in key notation, through the built-in keymap.
    pub(crate) fn keys(mut self, keys: &str) -> Self {
        let keymap = Keymap::resolve(
            &keymap::defaults(),
            &KeymapFile::default(),
            self.editor.registry(),
        )
        .unwrap_or_else(|err| panic!("{err:?}"));
        self.editor.set_keymap(keymap);
        let sequence = KeySequence::parse(keys).unwrap_or_else(|err| panic!("{err}"));
        for &key in sequence.keys() {
            let text = match key.code {
                KeyCode::Char(c) if key.mods.is_empty() => Some(c.to_string()),
                _ => None,
            };
            let press = KeyPress {
                key,
                fallback: None,
                text,
            };
            self.editor
                .key(&press, Instant::now())
                .unwrap_or_else(|err| panic!("{err}"));
        }
        self
    }

    /// `/`, the pattern and `ret`, then the find-all answered as the
    /// binary answers it.
    pub(crate) fn search(self, pattern: &str) -> Self {
        let mut case = self.keys("/");
        case.editor
            .insert_text(pattern, Instant::now())
            .unwrap_or_else(|err| panic!("{err}"));
        case.keys("ret").answer()
    }

    /// Answers the queued find-all requests.
    pub(crate) fn answer(mut self) -> Self {
        for request in self.editor.take_requests() {
            if let Request::FindAll {
                document,
                version,
                generation,
                pattern,
                text,
            } = request
            {
                let query = Query::new(&pattern).unwrap_or_else(|err| panic!("{err}"));
                let all = search::find_all(text.slice(..), &query, usize::MAX, HIT_CAP);
                self.editor
                    .search_result(document, version, generation, all.ranges, all.capped);
            }
        }
        self
    }

    /// Answers the queued parse requests.
    pub(crate) fn parsed(mut self) -> Self {
        for request in self.editor.take_requests() {
            if let Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } = request
            {
                let tree = querion_syntax::parse(grammar, &text, old.as_ref())
                    .unwrap_or_else(|| panic!("no tree"));
                let changed = old
                    .as_ref()
                    .map(|old| querion_syntax::changed_bytes(old, &tree));
                assert!(
                    self.editor
                        .parse_result(document, version, tree, changed)
                        .is_ok()
                );
            } else if let Request::ParseBase {
                document,
                side,
                generation,
                grammar,
                text,
            } = request
            {
                let tree = querion_syntax::parse(grammar, &text, None)
                    .unwrap_or_else(|| panic!("no tree"));
                assert!(
                    self.editor
                        .base_parse_result(document, side, generation, grammar, tree)
                );
            }
        }
        let _ = self.editor.take_requests();
        self
    }

    /// Draws the breadcrumbs in `mode`, every document's trees parsed
    /// and the focused one's symbols taken from its tree.
    pub(crate) fn breadcrumbs(mut self, mode: querion_ui::BreadcrumbsMode) -> Self {
        self = self.parsed();
        self.editor
            .set_breadcrumbs(mode != querion_ui::BreadcrumbsMode::Off);
        self.symbols();
        let options = Options {
            breadcrumbs: mode,
            ..self.compositor.options()
        };
        self.options(options)
    }

    /// Answers the queued tree symbols requests.
    pub(crate) fn symbols(&mut self) {
        for request in self.editor.take_requests() {
            if let Request::SyntaxSymbols {
                seq,
                grammar,
                tree,
                text,
                ..
            } = request
            {
                let symbols = querion_syntax::symbols(grammar, &tree, &text);
                assert!(self.editor.syntax_symbols_result(seq, symbols));
            }
        }
    }

    /// The pointer is over `hit`; true when that changes the frame.
    pub(crate) fn hover(&self, hit: Hit) -> bool {
        self.compositor.hover(hit)
    }

    /// The primary cursor's rectangle after a frame, as the dump prints it.
    pub(crate) fn caret(&mut self) -> Option<String> {
        self.scene(true);
        self.compositor.caret().map(rect)
    }

    pub(crate) fn scene(&mut self, cursor_visible: bool) -> Scene {
        self.dock_sizes();
        let input = FrameInput {
            size: self.size,
            cursor_visible,
            spinner: 0,
            scale: self.scale,
        };
        if let Some((rows, preview)) = self.compositor.picker_rows(&self.editor, &self.text, input)
        {
            self.editor.set_picker_room(rows, preview);
        }
        if let Some((columns, rows)) = self.compositor.popup_size(&self.editor, &self.text, input) {
            self.editor.set_popup_size(columns, rows);
        }
        self.compositor.shape(&self.editor, &mut self.text, input);
        for (view, measured) in self.compositor.follows(&self.editor, &self.text) {
            self.editor
                .follow_x(view, measured)
                .unwrap_or_else(|err| panic!("{err}"));
        }
        self.compositor.render(&self.editor, &self.text)
    }

    pub(crate) fn snapshot(&mut self, cursor_visible: bool) -> String {
        let scene = self.scene(cursor_visible);
        let view = self.editor.focused_view();
        let top = view.top();
        let anchor = view.anchor();
        let head = if view.rows().is_empty() {
            format!("view top {top}")
        } else {
            format!("view top {top} skip {}", anchor.skip)
        };
        format!("{head}\n{}", dump(&scene, &self.text))
    }
}

/// Only the png tests use these.
#[allow(dead_code)]
impl Case {
    /// Draws for a window of `scale` physical pixels per logical one.
    pub(crate) const fn scaled(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
}

/// Only the popup tests use these.
#[allow(dead_code)]
impl Case {
    /// Adds the popups over the panes, as the binary does before the
    /// picker.
    pub(crate) fn with_popups(mut self) -> Self {
        self.compositor.push(Box::new(Popup::new()));
        self
    }

    /// The `n`th layer of a frame, dumped.
    pub(crate) fn layer(&mut self, n: usize) -> String {
        let scene = self.scene(true);
        let layer = Scene {
            background: scene.background,
            layers: scene.layers.into_iter().skip(n).take(1).collect(),
        };
        dump(&layer, &self.text)
    }

    /// The boxes the `n`th layer of a frame draws: its base and under
    /// quads in `color`.
    pub(crate) fn boxes(&mut self, n: usize, color: Rgba) -> Vec<Rect> {
        let scene = self.scene(true);
        scene.layers.get(n).map_or_default(|layer| {
            layer
                .base
                .quads
                .iter()
                .chain(&layer.under)
                .filter(|quad| quad.color == color)
                .map(|quad| quad.rect)
                .collect()
        })
    }
}

/// Only the hit tests use these.
#[allow(dead_code)]
impl Case {
    /// What the last frame has under `point`.
    pub(crate) fn hit(&self, point: (f32, f32)) -> Hit {
        self.compositor.hit(&self.editor, &self.text, point)
    }

    pub(crate) fn text_at(&self, view: ViewId, point: (f32, f32)) -> Option<usize> {
        self.compositor
            .text_at(&self.editor, &self.text, view, point)
    }

    pub(crate) fn text_area(&self, view: ViewId) -> Rect {
        self.compositor
            .text_area(view)
            .unwrap_or_else(|| panic!("view {view} not drawn"))
    }

    pub(crate) fn scrollbar_top(&self, view: ViewId, y: f32, grab: f32) -> Option<usize> {
        self.compositor.scrollbar_top(view, y, grab)
    }

    pub(crate) fn scrollbar_left(&self, view: ViewId, x: f32, grab: f32) -> Option<f32> {
        self.compositor.scrollbar_left(view, x, grab)
    }
}

/// The built-in languages with no language server, so the pane has no
/// sign column.
fn without_servers() -> Languages {
    let rust = Languages::parse(
        "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\n",
        std::path::Path::new("languages.toml"),
        &["rust"],
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    Languages::builtin().merged(&rust)
}

fn color(Rgba([r, g, b, a]): Rgba) -> String {
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

fn rect(r: Rect) -> String {
    format!("{:.2} {:.2} {:.2} {:.2}", r.x, r.y, r.width, r.height)
}

fn quads(out: &mut String, kind: &str, quads: &[Quad]) {
    for quad in quads {
        let _ = write!(out, "  {kind} {} {}", rect(quad.rect), color(quad.color));
        if let Some(corner) = quad.corner {
            let at = match corner.at {
                CornerAt::TopLeft => "tl",
                CornerAt::TopRight => "tr",
                CornerAt::BottomLeft => "bl",
                CornerAt::BottomRight => "br",
            };
            let _ = write!(
                out,
                " corner {at} square {} outside {}",
                rect(corner.square),
                color(corner.outside)
            );
        }
        out.push('\n');
    }
}

/// The glyphs drawn in a color or face of their own, by byte range,
/// when there are any; a face other than regular follows the color.
fn glyph_colors(out: &mut String, line: &ShapedLine<'_>, text: &TextSystem) {
    let face = |id| {
        text.font_system().db().face(id).map_or("", |face| {
            match (
                face.weight.0 >= 600,
                format!("{:?}", face.style) == "Italic",
            ) {
                (false, false) => "",
                (true, false) => " bold",
                (false, true) => " italic",
                (true, true) => " bold italic",
            }
        })
    };
    let glyphs: Vec<_> = line
        .glyphs()
        .map(|querion| (querion, face(querion.font_id)))
        .collect();
    if glyphs
        .iter()
        .all(|(querion, face)| querion.color_opt.is_none() && face.is_empty())
    {
        return;
    }
    for run in glyphs.chunk_by(|(a, x), (b, y)| a.color_opt == b.color_opt && x == y) {
        let (first, face) = run[0];
        let shown = first.color_opt.map_or_else(
            || "plain".to_owned(),
            |argb| {
                let [a, r, g, b] = argb.0.to_be_bytes();
                color(Rgba([r, g, b, a]))
            },
        );
        if first.color_opt.is_some() || !face.is_empty() {
            let _ = writeln!(
                out,
                "      {}..{} {shown}{face}",
                first.start,
                run[run.len() - 1].0.end,
            );
        }
    }
}

fn point((x, y): (f32, f32)) -> String {
    format!("{x:.2},{y:.2}")
}

fn shape_text(shape: &Shape) -> String {
    match *shape {
        Shape::Segment {
            from,
            to,
            width,
            color: c,
        } => format!(
            "line {} {} w{width:.1} {}",
            point(from),
            point(to),
            color(c)
        ),
        Shape::Curve {
            from,
            c1,
            c2,
            to,
            width,
            color: c,
        } => format!(
            "curve {} {} {} {} w{width:.1} {}",
            point(from),
            point(c1),
            point(c2),
            point(to),
            color(c)
        ),
        Shape::Circle {
            center,
            radius,
            ring,
            color: c,
        } => match ring {
            Some(ring) => format!(
                "ring {} r{radius:.1} w{ring:.1} {}",
                point(center),
                color(c)
            ),
            None => format!("disc {} r{radius:.1} {}", point(center), color(c)),
        },
        Shape::RoundBox {
            rect: r,
            radius,
            color: c,
        } => format!("box {} r{radius:.1} {}", rect(r), color(c)),
    }
}

/// One line per quad, image, shape and run, each run followed by its
/// lines.
pub(crate) fn dump(scene: &Scene, text: &TextSystem) -> String {
    let mut out = format!("background {}\n", color(scene.background));
    for (n, layer) in scene.layers.iter().enumerate() {
        let _ = writeln!(out, "layer {n}");
        if !layer.base.quads.is_empty() {
            let _ = writeln!(out, "  base {}", color(layer.base.color));
        }
        quads(&mut out, "base", &layer.base.quads);
        quads(&mut out, "under", &layer.under);
        for draw in &layer.images {
            let (width, height) = draw.image.size();
            let _ = writeln!(out, "  image {} {width}x{height}", rect(draw.rect));
        }
        for shape in &layer.shapes {
            let _ = writeln!(out, "  shape {}", shape_text(shape));
        }
        for run in &layer.text {
            let _ = writeln!(
                out,
                "  text {}..{} at {:.2} {:.2} clip {} {}",
                run.lines.start,
                run.lines.end,
                run.origin.0,
                run.origin.1,
                rect(run.clip),
                color(run.color)
            );
            for line in run.lines.clone().filter_map(|n| text.visible_line(n)) {
                let _ = writeln!(out, "    {} {:?}", line.index(), line.text());
                glyph_colors(&mut out, &line, text);
            }
        }
        quads(&mut out, "over", &layer.over);
    }
    out
}

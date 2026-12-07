mod map;

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use cosmic_text::{
    Attrs, AttrsList, Buffer, BufferLine, Color, Ellipsize, Fallback, Family, FeatureTag,
    FontFeatures, FontSystem, Hinting, LayoutGlyph, LineEnding, Metrics, PlatformFallback, Shaping,
    Style, Weight, Wrap, fontdb,
};
use log::{debug, warn};
use unicode_script::Script;

pub use map::Carets;

use crate::scene::Rgba;
use crate::text_draw::LineGlyphs;

pub const MIN_CACHE_LINES: usize = 256;
const CACHE_PER_VISIBLE: usize = 3;
const BUNDLED_FONTS: [&[u8]; 4] = [
    include_bytes!("../fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Bold.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../fonts/JetBrainsMono-BoldItalic.ttf"),
];
const ICON_FONT: &[u8] = include_bytes!("../fonts/SymbolsNerdFontMono-Icons.ttf");
/// The family of the bundled icon face.
pub const ICON_FAMILY: &str = "Symbols Nerd Font Mono";
/// The blocks of the bundled icon face: Seti-UI, Devicons, codicons.
pub const ICONS: [std::ops::RangeInclusive<char>; 3] = [
    '\u{e5fa}'..='\u{e6bb}',
    '\u{e700}'..='\u{e958}',
    '\u{ea60}'..='\u{ec84}',
];

/// Whether `c` lies in a block of the bundled icon face.
#[must_use]
pub fn is_icon(c: char) -> bool {
    ICONS.iter().any(|block| block.contains(&c))
}
const PROBE_ICON: &str = "\u{ea87}";
const BUNDLED_LOCALE: &str = "en-US";
const LIGATURE_FEATURES: [FeatureTag; 3] = [
    FeatureTag::CONTEXTUAL_ALTERNATES,
    FeatureTag::STANDARD_LIGATURES,
    FeatureTag::DISCRETIONARY_LIGATURES,
];

#[derive(Clone, Debug, PartialEq)]
pub struct TextSettings {
    pub family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub tab_width: u16,
    /// `false` turns off contextual alternates and ligatures.
    pub ligatures: bool,
}

/// The face of the family a span is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Face {
    #[default]
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

impl Face {
    #[must_use]
    pub const fn new(bold: bool, italic: bool) -> Self {
        match (bold, italic) {
            (false, false) => Self::Regular,
            (true, false) => Self::Bold,
            (false, true) => Self::Italic,
            (true, true) => Self::BoldItalic,
        }
    }

    const fn weight(self) -> Weight {
        match self {
            Self::Bold | Self::BoldItalic => Weight::BOLD,
            Self::Regular | Self::Italic => Weight::NORMAL,
        }
    }

    const fn style(self) -> Style {
        match self {
            Self::Italic | Self::BoldItalic => Style::Italic,
            Self::Regular | Self::Bold => Style::Normal,
        }
    }
}

/// Bytes of a line drawn in `color` and `face` instead of the run's
/// color and the regular face.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ColorSpan {
    pub bytes: Range<usize>,
    pub color: Rgba,
    pub face: Face,
}

/// A visible line for `TextSystem::shape_visible`: its index, text and
/// color spans, sorted and not overlapping.
#[derive(Clone, Copy, Debug)]
pub struct LineText<'a> {
    pub index: usize,
    pub text: &'a str,
    pub colors: &'a [ColorSpan],
}

impl<'a> From<(usize, &'a str)> for LineText<'a> {
    fn from((index, text): (usize, &'a str)) -> Self {
        Self {
            index,
            text,
            colors: &[],
        }
    }
}

impl<'a> From<(usize, &'a str, &'a [ColorSpan])> for LineText<'a> {
    fn from((index, text, colors): (usize, &'a str, &'a [ColorSpan])) -> Self {
        Self {
            index,
            text,
            colors,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShapeStats {
    pub hits: usize,
    pub shaped: usize,
    pub evicted: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SettingsKey {
    family: u64,
    font_size: u32,
    line_height: u32,
    tab_width: u16,
    ligatures: bool,
}

#[derive(Debug)]
struct Entry {
    /// The shaped line, its only line, so a frame can draw it in place.
    buffer: Buffer,
    /// The line's carets, built when first asked for; the layout is
    /// made once when the line is shaped, so they stay right.
    carets: OnceCell<Carets>,
    colors: Vec<ColorSpan>,
    settings: SettingsKey,
    used: u64,
    /// Unique per shaping, so a line reshaped under the same key is told
    /// apart from the one it replaced.
    generation: u64,
    /// The line's glyph instances as the text pass last placed them.
    glyphs: LineGlyphs,
}

/// Fonts, metrics and the per-line shape cache. The caller owns the text
/// and passes the visible lines each frame; only lines not in the cache
/// are shaped.
#[derive(Debug)]
pub struct TextSystem {
    fonts: FontSystem,
    settings: TextSettings,
    family: Option<String>,
    key: SettingsKey,
    entries: HashMap<u64, Entry>,
    order: BTreeMap<u64, u64>,
    tick: u64,
    generations: u64,
    visible: Vec<(usize, u64)>,
    cell_width: f32,
    space_width: f32,
    /// The font size icons are shaped at so each takes one cell, when
    /// the face they come from is not one cell wide at the text's size.
    icon_size: Option<f32>,
}

impl Entry {
    fn line(&self) -> &BufferLine {
        &self.buffer.lines[0]
    }
}

impl TextSystem {
    /// Loads the system fonts, then the bundled fonts, and picks
    /// `settings.family`, or the monospace fallback when no loaded font
    /// has that family. Chars the family lacks come from the bundled
    /// icon face before any other font.
    #[must_use]
    pub fn new(settings: TextSettings) -> Self {
        let (locale, mut db) = FontSystem::new().into_locale_and_db();
        load_bundled(&mut db);
        Self::with_fonts(
            FontSystem::new_with_locale_and_db_and_fallback(locale, db, IconFallback::new()),
            settings,
        )
    }

    /// Loads only the bundled fonts, so shaping and drawing do
    /// not depend on the installed fonts.
    #[must_use]
    pub fn bundled_only(settings: TextSettings) -> Self {
        let mut db = fontdb::Database::new();
        load_bundled(&mut db);
        Self::with_fonts(
            FontSystem::new_with_locale_and_db_and_fallback(
                BUNDLED_LOCALE.to_owned(),
                db,
                IconFallback::new(),
            ),
            settings,
        )
    }

    #[must_use]
    pub fn with_fonts(fonts: FontSystem, settings: TextSettings) -> Self {
        debug!("{} font faces loaded", fonts.db().len());
        let mut this = Self {
            fonts,
            family: None,
            key: settings_key(None, &settings),
            settings,
            entries: HashMap::new(),
            order: BTreeMap::new(),
            tick: 0,
            generations: 0,
            visible: Vec::new(),
            cell_width: 0.0,
            space_width: 0.0,
            icon_size: None,
        };
        this.resolve_family();
        this
    }

    pub fn set_settings(&mut self, settings: TextSettings) {
        if settings != self.settings {
            self.settings = settings;
            self.resolve_family();
        }
    }

    #[must_use]
    pub fn settings(&self) -> &TextSettings {
        &self.settings
    }

    /// The family in use, or `None` for the monospace fallback.
    #[must_use]
    pub fn family(&self) -> Option<&str> {
        self.family.as_deref()
    }

    #[must_use]
    pub fn metrics(&self) -> Metrics {
        Metrics::new(self.settings.font_size, self.settings.line_height)
    }

    /// The advance of `0` in the family in use at the current size, in
    /// logical pixels.
    #[must_use]
    pub fn cell_width(&self) -> f32 {
        self.cell_width
    }

    #[must_use]
    pub fn font_system(&self) -> &FontSystem {
        &self.fonts
    }

    #[must_use]
    pub fn cached_lines(&self) -> usize {
        self.entries.len()
    }

    pub fn clear_cache(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.visible.clear();
    }

    /// Shapes the lines given as `(line index, text)` or `(line index,
    /// text, colors)` that are not cached, in screen order. They replace
    /// the previous visible set. Colors are part of the cache key; they
    /// do not split shaping runs, so ligatures across a color change stay.
    pub fn shape_visible<'a, L: Into<LineText<'a>>>(
        &mut self,
        lines: impl IntoIterator<Item = L>,
    ) -> ShapeStats {
        let mut stats = ShapeStats::default();
        self.visible.clear();
        for line in lines {
            let LineText {
                index,
                text,
                colors,
            } = line.into();
            let key = line_key(self.key, text, colors);
            self.tick += 1;
            let tick = self.tick;
            match self.entries.get_mut(&key) {
                Some(entry)
                    if entry.settings == self.key
                        && entry.line().text() == text
                        && entry.colors == colors =>
                {
                    self.order.remove(&entry.used);
                    entry.used = tick;
                    stats.hits += 1;
                }
                _ => {
                    let mut buffer = Buffer::new_empty(self.metrics());
                    buffer.lines.push(self.shape(text, colors));
                    self.generations += 1;
                    if let Some(old) = self.entries.insert(
                        key,
                        Entry {
                            buffer,
                            carets: OnceCell::new(),
                            colors: colors.to_vec(),
                            settings: self.key,
                            used: tick,
                            generation: self.generations,
                            glyphs: LineGlyphs::default(),
                        },
                    ) {
                        self.order.remove(&old.used);
                    }
                    stats.shaped += 1;
                }
            }
            self.order.insert(tick, key);
            self.visible.push((index, key));
        }
        stats.evicted = self.evict();
        stats
    }

    #[must_use]
    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    /// The `n`th line of the last `shape_visible` call.
    #[must_use]
    pub fn visible_line(&self, n: usize) -> Option<ShapedLine<'_>> {
        let &(index, key) = self.visible.get(n)?;
        let entry = self.entries.get(&key)?;
        Some(ShapedLine {
            index,
            line: entry.line(),
            carets: &entry.carets,
        })
    }

    pub fn visible_lines(&self) -> impl Iterator<Item = ShapedLine<'_>> {
        (0..self.visible.len()).filter_map(|n| self.visible_line(n))
    }

    /// The font system with the visible lines, borrowed together.
    pub(crate) fn fonts_and_visible(&mut self) -> (&mut FontSystem, VisibleLines<'_>) {
        (
            &mut self.fonts,
            VisibleLines {
                entries: &mut self.entries,
                visible: &self.visible,
            },
        )
    }

    fn capacity(&self) -> usize {
        (self.visible.len() * CACHE_PER_VISIBLE).max(MIN_CACHE_LINES)
    }

    fn evict(&mut self) -> usize {
        let mut evicted = 0;
        while self.entries.len() > self.capacity() {
            let Some((_, key)) = self.order.pop_first() else {
                break;
            };
            self.entries.remove(&key);
            evicted += 1;
        }
        evicted
    }

    fn shape(&mut self, text: &str, colors: &[ColorSpan]) -> BufferLine {
        shape_line(
            &mut self.fonts,
            Look {
                family: self.family.as_deref(),
                settings: &self.settings,
                icon_size: self.icon_size,
            },
            text,
            colors,
        )
    }

    /// Grapheme advances as this system lays text out, on a font system
    /// of its own over the same fonts, so the editor can measure text
    /// without borrowing this one.
    #[must_use]
    pub fn advances(&self) -> Advances {
        let fonts = FontSystem::new_with_locale_and_db_and_fallback(
            self.fonts.locale().to_owned(),
            self.fonts.db().clone(),
            IconFallback::new(),
        );
        Advances {
            inner: Mutex::new(AdvancesInner {
                fonts,
                family: self.family.clone(),
                settings: self.settings.clone(),
                icon_size: self.icon_size,
                cache: HashMap::new(),
            }),
            tab: f32::from(self.settings.tab_width) * self.space_width,
            cell: self.cell_width,
        }
    }

    fn resolve_family(&mut self) {
        let wanted = &self.settings.family;
        let found = self.fonts.db().faces().find_map(|face| {
            face.families
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
                .map(|(name, _)| name.clone())
        });
        match &found {
            Some(name) => debug!("font family {name}"),
            None => warn!("font family {wanted} is not installed, using the monospace fallback"),
        }
        self.family = found;
        self.key = settings_key(self.family.as_deref(), &self.settings);
        self.icon_size = None;
        self.cell_width = self.advance("0");
        self.space_width = self.advance(" ");
        let icon = self.advance(PROBE_ICON);
        if icon > 0.0 && (icon - self.cell_width).abs() > 1e-3 {
            self.icon_size = Some(self.settings.font_size * self.cell_width / icon);
        }
    }

    fn advance(&mut self, text: &str) -> f32 {
        line_width(&self.shape(text, &[]))
    }
}

/// What a line is shaped with besides its text and colors.
#[derive(Clone, Copy)]
struct Look<'a> {
    family: Option<&'a str>,
    settings: &'a TextSettings,
    icon_size: Option<f32>,
}

fn attrs(look: Look<'_>) -> Attrs<'_> {
    let attrs = Attrs::new().family(look.family.map_or(Family::Monospace, Family::Name));
    if look.settings.ligatures {
        return attrs;
    }
    let mut features = FontFeatures::new();
    for tag in LIGATURE_FEATURES {
        features.disable(tag);
    }
    attrs.font_features(features)
}

fn shape_line(
    fonts: &mut FontSystem,
    look: Look<'_>,
    text: &str,
    colors: &[ColorSpan],
) -> BufferLine {
    let attrs = attrs(look);
    let mut list = AttrsList::new(&attrs);
    for span in colors {
        let [r, g, b, a] = span.color.0;
        let end = span.bytes.end.min(text.len());
        if span.bytes.start < end {
            list.add_span(
                span.bytes.start..end,
                &attrs
                    .clone()
                    .color(Color::rgba(r, g, b, a))
                    .weight(span.face.weight())
                    .style(span.face.style()),
            );
        }
    }
    if let Some(size) = look.icon_size {
        let metrics = Metrics::new(size, look.settings.line_height);
        for (at, c) in text.char_indices().filter(|&(_, c)| is_icon(c)) {
            let color = colors
                .iter()
                .find(|span| span.bytes.contains(&at))
                .map(|span| span.color.0);
            let mut icon = attrs.clone().metrics(metrics);
            if let Some([r, g, b, a]) = color {
                icon = icon.color(Color::rgba(r, g, b, a));
            }
            list.add_span(at..at + c.len_utf8(), &icon);
        }
    }
    let mut line = BufferLine::new(text, LineEnding::None, list, Shaping::Advanced);
    line.layout(
        fonts,
        look.settings.font_size,
        None,
        Wrap::None,
        Ellipsize::None,
        None,
        look.settings.tab_width,
        Hinting::Disabled,
    );
    line
}

fn line_width(line: &BufferLine) -> f32 {
    line.layout_opt()
        .into_iter()
        .flatten()
        .flat_map(|layout| layout.glyphs.iter())
        .map(|glyph| glyph.w)
        .sum()
}

/// Graphemes most text is made of before the cache starts over.
const ADVANCES_KEPT: usize = 4096;

/// Each grapheme's advance in logical pixels as `TextSystem` shapes it
/// alone, cached per grapheme; safe to share across threads.
#[derive(Debug)]
pub struct Advances {
    inner: Mutex<AdvancesInner>,
    tab: f32,
    cell: f32,
}

#[derive(Debug)]
struct AdvancesInner {
    fonts: FontSystem,
    family: Option<String>,
    settings: TextSettings,
    icon_size: Option<f32>,
    cache: HashMap<String, f32>,
}

impl Advances {
    pub fn advance(&self, grapheme: &str) -> f32 {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&found) = inner.cache.get(grapheme) {
            return found;
        }
        let AdvancesInner {
            fonts,
            family,
            settings,
            icon_size,
            ..
        } = &mut *inner;
        let look = Look {
            family: family.as_deref(),
            settings,
            icon_size: *icon_size,
        };
        let found = line_width(&shape_line(fonts, look, grapheme, &[]));
        if inner.cache.len() >= ADVANCES_KEPT {
            inner.cache.clear();
        }
        inner.cache.insert(grapheme.to_owned(), found);
        found
    }

    /// The distance between tab stops.
    #[must_use]
    pub const fn tab(&self) -> f32 {
        self.tab
    }

    /// The advance of `0`.
    #[must_use]
    pub const fn cell(&self) -> f32 {
        self.cell
    }
}

fn load_bundled(db: &mut fontdb::Database) {
    for font in BUNDLED_FONTS {
        db.load_font_data(font.to_vec());
    }
    db.load_font_data(ICON_FONT.to_vec());
}

/// The platform's fallback lists with the bundled icon family first in
/// the common list, so icons the primary family lacks come from it and
/// not from whichever other loaded font covers the codepoint.
#[derive(Debug)]
struct IconFallback {
    common: Vec<&'static str>,
}

impl IconFallback {
    fn new() -> Self {
        let mut common = vec![ICON_FAMILY];
        common.extend_from_slice(PlatformFallback.common_fallback());
        Self { common }
    }
}

impl Fallback for IconFallback {
    fn common_fallback(&self) -> &[&'static str] {
        &self.common
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PlatformFallback.forbidden_fallback()
    }

    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        PlatformFallback.script_fallback(script, locale)
    }
}

fn settings_key(family: Option<&str>, settings: &TextSettings) -> SettingsKey {
    let mut hasher = DefaultHasher::new();
    family.hash(&mut hasher);
    SettingsKey {
        family: hasher.finish(),
        font_size: settings.font_size.to_bits(),
        line_height: settings.line_height.to_bits(),
        tab_width: settings.tab_width,
        ligatures: settings.ligatures,
    }
}

fn line_key(settings: SettingsKey, text: &str, colors: &[ColorSpan]) -> u64 {
    let mut hasher = DefaultHasher::new();
    settings.hash(&mut hasher);
    text.hash(&mut hasher);
    colors.hash(&mut hasher);
    hasher.finish()
}

/// The lines of the last `shape_visible`, looked up when asked for; a
/// line shown twice is the same cache entry at both places.
#[derive(Debug)]
pub(crate) struct VisibleLines<'a> {
    entries: &'a mut HashMap<u64, Entry>,
    visible: &'a [(usize, u64)],
}

impl VisibleLines<'_> {
    /// The `n`th visible line's buffer, its one line shaped, and what
    /// tells its shaping apart from any other: its cache key and
    /// generation.
    pub(crate) fn line(&self, n: usize) -> Option<(&Buffer, (u64, u64))> {
        let (_, key) = self.visible.get(n)?;
        self.entries
            .get(key)
            .map(|entry| (&entry.buffer, (*key, entry.generation)))
    }

    /// The `n`th visible line's buffer with its glyph instances.
    pub(crate) fn glyphs_mut(&mut self, n: usize) -> Option<(&Buffer, &mut LineGlyphs)> {
        let (_, key) = self.visible.get(n)?;
        self.entries
            .get_mut(key)
            .map(|entry| (&entry.buffer, &mut entry.glyphs))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ShapedLine<'a> {
    index: usize,
    line: &'a BufferLine,
    carets: &'a OnceCell<Carets>,
}

impl<'a> ShapedLine<'a> {
    #[must_use]
    pub fn index(&self) -> usize {
        self.index
    }

    #[must_use]
    pub fn text(&self) -> &'a str {
        self.line.text()
    }

    #[must_use]
    pub fn is_rtl(&self) -> bool {
        self.line.shape_opt().is_some_and(|shape| shape.rtl)
    }

    #[must_use]
    pub fn width(&self) -> f32 {
        self.line
            .layout_opt()
            .map_or(0.0, |layout| layout.iter().map(|l| l.w).fold(0.0, f32::max))
    }

    pub fn glyphs(&self) -> impl Iterator<Item = &'a LayoutGlyph> {
        self.line
            .layout_opt()
            .into_iter()
            .flatten()
            .flat_map(|layout| layout.glyphs.iter())
    }

    /// Built once per shaped line and kept with it in the cache.
    #[must_use]
    pub fn carets(&self) -> &'a Carets {
        self.carets.get_or_init(|| {
            let glyphs: Vec<&LayoutGlyph> = self.glyphs().collect();
            Carets::new(self.text(), &glyphs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> TextSettings {
        TextSettings {
            family: "JetBrains Mono".to_owned(),
            font_size: 14.0,
            line_height: 20.0,
            tab_width: 4,
            ligatures: true,
        }
    }

    fn system() -> TextSystem {
        TextSystem::bundled_only(settings())
    }

    #[test]
    fn advances_match_the_shaped_width_of_each_grapheme() {
        let mut text = system();
        let advances = text.advances();
        assert!((advances.cell() - text.cell_width()).abs() < 1e-3);
        assert!((advances.advance("0") - text.cell_width()).abs() < 1e-3);
        assert!((advances.tab() - 4.0 * advances.advance(" ")).abs() < 1e-3);
        text.shape_visible([(0, "e\u{301}")]);
        let shaped = text.visible_line(0).map(|line| line.width());
        let found = advances.advance("e\u{301}");
        assert!(shaped.is_some_and(|width| (width - found).abs() < 1e-3));
        assert!((advances.advance("e\u{301}") - found).abs() < f32::EPSILON);
    }

    fn glyph_ids(text: &mut TextSystem, line: &str) -> Vec<u16> {
        text.shape_visible([(0, line)]);
        text.visible_line(0)
            .map_or_default(|line| line.glyphs().map(|glyph| glyph.glyph_id).collect())
    }

    #[test]
    fn same_text_and_settings_hit() {
        let mut text = system();
        let first = text.shape_visible([(0, "fn main() {}"), (1, "}")]);
        assert_eq!(first.shaped, 2);
        let second = text.shape_visible([(0, "fn main() {}"), (1, "}")]);
        assert_eq!(second.hits, 2);
        assert_eq!(second.shaped, 0);
    }

    #[test]
    fn changed_text_size_or_tab_width_miss() {
        let mut text = system();
        text.shape_visible([(0, "a\tb")]);
        assert_eq!(text.shape_visible([(0, "a\tc")]).shaped, 1);
        let mut settings = text.settings().clone();
        settings.font_size = 16.0;
        text.set_settings(settings.clone());
        assert_eq!(text.shape_visible([(0, "a\tc")]).shaped, 1);
        settings.tab_width = 8;
        text.set_settings(settings);
        assert_eq!(text.shape_visible([(0, "a\tc")]).shaped, 1);
    }

    #[test]
    fn eviction_drops_the_least_recently_used() {
        let mut text = system();
        let lines: Vec<String> = (0..=MIN_CACHE_LINES).map(|n| format!("line {n}")).collect();
        for (n, line) in lines.iter().enumerate() {
            let stats = text.shape_visible([(n, line.as_str())]);
            assert_eq!(stats.evicted, usize::from(n == MIN_CACHE_LINES));
        }
        assert_eq!(text.cached_lines(), MIN_CACHE_LINES);
        assert_eq!(text.shape_visible([(1, lines[1].as_str())]).hits, 1);
        assert_eq!(text.shape_visible([(0, lines[0].as_str())]).shaped, 1);
    }

    #[test]
    fn scrolled_window_reshapes_only_the_new_line() {
        let mut text = system();
        let lines: Vec<String> = (0..50).map(|n| format!("let x{n} = {n};")).collect();
        let window = |top: usize| {
            lines[top..top + 40]
                .iter()
                .enumerate()
                .map(move |(n, line)| (top + n, line.as_str()))
        };
        assert_eq!(text.shape_visible(window(0)).shaped, 40);
        let stats = text.shape_visible(window(1));
        assert_eq!((stats.shaped, stats.hits), (1, 39));
        assert_eq!(text.visible_line(0).map(|line| line.index()), Some(1));
    }

    #[test]
    fn visible_buffers_hold_one_line_each_in_screen_order() {
        let mut text = system();
        text.shape_visible([(0, "}"), (1, "x"), (2, "}")]);
        assert!(text.visible_lines().all(|line| line.width() > 0.0));
        let (_, visible) = text.fonts_and_visible();
        let buffers: Vec<&Buffer> = (0..)
            .map_while(|n| visible.line(n).map(|(buffer, _)| buffer))
            .collect();
        let texts: Vec<Vec<&str>> = buffers
            .iter()
            .map(|buffer| buffer.lines.iter().map(BufferLine::text).collect())
            .collect();
        assert_eq!(texts, [["}"], ["x"], ["}"]]);
        assert!(std::ptr::eq(buffers[0], buffers[2]));
        assert!(
            buffers
                .iter()
                .all(|buffer| buffer.metrics() == Metrics::new(14.0, 20.0))
        );
    }

    #[test]
    fn a_changed_line_height_reaches_the_buffers() {
        let mut text = system();
        text.shape_visible([(0, "x")]);
        text.set_settings(TextSettings {
            line_height: 30.0,
            ..settings()
        });
        text.shape_visible([(0, "x")]);
        let (_, visible) = text.fonts_and_visible();
        assert_eq!(
            visible.line(0).map(|(buffer, _)| buffer.metrics()),
            Some(Metrics::new(14.0, 30.0))
        );
    }

    fn glyph_colors(text: &TextSystem) -> Vec<Option<u32>> {
        text.visible_line(0).map_or_default(|line| {
            line.glyphs()
                .map(|glyph| glyph.color_opt.map(|c| c.0))
                .collect()
        })
    }

    #[test]
    fn colors_are_part_of_the_cache_key() {
        let mut text = system();
        let red = [ColorSpan {
            bytes: 0..2,
            color: Rgba::rgb(255, 0, 0),
            face: Face::Regular,
        }];
        let blue = [ColorSpan {
            bytes: 0..2,
            color: Rgba::rgb(0, 0, 255),
            face: Face::Regular,
        }];
        assert_eq!(text.shape_visible([(0, "fn x")]).shaped, 1);
        assert_eq!(text.shape_visible([(0, "fn x", &red[..])]).shaped, 1);
        assert_eq!(text.shape_visible([(0, "fn x", &red[..])]).hits, 1);
        let stats = text.shape_visible([(0, "fn x", &blue[..]), (1, "fn x", &blue[..])]);
        assert_eq!((stats.shaped, stats.hits), (1, 1));
        assert_eq!(
            glyph_colors(&text),
            [Some(0xff00_00ff), Some(0xff00_00ff), None, None]
        );
        assert_eq!(text.shape_visible([(0, "fn x")]).hits, 1);
        assert_eq!(glyph_colors(&text), [None; 4]);
    }

    #[test]
    fn a_color_change_keeps_a_ligature_whole() {
        let mut text = system();
        let plain = glyph_ids(&mut text, "a->b");
        let split = [ColorSpan {
            bytes: 1..2,
            color: Rgba::rgb(255, 0, 0),
            face: Face::Regular,
        }];
        text.shape_visible([(0, "a->b", &split[..])]);
        let colored: Vec<u16> = text
            .visible_line(0)
            .map_or_default(|line| line.glyphs().map(|glyph| glyph.glyph_id).collect());
        assert_eq!(colored, plain);
    }

    #[test]
    fn spans_past_the_end_are_cut() {
        let mut text = system();
        let past = [ColorSpan {
            bytes: 1..99,
            color: Rgba::rgb(255, 0, 0),
            face: Face::Regular,
        }];
        text.shape_visible([(0, "ab", &past[..])]);
        assert_eq!(glyph_colors(&text), [None, Some(0xffff_0000)]);
    }

    #[test]
    fn changed_ligature_setting_misses() {
        let mut text = system();
        text.shape_visible([(0, "a -> b")]);
        let mut settings = text.settings().clone();
        settings.ligatures = false;
        text.set_settings(settings);
        assert_eq!(text.shape_visible([(0, "a -> b")]).shaped, 1);
    }

    #[test]
    fn bundled_font_has_the_default_family() {
        let text = TextSystem::bundled_only(settings());
        assert_eq!(text.family(), Some("JetBrains Mono"));
        assert_eq!(text.font_system().db().len(), 5);
    }

    fn span(bytes: Range<usize>, face: Face) -> ColorSpan {
        ColorSpan {
            bytes,
            color: Rgba::rgb(255, 0, 0),
            face,
        }
    }

    fn glyph_faces(text: &mut TextSystem, line: &str, spans: &[ColorSpan]) -> Vec<String> {
        text.shape_visible([(0, line, spans)]);
        let ids: Vec<fontdb::ID> = text
            .visible_line(0)
            .map_or_default(|line| line.glyphs().map(|glyph| glyph.font_id).collect());
        ids.into_iter()
            .map(|id| {
                text.font_system()
                    .db()
                    .face(id)
                    .map_or_default(|face| face.post_script_name.clone())
            })
            .collect()
    }

    #[test]
    fn styled_spans_come_from_their_faces() {
        let mut text = system();
        let spans = [
            span(0..1, Face::Bold),
            span(1..2, Face::Italic),
            span(2..3, Face::BoldItalic),
            span(3..4, Face::Regular),
        ];
        assert_eq!(
            glyph_faces(&mut text, "abcde", &spans),
            [
                "JetBrainsMono-Bold",
                "JetBrainsMono-Italic",
                "JetBrainsMono-BoldItalic",
                "JetBrainsMono-Regular",
                "JetBrainsMono-Regular",
            ]
        );
    }

    #[test]
    fn styled_lines_keep_the_plain_advance() {
        let mut text = system();
        let line = "fn main() -> i32 { 0 }";
        text.shape_visible([(0, line)]);
        let plain = text.visible_line(0).map(|line| line.width());
        for face in [Face::Bold, Face::Italic, Face::BoldItalic] {
            let spans = [span(0..line.len(), face)];
            text.shape_visible([(0, line, &spans[..])]);
            let styled = text.visible_line(0).map(|line| line.width());
            assert!(
                plain.zip(styled).is_some_and(|(a, b)| (a - b).abs() < 1e-3),
                "{face:?}: {plain:?} against {styled:?}"
            );
        }
    }

    #[test]
    fn faces_are_part_of_the_cache_key() {
        let mut text = system();
        let regular = [span(0..2, Face::Regular)];
        let bold = [span(0..2, Face::Bold)];
        assert_eq!(text.shape_visible([(0, "fn x", &regular[..])]).shaped, 1);
        assert_eq!(text.shape_visible([(0, "fn x", &bold[..])]).shaped, 1);
        assert_eq!(text.cached_lines(), 2);
        assert_eq!(text.shape_visible([(0, "fn x", &regular[..])]).hits, 1);
    }

    #[test]
    fn a_style_change_splits_a_ligature() {
        let mut text = system();
        let plain = glyph_ids(&mut text, "a->b");
        let split = [span(2..3, Face::Bold)];
        text.shape_visible([(0, "a->b", &split[..])]);
        let styled: Vec<u16> = text
            .visible_line(0)
            .map_or_default(|line| line.glyphs().map(|glyph| glyph.glyph_id).collect());
        assert_eq!(styled.len(), plain.len());
        assert_ne!(styled, plain);
    }

    #[test]
    fn a_family_without_the_face_slants_italic_and_keeps_bold_regular() {
        let mut db = fontdb::Database::new();
        db.load_font_data(BUNDLED_FONTS[0].to_vec());
        let fonts = FontSystem::new_with_locale_and_db_and_fallback(
            BUNDLED_LOCALE.to_owned(),
            db,
            IconFallback::new(),
        );
        let mut text = TextSystem::with_fonts(fonts, settings());
        let flags = |text: &mut TextSystem, face| {
            let spans = [span(0..1, face)];
            text.shape_visible([(0, "a", &spans[..])]);
            text.visible_line(0).map_or_default(|line| {
                line.glyphs()
                    .map(|glyph| (glyph.font_id, glyph.cache_key_flags))
                    .collect::<Vec<_>>()
            })
        };
        let regular = flags(&mut text, Face::Regular);
        let bold = flags(&mut text, Face::Bold);
        let italic = flags(&mut text, Face::Italic);
        assert_eq!(regular.len(), 1);
        assert_eq!(bold, regular);
        assert_eq!(italic[0].0, regular[0].0);
        assert!(
            italic[0]
                .1
                .contains(cosmic_text::CacheKeyFlags::FAKE_ITALIC)
        );
    }

    #[test]
    fn ligatures_off_keeps_the_default_glyphs() {
        let mut text = TextSystem::bundled_only(settings());
        let alone: Vec<u16> = ["-", ">"]
            .iter()
            .flat_map(|c| glyph_ids(&mut text, c))
            .collect();
        let on = glyph_ids(&mut text, "->");
        assert_ne!(on, alone, "contextual alternates not applied to ->");
        text.set_settings(TextSettings {
            ligatures: false,
            ..settings()
        });
        assert_eq!(glyph_ids(&mut text, "->"), alone);
    }

    #[test]
    fn carets_are_built_once_per_shaped_line() {
        let mut text = system();
        text.shape_visible([(0, "fn a() {}")]);
        let first: *const Carets = text
            .visible_line(0)
            .map_or(std::ptr::null(), |line| line.carets());
        text.shape_visible([(4, "fn a() {}")]);
        let line = text.visible_line(0).unwrap_or_else(|| panic!("a line"));
        assert!(std::ptr::eq(first, line.carets()));
        let glyphs: Vec<&LayoutGlyph> = line.glyphs().collect();
        assert_eq!(line.carets(), &Carets::new(line.text(), &glyphs));
    }

    #[test]
    fn cell_width_is_the_advance_of_zero() {
        let mut text = system();
        text.shape_visible([(0, "00")]);
        let carets = text.visible_line(0).map(|line| line.carets());
        let step = carets.map_or(0.0, |c| c.x(2) - c.x(1));
        assert!(step > 0.0);
        assert!(
            (text.cell_width() - step).abs() < 1e-4,
            "{}",
            text.cell_width()
        );
        let before = text.cell_width();
        text.set_settings(TextSettings {
            font_size: 28.0,
            ..settings()
        });
        assert!((text.cell_width() - 2.0 * before).abs() < 1e-3);
    }

    fn faces_of(text: &mut TextSystem, line: &str) -> Vec<(u16, f32, String)> {
        text.shape_visible([(0, line)]);
        let glyphs: Vec<(u16, f32, fontdb::ID)> = text.visible_line(0).map_or_default(|line| {
            line.glyphs()
                .map(|glyph| (glyph.glyph_id, glyph.w, glyph.font_id))
                .collect()
        });
        glyphs
            .into_iter()
            .map(|(id, w, font)| {
                let family = text
                    .font_system()
                    .db()
                    .face(font)
                    .and_then(|face| face.families.first())
                    .map_or_default(|(name, _)| name.clone());
                (id, w, family)
            })
            .collect()
    }

    fn assert_icons_from_the_icon_face(text: &mut TextSystem) {
        let cell = text.cell_width();
        for icon in [
            '\u{e5fa}', '\u{e68b}', '\u{e6bb}', '\u{e700}', '\u{e7a8}', '\u{e958}', '\u{ea60}',
            '\u{ea87}', '\u{ec84}',
        ] {
            let faces = faces_of(text, &icon.to_string());
            assert_eq!(faces.len(), 1, "{icon:?}");
            let (id, width, family) = &faces[0];
            assert_ne!(*id, 0, "{icon:?} has no glyph");
            assert_eq!(family, ICON_FAMILY, "{icon:?}");
            assert!((width - cell).abs() < 1e-3, "{icon:?} is {width} wide");
        }
    }

    #[test]
    fn icons_come_from_the_bundled_icon_face() {
        let mut text = system();
        assert_icons_from_the_icon_face(&mut text);
        let faces = faces_of(&mut text, "a \u{ea71}");
        assert_eq!(faces[0].2, "JetBrains Mono");
        assert_eq!(faces[2].2, ICON_FAMILY);
        text.set_settings(TextSettings {
            font_size: 24.0,
            ..settings()
        });
        assert_icons_from_the_icon_face(&mut text);
    }

    #[test]
    fn an_icon_keeps_the_color_of_its_span() {
        let mut text = system();
        let red = [ColorSpan {
            bytes: 0..5,
            color: Rgba::rgb(255, 0, 0),
            face: Face::Regular,
        }];
        text.shape_visible([(0, "a\u{ea87}b", &red[..])]);
        assert_eq!(glyph_colors(&text), [Some(0xffff_0000); 3]);
        text.shape_visible([(0, "\u{ea87}b")]);
        assert_eq!(glyph_colors(&text), [None; 2]);
    }

    #[test]
    fn icons_show_with_a_missing_family() {
        let mut text = TextSystem::bundled_only(TextSettings {
            family: "No Such Font Family".to_owned(),
            ..settings()
        });
        assert_icons_from_the_icon_face(&mut text);
    }

    #[test]
    fn the_icon_family_leads_the_common_fallback() {
        let fallback = IconFallback::new();
        let platform = PlatformFallback.common_fallback();
        assert_eq!(fallback.common_fallback()[0], ICON_FAMILY);
        assert_eq!(&fallback.common_fallback()[1..], platform);
        assert_eq!(
            fallback.script_fallback(Script::Arabic, "en-US"),
            PlatformFallback.script_fallback(Script::Arabic, "en-US")
        );
        assert_eq!(
            fallback.forbidden_fallback(),
            PlatformFallback.forbidden_fallback()
        );
    }

    #[test]
    fn missing_family_falls_back_to_monospace() {
        let text = TextSystem::bundled_only(TextSettings {
            family: "No Such Font Family".to_owned(),
            ..settings()
        });
        assert_eq!(text.family(), None);
    }
}

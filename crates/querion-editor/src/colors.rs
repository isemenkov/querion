use std::borrow::Cow;
use std::collections::HashMap;
use std::ops;
use std::time::{Duration, Instant};

use querion_config::{Color, ColorFormat, DEFAULT_COLOR_FORMATS};
use querion_core::{ChangeSet, Operation, Rope, RopeSlice};
use querion_syntax::HIGHLIGHT_LINE_LIMIT;

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::inlays::{Affinity, Inlay, InlayContent, InlaySource, Inlays};
use crate::mode::Mode;
use crate::request::Request;

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "toggle_color_preview",
    doc: "Show swatches before the colors written in files, or stop showing them.",
    run: toggle_color_preview,
    scope: Scope::Global,
}];

/// Lines above and below a view's screen whose colors are found too.
const MARGIN: usize = 64;
/// How long after the last edit the language server is asked again.
pub(crate) const COLORS_DEBOUNCE: Duration = Duration::from_millis(300);
/// The longest color function, name and parentheses included.
const FUNCTION_LIMIT: usize = 128;
const FUNCTIONS: [&str; 10] = [
    "rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch", "color",
];
/// The length of `lightgoldenrodyellow`, the longest named color.
const LONGEST_NAME: usize = 20;

/// The color formats a scan looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[allow(clippy::struct_excessive_bools)]
struct Formats {
    hex: bool,
    hex_short: bool,
    functions: bool,
    names: bool,
}

impl Formats {
    fn of(list: &[ColorFormat]) -> Self {
        let mut formats = Self::default();
        for format in list {
            match format {
                ColorFormat::Hex => formats.hex = true,
                ColorFormat::HexShort => formats.hex_short = true,
                ColorFormat::Functions => formats.functions = true,
                ColorFormat::Names => formats.names = true,
            }
        }
        formats
    }
}

/// The colors written in `line` in `formats`, each with the byte offset
/// it starts at, in order.
#[must_use]
pub fn scan_colors(line: &str, formats: &[ColorFormat]) -> Vec<(usize, Color)> {
    let mut found = Vec::new();
    scan(line, Formats::of(formats), &mut found);
    found
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn char_before(line: &str, at: usize) -> Option<char> {
    line[..at].chars().next_back()
}

fn char_at(line: &str, at: usize) -> Option<char> {
    line[at..].chars().next()
}

fn scan(line: &str, formats: Formats, found: &mut Vec<(usize, Color)>) {
    let bytes = line.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte == b'#' && (formats.hex || formats.hex_short) {
            if let Some((end, color)) = hex(line, at, formats) {
                found.push((at, color));
                at = end;
                continue;
            }
        } else if byte.is_ascii_alphabetic()
            && (formats.functions || formats.names)
            && !char_before(line, at).is_some_and(is_word)
        {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|byte| byte.is_ascii_alphabetic())
                    .count();
            let hit = if formats.functions && bytes.get(end) == Some(&b'(') {
                function(line, at, end)
            } else if formats.names {
                name(line, at, end).map(|color| (end, color))
            } else {
                None
            };
            if let Some((stop, color)) = hit {
                found.push((at, color));
                at = stop;
            } else {
                at = end;
            }
            continue;
        }
        at += 1;
    }
}

fn hex(line: &str, at: usize, formats: Formats) -> Option<(usize, Color)> {
    if char_before(line, at).is_some_and(|c| is_word(c) || c == '&') {
        return None;
    }
    let digits = line.as_bytes()[at + 1..]
        .iter()
        .take_while(|byte| byte.is_ascii_hexdigit())
        .count();
    let end = at + 1 + digits;
    if char_at(line, end).is_some_and(is_word) {
        return None;
    }
    let wanted = match digits {
        6 | 8 => formats.hex,
        3 | 4 => formats.hex_short,
        _ => false,
    };
    if !wanted {
        return None;
    }
    parse(&line[at..end]).map(|color| (end, color))
}

/// The function whose name is `at..open`, `open` holding `(`.
fn function(line: &str, at: usize, open: usize) -> Option<(usize, Color)> {
    let name = &line[at..open];
    if !FUNCTIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(name))
    {
        return None;
    }
    let mut depth = 0usize;
    for (n, &byte) in line.as_bytes()[open..].iter().enumerate() {
        let end = open + n + 1;
        if end - at > FUNCTION_LIMIT {
            return None;
        }
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return parse(&line[at..end]).map(|color| (end, color));
                }
            }
            _ => {}
        }
    }
    None
}

fn name(line: &str, at: usize, end: usize) -> Option<Color> {
    if char_before(line, at) == Some('-')
        || char_at(line, end).is_some_and(|c| is_word(c) || c == '-')
    {
        return None;
    }
    let word = &line[at..end];
    if word.eq_ignore_ascii_case("transparent") {
        return Some(Color::rgba(0, 0, 0, 0));
    }
    // The parser takes hex digits without `#` too: `bad` or `cafe` are
    // no names.
    if !(3..=LONGEST_NAME).contains(&word.len()) || word.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    parse(word)
}

fn parse(text: &str) -> Option<Color> {
    let [r, g, b, a] = csscolorparser::parse(text).ok()?.clamp().to_rgba8();
    Some(Color::rgba(r, g, b, a))
}

/// What a document's swatches were last built from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ColorsKey {
    version: u64,
    server: u64,
    lines: Vec<ops::Range<usize>>,
    formats: Formats,
    frozen: Option<usize>,
}

/// A document's colors: the language server's, moved through edits
/// until its next answer, and how far asking for them is.
#[derive(Debug, Clone, Default)]
pub(crate) struct ColorState {
    server: Inlays,
    /// The version to ask at once its time comes.
    due: Option<(u64, Instant)>,
    /// The version asked last.
    asked: Option<u64>,
    /// The request waiting for its answer and the changes since it was
    /// made.
    asking: Option<(u64, ChangeSet)>,
    key: Option<ColorsKey>,
    /// Each scanned line's colors, char offsets from its start, for the
    /// version and formats they were found in.
    scanned: HashMap<usize, Vec<(usize, Color)>>,
    scanned_for: Option<(u64, Formats)>,
}

impl ColorState {
    /// After `changes` turned `before` into `after` at `version`, which
    /// is raised next: moves the server's colors, the waiting request's
    /// mapping and the scanned lines the changes left alone along.
    pub(crate) fn edited(
        &mut self,
        changes: &ChangeSet,
        before: Option<&Rope>,
        after: &Rope,
        version: u64,
    ) {
        self.server.edited(changes);
        if let Some((_, since)) = &mut self.asking {
            match since.compose(changes) {
                Ok(composed) => *since = composed,
                Err(_) => self.asking = None,
            }
        }
        if changes.is_identity() {
            return;
        }
        match (before, self.scanned_for) {
            (Some(before), Some((at, formats))) if at == version => {
                self.move_scanned(changes, before, after);
                self.scanned_for = Some((version + 1, formats));
            }
            _ => {
                self.scanned.clear();
                self.scanned_for = None;
            }
        }
    }

    /// Drops the scanned lines `changes` touch and renumbers those after
    /// them.
    fn move_scanned(&mut self, changes: &ChangeSet, before: &Rope, after: &Rope) {
        if self.scanned.is_empty() {
            return;
        }
        let mut touched: Vec<(usize, usize, isize)> = Vec::new();
        let (mut old, mut new) = (0, 0);
        let mut run: Option<(usize, usize)> = None;
        let mut close = |run: Option<(usize, usize)>, old: usize, new: usize| {
            if let Some((old_start, _)) = run {
                let first = before.char_to_line(old_start);
                let last = before.char_to_line(old);
                let moved = after.char_to_line(new).cast_signed() - last.cast_signed();
                touched.push((first, last, moved));
            }
        };
        for op in changes.ops() {
            match op {
                Operation::Retain(n) => {
                    close(run.take(), old, new);
                    old += n;
                    new += n;
                }
                Operation::Delete(n) => {
                    run.get_or_insert((old, new));
                    old += n;
                }
                Operation::Insert(text) => {
                    run.get_or_insert((old, new));
                    new += text.chars().count();
                }
            }
        }
        close(run, old, new);
        let scanned = std::mem::take(&mut self.scanned);
        self.scanned = scanned
            .into_iter()
            .filter_map(|(line, found)| {
                let mut moved = 0;
                for &(first, last, by) in &touched {
                    if line < first {
                        break;
                    }
                    if line <= last {
                        return None;
                    }
                    moved = by;
                }
                line.checked_add_signed(moved).map(|line| (line, found))
            })
            .collect();
    }

    /// The swatches of `key`'s lines of `rope`: the server's colors and
    /// the scanned ones not starting where a server color does. The
    /// frozen line keeps the swatches in `shown`.
    fn swatches(&mut self, rope: &Rope, shown: &Inlays, key: &ColorsKey) -> Vec<Inlay> {
        let scanned_for = Some((key.version, key.formats));
        if self.scanned_for != scanned_for {
            self.scanned.clear();
            self.scanned_for = scanned_for;
        }
        let text = rope.slice(..);
        let count = text.len_lines();
        let char_of = |line: usize| {
            if line < count {
                text.line_to_char(line)
            } else {
                text.len_chars() + 1
            }
        };
        let mut swatches = Vec::new();
        let mut taken = Vec::new();
        for range in &key.lines {
            let served = self
                .server
                .between(char_of(range.start), char_of(range.end));
            let mut served = served.into_iter().peekable();
            let mut pos = char_of(range.start);
            for (line, slice) in range.clone().zip(text.lines_at(range.start)) {
                let next = pos + slice.len_chars();
                taken.clear();
                while let Some(inlay) = served.next_if(|inlay| inlay.pos < next.max(pos + 1)) {
                    if Some(line) != key.frozen {
                        taken.push(inlay.pos);
                        swatches.push(inlay.clone());
                    }
                }
                if Some(line) == key.frozen {
                    let chars = pos..next.max(pos + 1);
                    swatches.extend(
                        shown
                            .of(InlaySource::Colors)
                            .iter()
                            .filter(|inlay| chars.contains(&inlay.pos))
                            .cloned(),
                    );
                } else {
                    let found = self
                        .scanned
                        .entry(line)
                        .or_insert_with(|| scan_line(slice, key.formats));
                    for &(offset, color) in found.iter() {
                        if !taken.contains(&(pos + offset)) {
                            swatches.push(swatch(pos + offset, color));
                        }
                    }
                }
                pos = next;
            }
        }
        self.scanned
            .retain(|line, _| key.lines.iter().any(|range| range.contains(line)));
        swatches.sort_by_key(|inlay| inlay.pos);
        swatches
    }

    /// Forgets the server's colors and what was asked.
    fn forget(&mut self, len: usize) {
        self.server.set(InlaySource::Colors, Vec::new(), len);
        self.due = None;
        self.asked = None;
        self.asking = None;
    }
}

fn swatch(pos: usize, color: Color) -> Inlay {
    Inlay {
        pos,
        affinity: Affinity::After,
        content: InlayContent::Swatch { color },
    }
}

/// The colors of a line, each with its char offset from the line's
/// start; none on a line over `HIGHLIGHT_LINE_LIMIT` bytes.
fn scan_line(line: RopeSlice<'_>, formats: Formats) -> Vec<(usize, Color)> {
    if line.len_bytes() > HIGHLIGHT_LINE_LIMIT {
        return Vec::new();
    }
    let content: Cow<'_, str> = line.into();
    let mut found = Vec::new();
    scan(&content, formats, &mut found);
    let (mut chars, mut byte) = (0, 0);
    for (at, _) in &mut found {
        chars += content[byte..*at].chars().count();
        byte = *at;
        *at = chars;
    }
    found
}

impl Editor {
    /// Whether `color-preview` is on.
    #[must_use]
    pub const fn color_preview(&self) -> bool {
        self.color_preview
    }

    pub fn set_color_preview(&mut self, on: bool) {
        self.color_preview = on;
        self.sync_colors();
    }

    /// Whether swatches show this run; `toggle_color_preview` flips it.
    #[must_use]
    pub const fn color_preview_shown(&self) -> bool {
        self.colors_shown
    }

    pub fn set_color_preview_shown(&mut self, shown: bool) {
        self.colors_shown = shown;
        self.sync_colors();
    }

    const fn colors_on(&self) -> bool {
        self.color_preview && self.colors_shown
    }

    fn color_formats(&self, doc: &Document) -> Formats {
        let language = doc.language.as_ref().and_then(|name| {
            self.languages
                .iter()
                .find(|language| &language.name == name)
        });
        Formats::of(language.map_or(&DEFAULT_COLOR_FORMATS[..], |language| {
            language.color_formats()
        }))
    }

    /// The lines of the document on its views' screens with the margin
    /// around them, sorted and merged.
    fn color_lines(&self, document: DocumentId, lines: usize) -> Vec<ops::Range<usize>> {
        let mut ranges: Vec<ops::Range<usize>> = self
            .views
            .values()
            .filter(|v| v.document == document)
            .map(|v| {
                let top = v.top.line.min(lines);
                top.saturating_sub(MARGIN)..(top + v.height + MARGIN).min(lines)
            })
            .collect();
        ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<ops::Range<usize>> = Vec::with_capacity(ranges.len());
        for range in ranges {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        merged
    }

    /// Gives every document the swatches of the colors on its views'
    /// lines, again when what they show moved. In insert mode the line
    /// of the focused view's primary cursor keeps the swatches it had.
    pub(crate) fn sync_colors(&mut self) {
        let frozen = (self.window.mode == Mode::Insert)
            .then(|| {
                let view = self.views.get(&self.window.focused)?;
                let doc = self.documents.get(&view.document)?;
                let text = doc.rope.slice(..);
                let pos = cursor::cursor_position(text, view.selection.primary());
                Some((view.document, text.char_to_line(pos)))
            })
            .flatten();
        let ids: Vec<DocumentId> = self.documents.keys().copied().collect();
        for id in ids {
            let frozen = frozen.filter(|&(at, _)| at == id).map(|(_, line)| line);
            self.sync_document_colors(id, frozen);
        }
    }

    fn sync_document_colors(&mut self, id: DocumentId, frozen: Option<usize>) {
        let Some(doc) = self.documents.get(&id) else {
            return;
        };
        if !self.colors_on() || doc.generated.is_some() {
            let shown = !doc.inlays.of(InlaySource::Colors).is_empty();
            if let Some(doc) = self.documents.get_mut(&id) {
                doc.colors.key = None;
            }
            if shown {
                self.set_inlays(id, InlaySource::Colors, Vec::new()).ok();
            }
            return;
        }
        let key = ColorsKey {
            version: doc.version,
            server: doc.colors.server.generation(),
            lines: self.color_lines(id, doc.rope.len_lines()),
            formats: self.color_formats(doc),
            frozen,
        };
        if doc.colors.key.as_ref() == Some(&key) {
            return;
        }
        let Some(doc) = self.documents.get_mut(&id) else {
            return;
        };
        let swatches = doc.colors.swatches(&doc.rope, &doc.inlays, &key);
        let same = doc.inlays.of(InlaySource::Colors) == swatches.as_slice();
        doc.colors.key = Some(key);
        if !same {
            self.set_inlays(id, InlaySource::Colors, swatches).ok();
        }
    }

    /// Asks the language servers for the colors of documents never asked
    /// or edited since; an edited one waits until no edit came for
    /// `COLORS_DEBOUNCE`.
    pub(crate) fn queue_document_colors(&mut self) {
        let now = Instant::now();
        let on = self.colors_on();
        let mut asks = Vec::new();
        for (&document, doc) in &mut self.documents {
            let served = doc
                .features
                .as_ref()
                .is_some_and(|features| features.document_colors);
            if !on || !served {
                if doc.colors.asked.is_some() || !doc.colors.server.is_empty() {
                    let len = doc.rope.len_chars();
                    doc.colors.forget(len);
                }
                continue;
            }
            let colors = &mut doc.colors;
            if colors.asked == Some(doc.version) {
                colors.due = None;
                continue;
            }
            if colors.asked.is_none() {
                asks.push(document);
            } else if colors.due.is_none_or(|(version, _)| version != doc.version) {
                colors.due = Some((doc.version, now + COLORS_DEBOUNCE));
            }
        }
        for document in asks {
            self.ask_colors(document);
        }
    }

    fn ask_colors(&mut self, document: DocumentId) {
        self.flush_changes(document);
        self.colors_serial += 1;
        let seq = self.colors_serial;
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        let len = doc.rope.len_chars();
        doc.colors.due = None;
        doc.colors.asked = Some(doc.version);
        doc.colors.asking = Some((seq, ChangeSet::identity(len)));
        self.requests.push(Request::DocumentColors {
            document,
            seq,
            text: doc.rope.clone(),
        });
    }

    /// When an edited document's colors are due.
    pub(crate) fn colors_deadline(&self) -> Option<Instant> {
        self.documents
            .values()
            .filter_map(|doc| doc.colors.due.map(|(_, at)| at))
            .min()
    }

    /// Asks for the colors due at `now`.
    pub(crate) fn colors_tick(&mut self, now: Instant) {
        let due: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, doc)| doc.colors.due.is_some_and(|(_, at)| at <= now))
            .map(|(&id, _)| id)
            .collect();
        for document in due {
            self.ask_colors(document);
        }
    }

    /// The answer to `Request::DocumentColors` `seq`: each color's start
    /// in chars of the text asked on. Moved through the edits made since,
    /// it replaces the document's server colors; an answer to an older
    /// request is dropped.
    pub fn document_colors_result(
        &mut self,
        document: DocumentId,
        seq: u64,
        colors: Vec<(usize, Color)>,
    ) {
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        let Some((asked, since)) = doc.colors.asking.take() else {
            return;
        };
        if asked != seq {
            doc.colors.asking = Some((asked, since));
            return;
        }
        let mut server = Inlays::default();
        let inlays = colors
            .into_iter()
            .map(|(pos, color)| swatch(pos, color))
            .collect();
        server.set(InlaySource::Colors, inlays, since.len_before());
        server.edited(&since);
        let kept = server.of(InlaySource::Colors).to_vec();
        let len = doc.rope.len_chars();
        doc.colors.server.set(InlaySource::Colors, kept, len);
        self.sync_colors();
    }
}

#[allow(clippy::unnecessary_wraps)]
fn toggle_color_preview(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    let shown = !editor.color_preview_shown();
    editor.set_color_preview_shown(shown);
    editor.set_message(if shown {
        "color preview shown"
    } else {
        "color preview hidden"
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [ColorFormat; 4] = [
        ColorFormat::Hex,
        ColorFormat::HexShort,
        ColorFormat::Functions,
        ColorFormat::Names,
    ];

    fn found(line: &str, formats: &[ColorFormat]) -> Vec<(usize, [u8; 4])> {
        scan_colors(line, formats)
            .into_iter()
            .map(|(at, color)| (at, color.0))
            .collect()
    }

    fn one(line: &str) -> Option<[u8; 4]> {
        match found(line, &ALL).as_slice() {
            [(0, color)] => Some(*color),
            _ => None,
        }
    }

    #[test]
    fn hex_takes_six_and_eight_digits_and_short_ones_when_asked() {
        let hex = [ColorFormat::Hex];
        assert_eq!(
            found("#1e66f5 #1e66f580", &hex),
            [(0, [0x1e, 0x66, 0xf5, 0xff]), (8, [0x1e, 0x66, 0xf5, 0x80])]
        );
        assert_eq!(found("#fff #ffff", &hex), []);
        assert_eq!(
            found("#fff #f008", &[ColorFormat::HexShort]),
            [(0, [0xff; 4]), (5, [0xff, 0, 0, 0x88])]
        );
        assert_eq!(found("#12345 #1234567 #123456789", &ALL), []);
    }

    #[test]
    fn hex_needs_no_word_or_entity_around_it() {
        assert_eq!(found("&#123; a#fff #fffg _#fff", &ALL), []);
        for line in ["#1e66f5;", "\"#1e66f5\"", "(#1e66f5)", "x: #1e66f5"] {
            assert_eq!(found(line, &ALL).len(), 1, "{line}");
        }
        assert_eq!(found("url(#id)", &ALL), []);
        assert_eq!(found("#decade", &[ColorFormat::Hex]).len(), 1);
    }

    #[test]
    fn functions_take_both_syntaxes_any_case() {
        let red = Some([0xff, 0, 0, 0xff]);
        for line in [
            "rgb(255, 0, 0)",
            "rgb(255 0 0)",
            "RGB(100% 0% 0%)",
            "rgba(255, 0, 0, 1)",
            "rgb(255 0 0 / 1)",
            "hsl(0, 100%, 50%)",
            "hsl(0deg 100% 50%)",
            "hsla(0turn 100% 50% / 100%)",
            "hwb(0 0% 0%)",
            "color(srgb 1 0 0)",
        ] {
            assert_eq!(one(line), red, "{line}");
        }
        for line in [
            "lab(54.29 80.8 69.89)",
            "lch(54.29 106.84 40.85)",
            "oklab(0.628 0.2249 0.1258)",
            "oklch(0.628 0.2577 29.23)",
        ] {
            assert!(one(line).is_some(), "{line}");
        }
        assert_eq!(one("rgb(255 0 0 / 50%)"), Some([0xff, 0, 0, 0x80]));
    }

    #[test]
    fn functions_need_a_closed_paren_a_known_name_and_room() {
        assert_eq!(found("rgb(255, 0, 0", &ALL), []);
        assert_eq!(found("rgbx(255, 0, 0)", &ALL), []);
        assert_eq!(found("xrgb(255, 0, 0)", &ALL), []);
        assert_eq!(found("rgb(nope)", &ALL), []);
        let long = format!("rgb(255,{}0,0)", " ".repeat(FUNCTION_LIMIT));
        assert_eq!(found(&long, &ALL), []);
        let fits = format!("rgb(255,{}0,0)", " ".repeat(FUNCTION_LIMIT - 12));
        assert_eq!(fits.len(), FUNCTION_LIMIT);
        assert_eq!(one(&fits), Some([0xff, 0, 0, 0xff]));
        let late = format!("{}rgb(255, 0, 0)", "x ".repeat(FUNCTION_LIMIT));
        assert_eq!(
            found(&late, &ALL),
            [(2 * FUNCTION_LIMIT, [0xff, 0, 0, 0xff])]
        );
        assert_eq!(found("rgb(255, 0, 0)", &[ColorFormat::Hex]), []);
    }

    #[test]
    fn names_are_whole_words_any_case() {
        let names = [ColorFormat::Names];
        assert_eq!(
            found("red Blue REBECCAPURPLE", &names),
            [
                (0, [0xff, 0, 0, 0xff]),
                (4, [0, 0, 0xff, 0xff]),
                (9, [0x66, 0x33, 0x99, 0xff])
            ]
        );
        assert_eq!(found("transparent", &names), [(0, [0, 0, 0, 0])]);
        assert_eq!(
            found("red-500 bg-red reds redx _red currentcolor canvas", &names),
            []
        );
        assert_eq!(found("bad cafe fade", &names), []);
        assert_eq!(found("red", &[ColorFormat::Hex]), []);
    }

    #[test]
    fn offsets_are_bytes_after_wide_chars() {
        assert_eq!(found("é #ffffff", &ALL), [(3, [0xff; 4])]);
        assert_eq!(found("🎨 red", &ALL), [(5, [0xff, 0, 0, 0xff])]);
    }

    #[test]
    fn formats_come_from_the_list() {
        assert_eq!(Formats::of(&[]), Formats::default());
        assert_eq!(
            Formats::of(&DEFAULT_COLOR_FORMATS),
            Formats {
                hex: true,
                functions: true,
                ..Formats::default()
            }
        );
    }
}

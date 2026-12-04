//! Snippet syntax of language server completion items: the text it
//! inserts with its tabstops and their mirrors, variables resolved, the
//! indentation of its lines, and the session that walks the tabstops
//! after an accept.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_core::{Assoc, ChangeSet, Edit, Operation, Range, Selection, Transaction};

use crate::command::{Command, Context, Scope};
use crate::completion;
use crate::cursor;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::indent;
use crate::mode::Mode;
use crate::motion::{Class, class_of};
use crate::register::CLIPBOARD;
use crate::view::ViewId;

/// Snippet text with its tabstops, ranges in chars of `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    /// By index, the final stop (`$0`, else the end) last.
    pub stops: Vec<Tabstop>,
}

/// A tabstop: every place its index appears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tabstop {
    pub index: u32,
    /// Its mirrors in order of appearance; equal text in each.
    pub ranges: Vec<(usize, usize)>,
    pub choices: Option<Vec<String>>,
}

impl Snippet {
    /// The first range of the final stop.
    #[must_use]
    pub fn final_pos(&self) -> usize {
        self.stops
            .last()
            .and_then(|stop| stop.ranges.first())
            .map_or_else(|| self.text.chars().count(), |&(start, _)| start)
    }

    /// Each line after the first starts with `base`; every tab of the
    /// text becomes `unit`. Ranges move with their text: one starting at
    /// a line start begins after `base`.
    #[must_use]
    pub fn indented(self, base: &str, unit: &str) -> Self {
        if !self.text.contains(['\n', '\t']) {
            return self;
        }
        let (base_len, unit_len) = (base.chars().count(), unit.chars().count());
        let mut text = String::with_capacity(self.text.len());
        let mut map = Vec::with_capacity(self.text.len() + 1);
        let mut len = 0;
        for c in self.text.chars() {
            map.push(len);
            match c {
                '\t' => {
                    text.push_str(unit);
                    len += unit_len;
                }
                '\n' => {
                    text.push('\n');
                    text.push_str(base);
                    len += 1 + base_len;
                }
                c => {
                    text.push(c);
                    len += 1;
                }
            }
        }
        map.push(len);
        let at = |pos: usize| map.get(pos).copied().unwrap_or(len);
        let stops = self
            .stops
            .into_iter()
            .map(|stop| Tabstop {
                ranges: stop
                    .ranges
                    .iter()
                    .map(|&(start, end)| (at(start), at(end)))
                    .collect(),
                ..stop
            })
            .collect();
        Self { text, stops }
    }
}

/// Snippet syntax as plain text, as completion inserted it before
/// tabstops: tabstops dropped, placeholders and variables replaced by
/// their default, the first of a choice kept; with the char offset of the
/// first `$0`, if there is one.
#[must_use]
pub fn plain(snippet: &str) -> (String, Option<usize>) {
    let nodes = Parser::new(snippet).nodes(false);
    let mut out = Out::default();
    let mut cursor = None;
    plain_nodes(&nodes, &mut out, &mut cursor);
    (out.text, cursor)
}

/// Snippet syntax with its tabstops, variables looked up in `variable`:
/// `None` for a name it does not know, which becomes a placeholder with
/// that name. A tabstop's text is that of its first placeholder or
/// choice; its other places mirror it. Transforms insert their text
/// untransformed.
#[must_use]
pub fn parse(snippet: &str, variable: &dyn Fn(&str) -> Option<String>) -> Snippet {
    let mut parser = Parser::new(snippet);
    let mut nodes = parser.nodes(false);
    let mut next = max_index(&nodes).saturating_add(1);
    resolve(&mut nodes, variable, &mut next, &mut parser.ids);
    let mut defs = HashMap::new();
    definitions(&nodes, &mut defs);
    let session = Session {
        defs,
        stops: Vec::new(),
    };
    let mut render = Render {
        session,
        out: Out::default(),
        open: Vec::new(),
    };
    render.nodes(&nodes);
    let Render { session, out, .. } = render;
    let len = out.len;
    let mut by_index: Vec<Tabstop> = Vec::new();
    for (index, range) in session.stops {
        if let Some(stop) = by_index.iter_mut().find(|stop| stop.index == index) {
            stop.ranges.push(range);
        } else {
            let choices = session.defs.get(&index).and_then(|def| def.choices.clone());
            by_index.push(Tabstop {
                index,
                ranges: vec![range],
                choices,
            });
        }
    }
    let chars: Vec<char> = out.text.chars().collect();
    for stop in &mut by_index {
        let text = |(a, b): (usize, usize)| &chars[a..b];
        let first = text(stop.ranges[0]);
        stop.ranges.retain(|&range| text(range) == first);
    }
    by_index.sort_by_key(|stop| stop.index.wrapping_sub(1));
    match by_index.last_mut() {
        Some(last) if last.index == 0 => last.ranges.truncate(1),
        _ => by_index.push(Tabstop {
            index: 0,
            ranges: vec![(len, len)],
            choices: None,
        }),
    }
    Snippet {
        text: out.text,
        stops: by_index,
    }
}

#[derive(Debug, Clone)]
enum Node {
    Text(String),
    Stop {
        id: usize,
        index: u32,
        body: Option<Vec<Self>>,
        choices: Option<Vec<String>>,
        transform: bool,
    },
    Var {
        name: String,
        body: Option<Vec<Self>>,
        transform: bool,
    },
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    ids: usize,
}

impl Parser {
    fn new(snippet: &str) -> Self {
        Self {
            chars: snippet.chars().collect(),
            at: 0,
            ids: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn nodes(&mut self, nested: bool) -> Vec<Node> {
        let mut nodes = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.peek() {
            match c {
                '\\' if self
                    .chars
                    .get(self.at + 1)
                    .is_some_and(|next| matches!(next, '$' | '}' | '\\' | ',' | '|')) =>
                {
                    text.push(self.chars[self.at + 1]);
                    self.at += 2;
                }
                '}' if nested => break,
                '$' => {
                    self.at += 1;
                    match self.dollar() {
                        Node::Text(more) => text.push_str(&more),
                        node => {
                            if !text.is_empty() {
                                nodes.push(Node::Text(std::mem::take(&mut text)));
                            }
                            nodes.push(node);
                        }
                    }
                }
                c => {
                    text.push(c);
                    self.at += 1;
                }
            }
        }
        if !text.is_empty() {
            nodes.push(Node::Text(text));
        }
        nodes
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> String {
        self.at = self.at.min(self.chars.len());
        let start = self.at;
        while self.peek().is_some_and(&keep) {
            self.at += 1;
        }
        self.chars[start..self.at].iter().collect()
    }

    fn stop(&mut self, index: &str, body: Option<Vec<Node>>, choices: Option<Vec<String>>) -> Node {
        self.ids += 1;
        Node::Stop {
            id: self.ids,
            index: index.parse().unwrap_or(u32::MAX),
            body,
            choices,
            transform: false,
        }
    }

    /// After a `$`.
    fn dollar(&mut self) -> Node {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let index = self.take_while(|c| c.is_ascii_digit());
                self.stop(&index, None, None)
            }
            Some('{') => {
                self.at += 1;
                let tabstop = self.peek().is_some_and(|c| c.is_ascii_digit());
                let id = if tabstop {
                    self.take_while(|c| c.is_ascii_digit())
                } else {
                    self.take_while(|c| c.is_ascii_alphanumeric() || c == '_')
                };
                if id.is_empty() {
                    return Node::Text("${".to_owned());
                }
                let (body, choices, transform) = match self.peek() {
                    Some('}') => {
                        self.at += 1;
                        (None, None, false)
                    }
                    Some(':') => {
                        self.at += 1;
                        let body = self.nodes(true);
                        self.at += 1;
                        (Some(body), None, false)
                    }
                    Some('|') => {
                        self.at += 1;
                        let choices = self.choices();
                        if self.peek() == Some('}') {
                            self.at += 1;
                        }
                        (None, Some(choices), false)
                    }
                    Some('/') => {
                        self.at += 1;
                        self.skip_transform();
                        (None, None, true)
                    }
                    _ => {
                        while self.peek().is_some_and(|c| c != '}') {
                            self.at += 1;
                        }
                        self.at += 1;
                        return Node::Text(String::new());
                    }
                };
                if tabstop {
                    let mut node = self.stop(&id, body, choices);
                    if let Node::Stop { transform: t, .. } = &mut node {
                        *t = transform;
                    }
                    node
                } else {
                    let body = choices
                        .map(|choices| {
                            vec![Node::Text(choices.into_iter().next().unwrap_or_default())]
                        })
                        .or(body);
                    Node::Var {
                        name: id,
                        body,
                        transform,
                    }
                }
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => Node::Var {
                name: self.take_while(|c| c.is_ascii_alphanumeric() || c == '_'),
                body: None,
                transform: false,
            },
            _ => Node::Text("$".to_owned()),
        }
    }

    /// After a transform's first `/`: its regex, its format, whose
    /// `${…}` may hold a `/`, its options and the closing `}`.
    fn skip_transform(&mut self) {
        let mut slashes = 0;
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                '\\' => self.at += 1,
                '/' => {
                    slashes += 1;
                    if slashes == 2 {
                        break;
                    }
                }
                '$' if slashes == 1 && self.peek() == Some('{') => {
                    while let Some(c) = self.peek() {
                        self.at += 1;
                        if c == '}' {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        while self.peek().is_some_and(|c| c != '}') {
            self.at += 1;
        }
        self.at += 1;
    }

    /// The options of a choice, after its `|` and through its closing
    /// `|`.
    fn choices(&mut self) -> Vec<String> {
        let mut choices = vec![String::new()];
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                '\\' => {
                    if let Some(next) = self.peek() {
                        if let Some(choice) = choices.last_mut() {
                            choice.push(next);
                        }
                        self.at += 1;
                    }
                }
                ',' => choices.push(String::new()),
                '|' => break,
                c => {
                    if let Some(choice) = choices.last_mut() {
                        choice.push(c);
                    }
                }
            }
        }
        choices
    }
}

#[derive(Default)]
struct Out {
    text: String,
    len: usize,
}

impl Out {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.len += text.chars().count();
    }
}

fn plain_nodes(nodes: &[Node], out: &mut Out, cursor: &mut Option<usize>) {
    for node in nodes {
        match node {
            Node::Text(text) => out.push(text),
            Node::Stop {
                index,
                body,
                choices,
                ..
            } => {
                if *index == 0 && cursor.is_none() {
                    *cursor = Some(out.len);
                }
                if let Some(body) = body {
                    plain_nodes(body, out, cursor);
                } else if let Some(first) = choices.as_ref().and_then(|c| c.first()) {
                    out.push(first);
                }
            }
            Node::Var { body, .. } => {
                if let Some(body) = body {
                    plain_nodes(body, out, cursor);
                }
            }
        }
    }
}

fn max_index(nodes: &[Node]) -> u32 {
    nodes
        .iter()
        .map(|node| match node {
            Node::Text(_) => 0,
            Node::Stop { index, body, .. } => {
                let inner = body.as_deref().map_or(0, max_index);
                if *index == u32::MAX {
                    inner
                } else {
                    (*index).max(inner)
                }
            }
            Node::Var { body, .. } => body.as_deref().map_or(0, max_index),
        })
        .max()
        .unwrap_or(0)
}

/// Variables replaced: a known one by its value, or by its default when
/// empty; an unknown one by its default, else by a new placeholder with
/// its name.
fn resolve(
    nodes: &mut Vec<Node>,
    variable: &dyn Fn(&str) -> Option<String>,
    next: &mut u32,
    ids: &mut usize,
) {
    let old = std::mem::take(nodes);
    for node in old {
        match node {
            Node::Var {
                name,
                body,
                transform,
            } => {
                let value = variable(&name);
                match (value, body) {
                    (Some(value), _) if !value.is_empty() => nodes.push(Node::Text(value)),
                    (Some(_), None) => {}
                    (None, None) => {
                        *ids += 1;
                        let index = *next;
                        *next = next.saturating_add(1);
                        nodes.push(Node::Stop {
                            id: *ids,
                            index,
                            body: Some(vec![Node::Text(name)]),
                            choices: None,
                            transform,
                        });
                    }
                    (_, Some(mut body)) => {
                        resolve(&mut body, variable, next, ids);
                        nodes.extend(body);
                    }
                }
            }
            Node::Stop {
                id,
                index,
                mut body,
                choices,
                transform,
            } => {
                if let Some(body) = &mut body {
                    resolve(body, variable, next, ids);
                }
                nodes.push(Node::Stop {
                    id,
                    index,
                    body,
                    choices,
                    transform,
                });
            }
            text @ Node::Text(_) => nodes.push(text),
        }
    }
}

/// What defines a tabstop's text: its first placeholder or choice.
#[derive(Debug, Clone)]
struct Definition {
    id: usize,
    body: Option<Vec<Node>>,
    choices: Option<Vec<String>>,
}

fn definitions(nodes: &[Node], defs: &mut HashMap<u32, Definition>) {
    for node in nodes {
        if let Node::Stop {
            id,
            index,
            body,
            choices,
            transform: false,
        } = node
        {
            if (body.is_some() || choices.is_some()) && !defs.contains_key(index) {
                defs.insert(
                    *index,
                    Definition {
                        id: *id,
                        body: body.clone(),
                        choices: choices.clone(),
                    },
                );
            }
            if let Some(body) = body {
                definitions(body, defs);
            }
        }
    }
}

struct Session {
    defs: HashMap<u32, Definition>,
    stops: Vec<(u32, (usize, usize))>,
}

impl Session {
    /// The text tabstop `index` holds, flat; empty for one already being
    /// rendered, so a placeholder holding its own index ends.
    fn text_of(&self, index: u32, open: &mut Vec<u32>) -> String {
        if open.contains(&index) {
            return String::new();
        }
        let Some(def) = self.defs.get(&index) else {
            return String::new();
        };
        if let Some(first) = def.choices.as_ref().and_then(|c| c.first()) {
            return first.clone();
        }
        open.push(index);
        let text = def
            .body
            .as_deref()
            .map_or_else(String::new, |body| self.flat(body, open));
        open.pop();
        text
    }

    fn flat(&self, nodes: &[Node], open: &mut Vec<u32>) -> String {
        nodes
            .iter()
            .map(|node| match node {
                Node::Text(text) => text.clone(),
                Node::Stop { index, .. } => self.text_of(*index, open),
                Node::Var { .. } => String::new(),
            })
            .collect()
    }
}

struct Render {
    session: Session,
    out: Out,
    /// The indices whose placeholders are being rendered; their own
    /// index inside them is dropped, as its text could not equal theirs.
    open: Vec<u32>,
}

impl Render {
    fn nodes(&mut self, nodes: &[Node]) {
        for node in nodes {
            match node {
                Node::Text(text) => self.out.push(text),
                Node::Stop { index, .. } if self.open.contains(index) => {}
                Node::Stop {
                    id, index, body, ..
                } => {
                    let start = self.out.len;
                    let defining = self
                        .session
                        .defs
                        .get(index)
                        .is_some_and(|def| def.id == *id);
                    match body {
                        Some(body) if defining => {
                            self.open.push(*index);
                            self.nodes(body);
                            self.open.pop();
                        }
                        _ => {
                            let text = self.session.text_of(*index, &mut Vec::new());
                            self.out.push(&text);
                        }
                    }
                    self.session.stops.push((*index, (start, self.out.len)));
                }
                Node::Var { .. } => {}
            }
        }
    }
}

/// What snippet variables read at an accept.
#[derive(Debug, Clone)]
pub struct Variables {
    pub path: Option<PathBuf>,
    /// The cursor's line, from 0, and its text without the line break.
    pub line: usize,
    pub line_text: String,
    /// The word at the cursor.
    pub word: String,
    /// The `+` register.
    pub clipboard: String,
    pub now: jiff::ZonedDateTime,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

impl Variables {
    /// The value of the variable `name`; `None` for a name not known.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<String> {
        let path = self.path.as_deref();
        let lossy = |s: Option<&std::ffi::OsStr>| {
            s.map_or_else(String::new, |s| s.to_string_lossy().into_owned())
        };
        let now = &self.now;
        let month = usize::try_from(now.month() - 1).unwrap_or(0);
        let day = usize::try_from(now.weekday().to_monday_zero_offset()).unwrap_or(0);
        Some(match name {
            "TM_FILENAME" => lossy(path.and_then(|p| p.file_name())),
            "TM_FILENAME_BASE" => lossy(path.and_then(|p| p.file_stem())),
            "TM_DIRECTORY" => lossy(path.and_then(Path::parent).map(Path::as_os_str)),
            "TM_FILEPATH" => lossy(path.map(Path::as_os_str)),
            "TM_LINE_INDEX" => self.line.to_string(),
            "TM_LINE_NUMBER" => (self.line + 1).to_string(),
            "TM_CURRENT_LINE" => self.line_text.clone(),
            "TM_CURRENT_WORD" => self.word.clone(),
            "TM_SELECTED_TEXT" => String::new(),
            "CLIPBOARD" => self.clipboard.clone(),
            "CURRENT_YEAR" => format!("{:04}", now.year()),
            "CURRENT_YEAR_SHORT" => format!("{:02}", now.year().rem_euclid(100)),
            "CURRENT_MONTH" => format!("{:02}", now.month()),
            "CURRENT_MONTH_NAME" => MONTHS[month].to_owned(),
            "CURRENT_MONTH_NAME_SHORT" => MONTHS[month][..3].to_owned(),
            "CURRENT_DATE" => format!("{:02}", now.day()),
            "CURRENT_DAY_NAME" => DAYS[day].to_owned(),
            "CURRENT_DAY_NAME_SHORT" => DAYS[day][..3].to_owned(),
            "CURRENT_HOUR" => format!("{:02}", now.hour()),
            "CURRENT_MINUTE" => format!("{:02}", now.minute()),
            "CURRENT_SECOND" => format!("{:02}", now.second()),
            "CURRENT_SECONDS_UNIX" => now.timestamp().as_second().to_string(),
            "CURRENT_TIMEZONE_OFFSET" => {
                let seconds = now.offset().seconds();
                let sign = if seconds < 0 { '-' } else { '+' };
                let minutes = seconds.unsigned_abs() / 60;
                format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
            }
            "UUID" => uuid(),
            _ => return None,
        })
    }
}

/// A random version 4 UUID.
fn uuid() -> String {
    let high = RandomState::new().hash_one(0_u8);
    let low = RandomState::new().hash_one(1_u8);
    let bits =
        (u128::from(high) << 64 | u128::from(low)) & !(0xf000_u128 << 64) | (0x4000_u128 << 64);
    let bits = bits & !(0xc000_u128 << 48) | (0x8000_u128 << 48);
    let hex = format!("{bits:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The experiment that turns snippet sessions on.
pub const EXPERIMENT: &str = "snippets";

pub(crate) const BUILTIN: [Command; 3] = [
    Command {
        name: "exp_snippets_next",
        doc: "Go to the snippet's next tabstop; from the last, to its end.",
        run: next,
        scope: Scope::Text,
    },
    Command {
        name: "exp_snippets_prev",
        doc: "Go to the snippet's previous tabstop.",
        run: prev,
        scope: Scope::Text,
    },
    Command {
        name: "exp_snippets_end",
        doc: "Stop walking the snippet's tabstops.",
        run: end,
        scope: Scope::Text,
    },
];

/// Commands whose first edit on a selected placeholder is deleting it.
const DELETING: [&str; 2] = ["delete_char_backward", "delete_char_forward"];

/// Commands that replace a selected placeholder with what they insert.
const REPLACING: [&str; 8] = [
    "insert_newline",
    "insert_register",
    "insert_tab",
    "paste_after",
    "paste_before",
    "paste_clipboard_after",
    "paste_clipboard_before",
    "replace_with_yanked",
];

fn next(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().snippet_step(true).map(|_| ())
}

fn prev(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().snippet_step(false).map(|_| ())
}

#[allow(clippy::unnecessary_wraps)]
fn end(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().window.snippet = None;
    Ok(())
}

/// The tabstops of an accepted snippet while they are walked, in every
/// copy the accept made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnippetSession {
    view: ViewId,
    document: DocumentId,
    /// Each copy's whole text.
    copies: Vec<(usize, usize)>,
    /// By index, the final stop last.
    stops: Vec<SessionStop>,
    active: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionStop {
    /// Its ranges in every copy.
    ranges: Vec<(usize, usize)>,
    choices: Option<Vec<String>>,
}

impl SnippetSession {
    /// `None` for snippets with the final stop alone.
    fn new(view: ViewId, document: DocumentId, copies: &[(usize, Snippet)]) -> Option<Self> {
        let first = &copies.first()?.1;
        if first.stops.len() < 2 {
            return None;
        }
        let stops = (0..first.stops.len())
            .map(|n| SessionStop {
                ranges: copies
                    .iter()
                    .filter_map(|(at, snippet)| Some((at, snippet.stops.get(n)?)))
                    .flat_map(|(at, stop)| {
                        stop.ranges
                            .iter()
                            .map(move |&(start, end)| (at + start, at + end))
                    })
                    .collect(),
                choices: first.stops[n].choices.clone(),
            })
            .collect();
        Some(Self {
            view,
            document,
            copies: copies
                .iter()
                .map(|(at, snippet)| (*at, at + snippet.text.chars().count()))
                .collect(),
            stops,
            active: 0,
        })
    }

    /// The selection on stop `n`: a placeholder selected from its end
    /// back to its start, so the cursor is where typing goes; the copy of
    /// the cursor at `primary` primary.
    fn selection(&self, n: usize, primary: usize) -> Option<Selection> {
        let stop = self.stops.get(n)?;
        let copy = self
            .copies
            .iter()
            .find(|&&(start, end)| start <= primary && primary <= end);
        let primary = copy
            .and_then(|&(start, end)| {
                stop.ranges
                    .iter()
                    .position(|&(a, b)| start <= a && b <= end)
            })
            .unwrap_or(0);
        let ranges = stop
            .ranges
            .iter()
            .map(|&(start, end)| Range::new(end, start))
            .collect();
        Selection::new(ranges, primary).ok()
    }

    fn contains(&self, pos: usize) -> bool {
        self.copies
            .iter()
            .any(|&(start, end)| start <= pos && pos <= end)
    }

    /// Whether `changes` touch a tabstop: an edit inside one or at its
    /// edge.
    fn touched_by(&self, changes: &ChangeSet) -> bool {
        let mut pos = 0;
        for op in changes.ops() {
            let span = match op {
                Operation::Retain(n) => {
                    pos += n;
                    continue;
                }
                Operation::Delete(n) => {
                    let span = (pos, pos + n);
                    pos += n;
                    span
                }
                Operation::Insert(_) => (pos, pos),
            };
            let touches = self
                .stops
                .iter()
                .flat_map(|stop| &stop.ranges)
                .any(|&(start, end)| span.0 <= end && start <= span.1);
            if touches {
                return true;
            }
        }
        false
    }

    /// Ranges mapped through `changes`: the active stop's and the copies'
    /// grow with text inserted at their edges, the others' do not.
    fn map(&mut self, changes: &ChangeSet) {
        let grow = |(start, end): (usize, usize)| {
            (
                changes.map_pos(start, Assoc::Before),
                changes.map_pos(end, Assoc::After),
            )
        };
        let keep = |(start, end): (usize, usize)| {
            let start = changes.map_pos(start, Assoc::After);
            (start, changes.map_pos(end, Assoc::Before).max(start))
        };
        for copy in &mut self.copies {
            *copy = grow(*copy);
        }
        let active = self.active;
        for (n, stop) in self.stops.iter_mut().enumerate() {
            for range in &mut stop.ranges {
                *range = if n == active {
                    grow(*range)
                } else {
                    keep(*range)
                };
            }
        }
    }
}

impl Editor {
    /// Whether accepting a snippet item starts a session.
    pub(crate) fn snippets_on(&self) -> bool {
        self.experiment(EXPERIMENT)
    }

    /// The tabstop ranges of the session in `view`, the final stop left
    /// out, for drawing.
    #[must_use]
    pub fn snippet_marks(&self, view: ViewId) -> Vec<(usize, usize)> {
        let Some(session) = self.window.snippet.as_ref().filter(|s| s.view == view) else {
            return Vec::new();
        };
        let mut marks: Vec<(usize, usize)> = session.stops[..session.stops.len() - 1]
            .iter()
            .flat_map(|stop| stop.ranges.iter().copied())
            .collect();
        marks.sort_unstable();
        marks.dedup();
        marks
    }

    /// Whether a snippet session runs in the focused view.
    #[must_use]
    pub fn in_snippet(&self) -> bool {
        self.window
            .snippet
            .as_ref()
            .is_some_and(|session| session.view == self.window.focused)
    }

    /// The text a snippet item inserts at `from` in `text` of `document`:
    /// its variables read there, its lines after the first indented as
    /// the line of `from`.
    pub(crate) fn snippet_at(
        &self,
        document: DocumentId,
        snippet: &str,
        from: usize,
        now: &jiff::ZonedDateTime,
    ) -> Snippet {
        let Some(doc) = self.documents.get(&document) else {
            return parse(snippet, &|_| None);
        };
        let text = doc.text().slice(..);
        let line = cursor::line_of(text, from);
        let line_text: String = text
            .line(line)
            .chars()
            .filter(|&c| c != '\n' && c != '\r')
            .collect();
        let start = completion::word_start(text, from);
        let mut end = from;
        while end < text.len_chars() && class_of(text.char(end)) == Class::Word {
            end += 1;
        }
        let clipboard = self
            .registers
            .get(CLIPBOARD)
            .map_or_else(String::new, |values| {
                values
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        let variables = Variables {
            path: doc.path().map(Path::to_path_buf),
            line,
            line_text,
            word: text.slice(start..end).to_string(),
            clipboard,
            now: now.clone(),
        };
        let base = indent::leading_whitespace(text, line, from);
        parse(snippet, &|name| variables.get(name)).indented(&base, doc.indent_unit().as_str())
    }

    /// The snippet of `item_text` at each of the accept's `edits` that
    /// `mains` names, each edit made to insert it.
    pub(crate) fn snippet_copies(
        &self,
        document: DocumentId,
        item_text: &str,
        edits: &mut [Edit],
        mains: &[usize],
    ) -> Vec<(usize, Snippet)> {
        let now = jiff::ZonedDateTime::now();
        let mut copies = Vec::new();
        for &n in mains {
            let Some(edit) = edits.get_mut(n) else {
                continue;
            };
            let snippet = self.snippet_at(document, item_text, edit.from, &now);
            *edit = Edit::replace(edit.from, edit.to, snippet.text.clone());
            copies.push((edit.from, snippet));
        }
        copies
    }

    /// After an accept put `copies` (each at its char in the text now)
    /// into `document` from `view`: the session on their first tabstop,
    /// unless they hold the final stop alone.
    pub(crate) fn start_snippet(
        &mut self,
        view: ViewId,
        document: DocumentId,
        copies: &[(usize, Snippet)],
    ) -> Result<(), EditorError> {
        self.window.snippet = SnippetSession::new(view, document, copies);
        if self.window.snippet.is_some() {
            self.select_stop(0)?;
        }
        Ok(())
    }

    /// Selects stop `n` of the session and offers its choices.
    fn select_stop(&mut self, n: usize) -> Result<(), EditorError> {
        let Some(session) = &mut self.window.snippet else {
            return Ok(());
        };
        session.active = n;
        let view = session.view;
        let primary = self
            .views
            .get(&view)
            .zip(self.documents.get(&session.document))
            .map_or(0, |(v, doc)| {
                cursor::cursor_position(doc.text().slice(..), v.selection().primary())
            });
        let Some(selection) = session.selection(n, primary) else {
            return Ok(());
        };
        let choices = session.stops[n].choices.clone();
        let start = selection.primary().from();
        self.set_selection(view, selection)?;
        if let Some(choices) = choices.filter(|choices| choices.len() > 1) {
            self.open_choice_menu(start, &choices);
        }
        Ok(())
    }

    /// Moves to the next or previous tabstop; past the last one, to the
    /// final stop, ending the session. False without a session here.
    pub(crate) fn snippet_step(&mut self, forward: bool) -> Result<bool, EditorError> {
        self.settle_snippet();
        if !self.in_snippet() {
            return Ok(false);
        }
        let Some(session) = &self.window.snippet else {
            return Ok(false);
        };
        let last = session.stops.len() - 1;
        let n = if forward {
            session.active + 1
        } else {
            session.active.saturating_sub(1)
        };
        if n < last {
            self.window.popups.close_completion();
            self.select_stop(n)?;
            return Ok(true);
        }
        let ends: Vec<Range> = session.stops[last]
            .ranges
            .iter()
            .map(|&(_, end)| Range::point(end))
            .collect();
        let view = session.view;
        self.window.snippet = None;
        self.window.popups.close_completion();
        if let Ok(selection) = Selection::new(ends, 0) {
            self.set_selection(view, selection)?;
        }
        Ok(true)
    }

    /// Ends the session when its view lost focus or its document, insert
    /// mode was left or the cursor left the snippet.
    pub(crate) fn settle_snippet(&mut self) {
        let Some(session) = &self.window.snippet else {
            return;
        };
        let here = self
            .views
            .get(&session.view)
            .filter(|view| view.document() == session.document)
            .zip(self.documents.get(&session.document));
        let inside = here.is_some_and(|(view, doc)| {
            session.contains(cursor::cursor_position(
                doc.text().slice(..),
                view.selection().primary(),
            ))
        });
        if !inside || session.view != self.window.focused || self.window.mode != Mode::Insert {
            self.window.snippet = None;
        }
    }

    /// Before `changes` made from `view` land in `document`: the session's
    /// ranges mapped; a change from another view touching a tabstop ends
    /// it.
    pub(crate) fn snippet_land(&mut self, view: ViewId, document: DocumentId, changes: &ChangeSet) {
        if changes.is_identity() {
            return;
        }
        let windows = std::iter::once(&mut self.window).chain(self.parked.values_mut());
        for window in windows {
            let Some(session) = &mut window.snippet else {
                continue;
            };
            if session.document != document {
                continue;
            }
            if session.view != view && session.touched_by(changes) {
                window.snippet = None;
            } else {
                session.map(changes);
            }
        }
    }

    /// Undo or redo in `document` ends its sessions.
    pub(crate) fn snippet_undone(&mut self, document: DocumentId) {
        let windows = std::iter::once(&mut self.window).chain(self.parked.values_mut());
        for window in windows {
            if window
                .snippet
                .as_ref()
                .is_some_and(|session| session.document == document)
            {
                window.snippet = None;
            }
        }
    }

    /// Deletes the active placeholder while it is still selected as the
    /// session selected it, so the edit about to run replaces it; true
    /// when it did.
    pub(crate) fn take_placeholder(&mut self, now: Instant) -> Result<bool, EditorError> {
        if self.window.mode != Mode::Insert || !self.in_snippet() {
            return Ok(false);
        }
        let Some(session) = &self.window.snippet else {
            return Ok(false);
        };
        let view = session.view;
        let stop = &session.stops[session.active];
        let selection = self.focused_view().selection();
        let selected = stop.ranges.iter().any(|&(start, end)| start < end)
            && selection.len() == stop.ranges.len()
            && selection
                .iter()
                .zip(&stop.ranges)
                .all(|(range, &(start, end))| range.anchor == end && range.head == start);
        if !selected {
            return Ok(false);
        }
        let edits: Vec<Edit> = stop
            .ranges
            .iter()
            .filter(|&&(start, end)| start < end)
            .map(|&(start, end)| Edit::delete(start, end))
            .collect();
        let len = self.focused_document().text().len_chars();
        let changes =
            ChangeSet::from_edits(len, edits).map_err(querion_core::HistoryError::from)?;
        let after =
            selection.transform(|range| Range::point(changes.map_pos(range.from(), Assoc::Before)));
        let tx = Transaction::new(changes).with_selection(after);
        self.apply(view, &tx, now)?;
        Ok(true)
    }

    /// Before command `name` runs in insert mode: a selected placeholder
    /// is deleted first; true when that deletion is all the command does.
    pub(crate) fn snippet_before(&mut self, name: &str, now: Instant) -> Result<bool, EditorError> {
        let deleting = DELETING.contains(&name);
        if !deleting && !REPLACING.contains(&name) {
            return Ok(false);
        }
        Ok(self.take_placeholder(now)? && deleting)
    }

    /// Accepting choice `text` of the active stop: it replaces the stop's
    /// text in every copy, the cursors after it.
    pub(crate) fn accept_choice(&mut self, text: &str, now: Instant) -> Result<(), EditorError> {
        let Some(session) = self
            .window
            .snippet
            .as_ref()
            .filter(|s| s.view == self.window.focused)
        else {
            return Ok(());
        };
        let view = session.view;
        let ranges = session.stops[session.active].ranges.clone();
        let len = self.focused_document().text().len_chars();
        let edits: Vec<Edit> = ranges
            .iter()
            .map(|&(start, end)| Edit::replace(start, end, text))
            .collect();
        let changes =
            ChangeSet::from_edits(len, edits).map_err(querion_core::HistoryError::from)?;
        let ends: Vec<Range> = ranges
            .iter()
            .map(|&(_, end)| Range::point(changes.map_pos(end, Assoc::After)))
            .collect();
        let primary = self.focused_view().selection().primary_index();
        let mut tx = Transaction::new(changes);
        if let Ok(after) = Selection::new(ends, primary.min(ranges.len().saturating_sub(1))) {
            tx = tx.with_selection(after);
        }
        self.apply(view, &tx, now)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    fn stops(snippet: &Snippet) -> Vec<(u32, Vec<(usize, usize)>)> {
        snippet
            .stops
            .iter()
            .map(|stop| (stop.index, stop.ranges.clone()))
            .collect()
    }

    #[test]
    fn tabstops_and_placeholders_keep_their_ranges() {
        let snippet = parse("foo(${1:a}, $2)$0;", &none);
        assert_eq!(snippet.text, "foo(a, );");
        assert_eq!(
            stops(&snippet),
            [(1, vec![(4, 5)]), (2, vec![(7, 7)]), (0, vec![(8, 8)])]
        );
        assert_eq!(snippet.final_pos(), 8);
        let snippet = parse("${2:b} ${1:a}", &none);
        assert_eq!(
            stops(&snippet),
            [(1, vec![(2, 3)]), (2, vec![(0, 1)]), (0, vec![(3, 3)])]
        );
    }

    #[test]
    fn nested_placeholders_lie_inside_their_parent() {
        let snippet = parse("${1:outer ${2:inner}} end${0}", &none);
        assert_eq!(snippet.text, "outer inner end");
        assert_eq!(
            stops(&snippet),
            [(1, vec![(0, 11)]), (2, vec![(6, 11)]), (0, vec![(15, 15)])]
        );
    }

    #[test]
    fn mirrors_take_the_first_placeholder_text() {
        let snippet = parse("$1 ${1:x} ${1:y} $1", &none);
        assert_eq!(snippet.text, "x x x x");
        assert_eq!(
            stops(&snippet),
            [(1, vec![(0, 1), (2, 3), (4, 5), (6, 7)]), (0, vec![(7, 7)])]
        );
        let own = parse("${1:a $1 b}", &none);
        assert_eq!(own.text, "a  b");
        let nested = parse("$1 ${1:a ${2:b}}", &none);
        assert_eq!(nested.text, "a b a b");
        assert_eq!(
            stops(&nested),
            [
                (1, vec![(0, 3), (4, 7)]),
                (2, vec![(6, 7)]),
                (0, vec![(7, 7)])
            ]
        );
    }

    #[test]
    fn choices_insert_their_first_option() {
        let snippet = parse(r"let ${1|one,t\,wo,th\|ree|} = $1;", &none);
        assert_eq!(snippet.text, "let one = one;");
        assert_eq!(
            snippet.stops[0].choices.as_deref(),
            Some(&["one".to_owned(), "t,wo".to_owned(), "th|ree".to_owned()][..])
        );
        assert_eq!(snippet.stops[0].ranges, [(4, 7), (10, 13)]);
    }

    #[test]
    fn escapes_and_stray_dollars_are_text() {
        let snippet = parse(r"cost \$5 \} \\ a $ b ${", &none);
        assert_eq!(snippet.text, r"cost $5 } \ a $ b ${");
        assert_eq!(stops(&snippet), [(0, vec![(20, 20)])]);
        assert_eq!(
            parse("a$0b$0c", &none).stops,
            [Tabstop {
                index: 0,
                ranges: vec![(1, 1)],
                choices: None,
            }]
        );
    }

    #[test]
    fn variables_take_their_value_or_become_placeholders() {
        let vars = |name: &str| match name {
            "KNOWN" => Some("value".to_owned()),
            "EMPTY" => Some(String::new()),
            _ => None,
        };
        let snippet = parse("$KNOWN ${EMPTY:def} ${EMPTY} $UNKNOWN ${OTHER:d} $1", &vars);
        assert_eq!(snippet.text, "value def  UNKNOWN d ");
        assert_eq!(
            stops(&snippet),
            [
                (1, vec![(21, 21)]),
                (2, vec![(11, 18)]),
                (0, vec![(21, 21)])
            ]
        );
        let two = parse("$A $B", &none);
        assert_eq!(two.text, "A B");
        assert_eq!(
            stops(&two),
            [(1, vec![(0, 1)]), (2, vec![(2, 3)]), (0, vec![(3, 3)])]
        );
    }

    #[test]
    fn transforms_insert_their_text_untransformed() {
        let snippet = parse("${1:ab} ${1/a/b/}", &none);
        assert_eq!(snippet.text, "ab ab");
        assert_eq!(snippet.stops[0].ranges, [(0, 2), (3, 5)]);
        let vars = |name: &str| (name == "TM_FILENAME").then(|| "a.rs".to_owned());
        assert_eq!(
            parse("${TM_FILENAME/(.*)/${1:/upcase}/}x", &vars).text,
            "a.rsx"
        );
    }

    #[test]
    fn indented_lines_start_with_the_accept_line_indentation() {
        let snippet = parse("loop {\n\t${1:x}\n$0\n}", &none).indented("  ", "    ");
        assert_eq!(snippet.text, "loop {\n      x\n  \n  }");
        assert_eq!(stops(&snippet), [(1, vec![(13, 14)]), (0, vec![(17, 17)])]);
        let line_start = parse("a\n${1:b}", &none).indented("\t", "\t");
        assert_eq!(line_start.text, "a\n\tb");
        assert_eq!(line_start.stops[0].ranges, [(3, 4)]);
        let flat = parse("${1:a}", &none);
        assert_eq!(flat.clone().indented("  ", "  "), flat);
    }

    fn fixed(seconds: i64, offset: i32) -> jiff::ZonedDateTime {
        let offset = jiff::tz::Offset::from_seconds(offset).unwrap_or_else(|e| panic!("{e}"));
        jiff::Timestamp::from_second(seconds)
            .unwrap_or_else(|e| panic!("{e}"))
            .to_zoned_datetime(jiff::tz::TimeZone::fixed(offset))
    }

    fn variables() -> Variables {
        Variables {
            path: Some(PathBuf::from("/w/src/main.rs")),
            line: 4,
            line_text: "    let x".to_owned(),
            word: "x".to_owned(),
            clipboard: "copied".to_owned(),
            now: fixed(1_767_225_600 + 3_600 * 13 + 65, -(7 * 3_600 + 30 * 60)),
        }
    }

    #[test]
    fn known_variables_read_the_document_and_the_clock() {
        let vars = variables();
        let get = |name: &str| vars.get(name).unwrap_or_else(|| panic!("{name}"));
        let names = [
            ("TM_FILENAME", "main.rs"),
            ("TM_FILENAME_BASE", "main"),
            ("TM_DIRECTORY", "/w/src"),
            ("TM_FILEPATH", "/w/src/main.rs"),
            ("TM_LINE_INDEX", "4"),
            ("TM_LINE_NUMBER", "5"),
            ("TM_CURRENT_LINE", "    let x"),
            ("TM_CURRENT_WORD", "x"),
            ("TM_SELECTED_TEXT", ""),
            ("CLIPBOARD", "copied"),
            ("CURRENT_YEAR", "2026"),
            ("CURRENT_YEAR_SHORT", "26"),
            ("CURRENT_MONTH", "01"),
            ("CURRENT_MONTH_NAME", "January"),
            ("CURRENT_MONTH_NAME_SHORT", "Jan"),
            ("CURRENT_DATE", "01"),
            ("CURRENT_DAY_NAME", "Thursday"),
            ("CURRENT_DAY_NAME_SHORT", "Thu"),
            ("CURRENT_HOUR", "05"),
            ("CURRENT_MINUTE", "31"),
            ("CURRENT_SECOND", "05"),
            ("CURRENT_SECONDS_UNIX", "1767272465"),
            ("CURRENT_TIMEZONE_OFFSET", "-07:30"),
        ];
        for (name, value) in names {
            assert_eq!(get(name), value, "{name}");
        }
        assert_eq!(vars.get("WORKSPACE_NAME"), None);
        let untitled = Variables {
            path: None,
            ..variables()
        };
        assert_eq!(untitled.get("TM_FILENAME").as_deref(), Some(""));
        let uuid = get("UUID");
        assert_eq!(uuid.len(), 36);
        assert_eq!(uuid.as_bytes()[14], b'4');
        assert!(
            matches!(uuid.as_bytes()[19], b'8' | b'9' | b'a' | b'b'),
            "{uuid}"
        );
        assert_ne!(uuid, get("UUID"));
    }

    #[test]
    fn plain_text_is_as_before_tabstops() {
        assert_eq!(plain("foo($1)$0"), ("foo()".to_owned(), Some(5)));
        assert_eq!(plain("$1 ${1:x}"), (" x".to_owned(), None));
        assert_eq!(plain("$VAR ${VAR:d}"), (" d".to_owned(), None));
    }

    fn piece() -> impl Strategy<Value = String> {
        prop_oneof![
            "[a-c \n\t]{0,3}",
            (0_u8..4).prop_map(|n| format!("${n}")),
            (0_u8..4).prop_map(|n| format!("${{{n}}}")),
            (0_u8..4).prop_map(|n| format!("${{{n}:")),
            (0_u8..4).prop_map(|n| format!("${{{n}|a,b\\,c|}}")),
            (0_u8..4).prop_map(|n| format!("${{{n}/x/y/}}")),
            Just("}".to_owned()),
            Just("$".to_owned()),
            Just("${".to_owned()),
            Just("\\".to_owned()),
            Just("\\$".to_owned()),
            Just("\\}".to_owned()),
            Just("$VAR".to_owned()),
            Just("${VAR:".to_owned()),
            Just("${VAR}".to_owned()),
        ]
    }

    fn snippet_text() -> impl Strategy<Value = String> {
        prop::collection::vec(piece(), 0..8).prop_map(|pieces| pieces.concat())
    }

    proptest! {
        #[test]
        fn plain_matches_the_old_flattening(text in snippet_text()) {
            prop_assert_eq!(plain(&text), old::plain_snippet(&text));
        }

        #[test]
        fn ranges_lie_inside_and_mirrors_hold_equal_text(text in snippet_text()) {
            let snippet = parse(&text, &none);
            let chars: Vec<char> = snippet.text.chars().collect();
            let slice = |(a, b): (usize, usize)| chars[a..b].iter().collect::<String>();
            prop_assert_eq!(snippet.stops.last().map(|stop| stop.index), Some(0));
            for stop in &snippet.stops {
                prop_assert!(!stop.ranges.is_empty());
                for &(a, b) in &stop.ranges {
                    prop_assert!(a <= b && b <= chars.len(), "{:?} in {:?}", (a, b), snippet.text);
                }
                let first = slice(stop.ranges[0]);
                for &range in &stop.ranges[1..] {
                    prop_assert_eq!(slice(range), first.clone());
                }
            }
            let indented = snippet.clone().indented("  ", "\t");
            let len = indented.text.chars().count();
            prop_assert!(indented.stops.iter().flat_map(|s| &s.ranges).all(|&(a, b)| a <= b && b <= len));
        }
    }

    /// `plain_snippet` as change 050 wrote it, before tabstops.
    mod old {
        pub(super) fn plain_snippet(snippet: &str) -> (String, Option<usize>) {
            let chars: Vec<char> = snippet.chars().collect();
            let mut out = String::new();
            let mut cursor = None;
            let mut at = 0;
            parse_snippet(&chars, &mut at, &mut out, &mut cursor, false);
            (out, cursor)
        }

        fn parse_snippet(
            chars: &[char],
            at: &mut usize,
            out: &mut String,
            cursor: &mut Option<usize>,
            nested: bool,
        ) {
            while let Some(&c) = chars.get(*at) {
                match c {
                    '\\' if chars
                        .get(*at + 1)
                        .is_some_and(|next| matches!(next, '$' | '}' | '\\' | ',' | '|')) =>
                    {
                        out.push(chars[*at + 1]);
                        *at += 2;
                    }
                    '}' if nested => return,
                    '$' => {
                        *at += 1;
                        dollar(chars, at, out, cursor);
                    }
                    _ => {
                        out.push(c);
                        *at += 1;
                    }
                }
            }
        }

        /// After a `$`.
        fn dollar(chars: &[char], at: &mut usize, out: &mut String, cursor: &mut Option<usize>) {
            let digits = |at: &mut usize| {
                let start = *at;
                while chars.get(*at).is_some_and(char::is_ascii_digit) {
                    *at += 1;
                }
                chars[start..*at].iter().collect::<String>()
            };
            let name = |at: &mut usize| {
                let start = *at;
                while chars
                    .get(*at)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
                {
                    *at += 1;
                }
                chars[start..*at].iter().collect::<String>()
            };
            match chars.get(*at) {
                Some(c) if c.is_ascii_digit() => {
                    if digits(at) == "0" && cursor.is_none() {
                        *cursor = Some(out.chars().count());
                    }
                }
                Some('{') => {
                    *at += 1;
                    let tabstop = chars.get(*at).is_some_and(char::is_ascii_digit);
                    let id = if tabstop { digits(at) } else { name(at) };
                    if id.is_empty() {
                        out.push_str("${");
                        return;
                    }
                    if tabstop && id == "0" && cursor.is_none() {
                        *cursor = Some(out.chars().count());
                    }
                    match chars.get(*at) {
                        Some('}') => *at += 1,
                        Some(':') => {
                            *at += 1;
                            parse_snippet(chars, at, out, cursor, true);
                            *at += 1;
                        }
                        Some('|') => {
                            *at += 1;
                            let mut first = String::new();
                            let mut in_first = true;
                            while let Some(&c) = chars.get(*at) {
                                *at += 1;
                                match c {
                                    '\\' => {
                                        if let Some(&next) = chars.get(*at) {
                                            if in_first {
                                                first.push(next);
                                            }
                                            *at += 1;
                                        }
                                    }
                                    ',' => in_first = false,
                                    '|' => break,
                                    c if in_first => first.push(c),
                                    _ => {}
                                }
                            }
                            out.push_str(&first);
                            if chars.get(*at) == Some(&'}') {
                                *at += 1;
                            }
                        }
                        _ => {
                            while chars.get(*at).is_some_and(|c| *c != '}') {
                                *at += 1;
                            }
                            *at += 1;
                        }
                    }
                }
                Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
                    name(at);
                }
                _ => out.push('$'),
            }
        }
    }
}

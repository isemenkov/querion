//! What a completion menu row shows for an item: for a server with
//! rules, its label and detail as a short line of code, highlighted by
//! the document's grammar when the row is first shown; else its label
//! colored by its kind.

use std::cell::Cell;
use std::ops::Range;
use std::path::Path;

use querion_syntax::Grammar;

use crate::completion::{CompletionItem, Source};
use crate::markup;

/// Bytes of code a row is highlighted from at most.
pub const CODE_LIMIT: usize = 256;

/// How a server's items are read into code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rules {
    /// Kind colors alone.
    #[default]
    Kinds,
    RustAnalyzer,
    Gopls,
    LuaLanguageServer,
    Intelephense,
}

impl Rules {
    /// The rules for the server started by `command`.
    #[must_use]
    pub fn for_server(command: &str) -> Self {
        let name = Path::new(command)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(command);
        match name.strip_suffix(".exe").unwrap_or(name) {
            "rust-analyzer" => Self::RustAnalyzer,
            "gopls" => Self::Gopls,
            "lua-language-server" => Self::LuaLanguageServer,
            "intelephense" => Self::Intelephense,
            _ => Self::Kinds,
        }
    }
}

/// How the menu shows its items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    /// Off shows plain labels with their detail dimmed.
    pub on: bool,
    pub rules: Rules,
}

/// The line of code a row's text is highlighted in: `before`, the
/// text's `len` bytes from `from`, then `after`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Code {
    before: &'static str,
    after: &'static str,
    from: usize,
    len: usize,
}

/// What a row shows for an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// In place of the label.
    pub text: String,
    /// The bytes of `text` the label's chars are, from its first.
    pub label: Range<usize>,
    /// The parameters in `text`, inside the parentheses, cut first when
    /// the row is too narrow.
    pub params: Option<Range<usize>>,
    /// What is left to show dimmed at the right.
    pub detail: Option<String>,
    kind: Option<&'static str>,
    code: Option<Code>,
    /// Highlight names over `text`, once highlighted; empty when the code
    /// did not parse.
    spans: Option<Vec<(Range<usize>, &'static str)>>,
}

thread_local! {
    static PARSES: Cell<usize> = const { Cell::new(0) };
}

/// Lines of code parsed on this thread so far.
#[doc(hidden)]
#[must_use]
pub fn parses() -> usize {
    PARSES.with(Cell::get)
}

impl Shown {
    /// The label with the detail at the right, uncolored.
    #[must_use]
    pub fn plain(item: &CompletionItem) -> Self {
        Self {
            text: item.label.clone(),
            label: 0..item.label.len(),
            params: None,
            detail: item.shown_detail(),
            kind: None,
            code: None,
            spans: None,
        }
    }

    #[must_use]
    pub fn new(item: &CompletionItem, style: Style) -> Self {
        if !style.on || item.source != Source::Server {
            return Self::plain(item);
        }
        let ruled = match style.rules {
            Rules::Kinds => None,
            Rules::RustAnalyzer => rust_analyzer(item),
            Rules::Gopls => gopls(item),
            Rules::LuaLanguageServer => lua_language_server(item),
            Rules::Intelephense => intelephense(item),
        };
        let mut shown = ruled.unwrap_or_else(|| Self::plain(item));
        shown.kind = item.kind.and_then(kind_name);
        shown
    }

    /// Whether the code still waits to be highlighted.
    #[must_use]
    pub const fn pending(&self) -> bool {
        self.code.is_some() && self.spans.is_none()
    }

    /// Highlights the code by `grammar`, once; nothing for a line over
    /// `CODE_LIMIT` or one that does not parse.
    pub fn highlight(&mut self, grammar: Option<Grammar>) {
        if !self.pending() {
            return;
        }
        let spans = match (self.code, grammar) {
            (Some(code), Some(grammar))
                if code.before.len() + code.len + code.after.len() <= CODE_LIMIT =>
            {
                PARSES.with(|count| count.set(count.get() + 1));
                let line = [
                    code.before,
                    &self.text[code.from..code.from + code.len],
                    code.after,
                ]
                .concat();
                let (found, error) = markup::highlight(grammar, &line);
                let at = code.before.len();
                if error {
                    Vec::new()
                } else {
                    let window = at..at + code.len;
                    found
                        .into_iter()
                        .filter_map(|(bytes, name)| {
                            let start = bytes.start.max(window.start);
                            let end = bytes.end.min(window.end);
                            (start < end)
                                .then(|| (start - at + code.from..end - at + code.from, name))
                        })
                        .collect()
                }
            }
            _ => Vec::new(),
        };
        self.spans = Some(spans);
    }

    /// Highlight names over `text`, sorted: the code's, with the kind's
    /// over the label's code when the grammar left all of it plain;
    /// else the kind's over the label.
    #[must_use]
    pub fn colors(&self) -> Vec<(Range<usize>, &'static str)> {
        let kind = self.kind.map(|name| (self.label.clone(), name));
        let (spans, code) = match (&self.spans, self.code) {
            (Some(spans), Some(code)) if !spans.is_empty() => (spans, code),
            _ => return kind.into_iter().collect(),
        };
        let mut colors = spans.clone();
        let named = self.label.start.max(code.from)..self.label.end.min(code.from + code.len);
        let plain = !spans
            .iter()
            .any(|(bytes, _)| bytes.start < named.end && named.start < bytes.end);
        if let Some(name) = self.kind
            && plain
            && !named.is_empty()
        {
            colors.push((named, name));
            colors.sort_by_key(|(bytes, _)| bytes.start);
        }
        colors
    }

    /// Cells of the text and the detail after a space.
    #[must_use]
    pub fn cells(&self) -> usize {
        let detail = self.detail.as_ref().map_or(0, |d| d.chars().count() + 1);
        self.text.chars().count() + detail
    }
}

/// The highlight name a kind's label is colored with.
#[must_use]
pub const fn kind_name(kind: u32) -> Option<&'static str> {
    Some(match kind {
        2 => "function.method",
        3 => "function",
        4 => "constructor",
        5 | 10 => "property",
        6 => "variable",
        20 | 21 => "constant",
        7 | 8 | 13 | 22 | 25 => "type",
        9 => "namespace",
        14 => "keyword",
        24 => "operator",
        _ => return None,
    })
}

fn is_ident(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// The bytes inside the parentheses `text` starts with.
fn inside_parens(text: &str) -> Option<Range<usize>> {
    if !text.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(1..at);
                }
            }
            _ => {}
        }
    }
    None
}

fn trimmed(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

/// A row reading `head` then `sig` (parameters in parentheses, maybe a
/// return type), highlighted as `wrap.0` + the text from `from` +
/// `wrap.1`.
fn signature(
    head: &str,
    sig: &str,
    from: usize,
    wrap: (&'static str, &'static str),
    detail: Option<&str>,
) -> Option<Shown> {
    let inside = inside_parens(sig)?;
    let text = [head, sig].concat();
    Some(Shown {
        label: 0..head.len(),
        params: Some(head.len() + inside.start..head.len() + inside.end),
        code: Some(Code {
            before: wrap.0,
            after: wrap.1,
            from,
            len: text.len() - from,
        }),
        text,
        detail: detail.map(str::to_owned),
        kind: None,
        spans: None,
    })
}

/// A row reading `text`, the label in its first `label` bytes,
/// highlighted inside `wrap`.
fn wrapped(
    text: String,
    label: usize,
    wrap: (&'static str, &'static str),
    detail: Option<&str>,
) -> Shown {
    Shown {
        label: 0..label,
        params: None,
        code: Some(Code {
            before: wrap.0,
            after: wrap.1,
            from: 0,
            len: text.len(),
        }),
        text,
        detail: detail.map(str::to_owned),
        kind: None,
        spans: None,
    }
}

fn rust_analyzer(item: &CompletionItem) -> Option<Shown> {
    let about = trimmed(item.label_description.as_deref()).or(trimmed(item.detail.as_deref()))?;
    let rest = trimmed(item.label_detail.as_deref());
    let label = item.label.as_str();
    match item.kind? {
        2..=4 => {
            let at = about.find("fn(")?;
            if !about[..at]
                .chars()
                .all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '"')
            {
                return None;
            }
            let head = label
                .strip_suffix("(…)")
                .or_else(|| label.strip_suffix("()"))?;
            let name = head.rfind('.').map_or(0, |dot| dot + 1);
            if !is_ident(&head[name..]) {
                return None;
            }
            signature(head, &about[at + 2..], name, ("fn ", " {}"), rest)
        }
        5 if is_ident(label) => Some(wrapped(
            format!("{label}: {about}"),
            label.len(),
            ("struct S { ", " }"),
            rest,
        )),
        6 if about.contains('$') => {
            let name = label.strip_suffix("(…)").unwrap_or(label);
            if !is_ident(name) {
                return None;
            }
            let after = if name.len() < label.len() {
                "(_) => {} }"
            } else {
                " => {} }"
            };
            Some(Shown {
                text: label.to_owned(),
                label: 0..label.len(),
                params: None,
                detail: rest.map(str::to_owned),
                kind: None,
                code: Some(Code {
                    before: "match x { ",
                    after,
                    from: 0,
                    len: name.len(),
                }),
                spans: None,
            })
        }
        6 if is_ident(label) => Some(wrapped(
            format!("{label}: {about}"),
            label.len(),
            ("let ", ";"),
            rest,
        )),
        12 | 21 if is_ident(label) => Some(wrapped(
            format!("{label}: {about}"),
            label.len(),
            ("const ", ";"),
            rest,
        )),
        20 => {
            let name = label.strip_suffix("(…)").unwrap_or(label);
            (is_ident(name) && about.starts_with(name))
                .then(|| wrapped(about.to_owned(), name.len(), ("enum E { ", " }"), rest))
        }
        _ => None,
    }
}

fn gopls(item: &CompletionItem) -> Option<Shown> {
    let label = item.label.as_str();
    let detail = trimmed(item.detail.as_deref());
    let about = trimmed(item.label_detail.as_deref()).or(detail)?;
    let rest = trimmed(item.label_description.as_deref());
    if !is_ident(label) {
        return None;
    }
    match item.kind? {
        2 | 3 => {
            let sig = if about.starts_with('(') {
                about
            } else {
                about.strip_prefix("func")?
            };
            signature(label, sig, 0, ("func ", " {}"), rest)
        }
        5 => Some(wrapped(
            format!("{label} {about}"),
            label.len(),
            ("type S struct { ", " }"),
            rest,
        )),
        6 => Some(wrapped(
            format!("{label} {about}"),
            label.len(),
            ("var ", ""),
            rest,
        )),
        21 => Some(wrapped(
            format!("{label} {about}"),
            label.len(),
            ("const ", " = 0"),
            rest,
        )),
        _ => None,
    }
}

fn lua_language_server(item: &CompletionItem) -> Option<Shown> {
    let label = item.label.as_str();
    if !matches!(item.kind?, 2 | 3) {
        return None;
    }
    let open = label.find('(')?;
    if !is_ident(&label[..open]) || inside_parens(&label[open..])?.end + 1 != label.len() - open {
        return None;
    }
    let mut shown = signature(
        &label[..open],
        &label[open..],
        0,
        ("function ", " end"),
        item.shown_detail().as_deref(),
    )?;
    shown.label = 0..label.len();
    Some(shown)
}

fn intelephense(item: &CompletionItem) -> Option<Shown> {
    let label = item.label.as_str();
    if !matches!(item.kind?, 2 | 3) || !is_ident(label) {
        return None;
    }
    let params = trimmed(item.label_detail.as_deref())?;
    let sig = match trimmed(item.detail.as_deref()) {
        Some(returns) => format!("{params}: {returns}"),
        None => params.to_owned(),
    };
    signature(
        label,
        &sig,
        0,
        ("<?php function ", " {}"),
        trimmed(item.label_description.as_deref()),
    )
}

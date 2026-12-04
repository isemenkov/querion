//! Text with selections written inline: `#[`…`]#` is the primary range,
//! `#(`…`)#` another one, and `|` inside marks the head, so `#[x|]#` is a
//! forward range over `x`, `#[|x]#` a backward one and `#[|]#` a gap.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_config::{Key, KeyCode, KeySequence, keymap};
use querion_core::{Range, Rope, Selection};
use querion_editor::{Editor, EditorError, Invocation, KeyPress, Keymap, Mode, Request};

/// The requests the editor holds without the git repository ones that
/// opening and closing files with a path make and the project `HEAD`
/// reads of the dashboard.
pub(crate) fn taken(editor: &mut Editor) -> Vec<Request> {
    let mut requests = editor.take_requests();
    requests.retain(|request| {
        !matches!(
            request,
            Request::GitRepo { .. } | Request::GitForget { .. } | Request::ProjectHead { .. }
        )
    });
    requests
}

/// The text and selection of `marked`; panics on malformed input.
pub(crate) fn parse(marked: &str) -> (String, Selection) {
    let chars: Vec<char> = marked.chars().collect();
    let mut text = String::new();
    let mut len = 0;
    let mut ranges = Vec::new();
    let mut primary = None;
    let mut open: Option<(char, usize, Option<usize>)> = None;
    let mut idx = 0;
    while idx < chars.len() {
        let ch = chars[idx];
        let next = chars.get(idx + 1).copied();
        match (open, ch, next) {
            (None, '#', Some(bracket @ ('[' | '('))) => {
                let close = if bracket == '[' { ']' } else { ')' };
                open = Some((close, len, None));
                idx += 2;
            }
            (Some((close, start, head)), _, Some('#')) if ch == close => {
                let head = head.unwrap_or_else(|| panic!("range at {start} has no |"));
                let anchor = if head == len { start } else { len };
                assert!(
                    head == start || head == len,
                    "| inside the range at {start}, not at an edge"
                );
                if close == ']' {
                    assert!(primary.is_none(), "two primary ranges");
                    primary = Some(ranges.len());
                }
                ranges.push(Range::new(anchor, head));
                open = None;
                idx += 2;
            }
            (Some((close, start, None)), '|', _) => {
                open = Some((close, start, Some(len)));
                idx += 1;
            }
            (Some((_, start, Some(_))), '|', _) => panic!("two | in the range at {start}"),
            _ => {
                text.push(ch);
                len += 1;
                idx += 1;
            }
        }
    }
    assert!(open.is_none(), "unclosed range");
    let primary = primary.unwrap_or_else(|| panic!("no primary range"));
    let selection = Selection::new(ranges, primary).unwrap_or_else(|err| panic!("{err}"));
    (text, selection)
}

/// `text` with `selection` marked as `parse` reads it.
pub(crate) fn print(text: &str, selection: &Selection) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut pos = 0;
    for (idx, range) in selection.iter().enumerate() {
        out.extend(&chars[pos..range.from()]);
        let (open, close) = if idx == selection.primary_index() {
            ("#[", "]#")
        } else {
            ("#(", ")#")
        };
        let inner: String = chars[range.from()..range.to()].iter().collect();
        out.push_str(open);
        if range.head < range.anchor || range.is_empty() {
            out.push('|');
            out.push_str(&inner);
        } else {
            out.push_str(&inner);
            out.push('|');
        }
        out.push_str(close);
        pos = range.to();
    }
    out.extend(&chars[pos..]);
    out
}

/// An editor with the built-in commands, focused on a view of `marked`,
/// in `mode`.
pub(crate) fn setup(mode: Mode, marked: &str) -> Editor {
    let (text, selection) = parse(marked);
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(Rope::from_str(&text), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(mode);
    editor
}

pub(crate) fn state(editor: &Editor) -> String {
    let text = editor.focused_document().text().to_string();
    print(&text, editor.focused_view().selection())
}

pub(crate) fn run(editor: &mut Editor, command: &str, count: usize, now: Instant) {
    let invocation = Invocation {
        count: NonZeroUsize::new(count),
        register: None,
        char: None,
        second_char: None,
        now,
    };
    editor
        .run(command, invocation)
        .unwrap_or_else(|err| panic!("{command}: {err}"));
}

/// Runs `command` with `count` on `before` and checks the result is
/// `after`; returns the editor for more checks.
pub(crate) fn case_n(mode: Mode, before: &str, command: &str, count: usize, after: &str) -> Editor {
    let mut editor = setup(mode, before);
    run(&mut editor, command, count, Instant::now());
    assert_eq!(state(&editor), after, "{command} x{count} on {before:?}");
    editor
}

pub(crate) fn case(mode: Mode, before: &str, command: &str, after: &str) -> Editor {
    case_n(mode, before, command, 1, after)
}

/// An editor with the built-in commands and keymap, focused on a view of
/// `marked` as the file at `path`, in `mode`, with every parse asked for
/// done.
pub(crate) fn file_editor(mode: Mode, marked: &str, path: &str) -> Editor {
    let (text, selection) = parse(marked);
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(Rope::from_str(&text), Some(PathBuf::from(path)));
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    let user = keymap::parse("", Path::new("keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_primary_selection(false);
    editor.set_mode(mode);
    parse_trees(&mut editor);
    editor
}

/// Runs the parses the editor asks for and gives it the trees.
pub(crate) fn parse_trees(editor: &mut Editor) {
    for request in editor.take_requests() {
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
                editor
                    .parse_result(document, version, tree, changed)
                    .is_ok()
            );
        }
    }
}

fn press(key: Key) -> KeyPress {
    let text = match key.code {
        KeyCode::Char(c) if key.mods.is_empty() => Some(c.to_string()),
        _ => None,
    };
    KeyPress {
        key,
        fallback: None,
        text,
    }
}

pub(crate) fn try_keys(editor: &mut Editor, keys: &str) -> Result<(), EditorError> {
    let sequence = KeySequence::parse(keys).unwrap_or_else(|err| panic!("{err}"));
    let now = Instant::now();
    for key in sequence.keys() {
        editor.key(&press(*key), now)?;
    }
    Ok(())
}

pub(crate) fn keys(editor: &mut Editor, typed: &str) {
    try_keys(editor, typed).unwrap_or_else(|err| panic!("{typed}: {err}"));
}

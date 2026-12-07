use std::path::PathBuf;

use crate::command::Context;
use crate::error::EditorError;
use crate::jump;
use crate::layout::Axis;
use crate::motion;
use crate::request::{Place, Request};
use crate::search;

/// What a `:` command takes after its name; the name says what the
/// argument is in messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    None,
    Optional(&'static str),
    Required(&'static str),
}

/// A command run from the `:` line, with at most one argument.
#[derive(Debug, Clone, Copy)]
pub struct TypedCommand {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub doc: &'static str,
    pub args: ArgKind,
    /// Whether `name!` is accepted.
    pub bang: bool,
    /// Whether the argument may follow the name with no space when it
    /// starts with a punctuation char, as in `s/a/b/`.
    pub delimited: bool,
    /// What `tab` completes the argument from.
    pub completes: Option<Completes>,
    pub run: TypedHandler,
}

/// The function a typed command runs.
#[derive(Debug, Clone, Copy)]
pub enum TypedHandler {
    Plain(fn(&mut Context<'_>, Line<'_>)),
    Fallible(fn(&mut Context<'_>, Line<'_>) -> Result<(), EditorError>),
}

impl TypedHandler {
    /// # Errors
    ///
    /// What a `Fallible` handler returns.
    pub fn call(self, ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
        match self {
            Self::Plain(run) => {
                run(ctx, line);
                Ok(())
            }
            Self::Fallible(run) => run(ctx, line),
        }
    }
}

/// The names a command's argument is completed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completes {
    /// `Editor::theme_names`.
    Themes,
}

/// A `:` line split into `name[!] [argument]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line<'a> {
    pub name: &'a str,
    pub bang: bool,
    pub argument: Option<&'a str>,
}

const TYPED: [TypedCommand; 18] = [
    TypedCommand {
        name: "open",
        aliases: &["o"],
        doc: "Open a file in the focused view.",
        args: ArgKind::Required("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Fallible(open),
    },
    TypedCommand {
        name: "write",
        aliases: &["w"],
        doc: "Save the document, to a new path if one is given; ! saves over a file changed on disk.",
        args: ArgKind::Optional("path"),
        bang: true,
        delimited: false,
        completes: None,
        run: TypedHandler::Fallible(write),
    },
    TypedCommand {
        name: "write-all",
        aliases: &["wa"],
        doc: "Save every modified document with a file; ! saves over files changed on disk.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: TypedHandler::Plain(write_all),
    },
    TypedCommand {
        name: "format",
        aliases: &["fmt"],
        doc: "Format the document with its language's formatter.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Plain(format),
    },
    TypedCommand {
        name: "vsplit",
        aliases: &["vs"],
        doc: "Split the view, the new one to the right, showing a file if one is given.",
        args: ArgKind::Optional("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Fallible(vsplit),
    },
    TypedCommand {
        name: "hsplit",
        aliases: &["hs"],
        doc: "Split the view, the new one below, showing a file if one is given.",
        args: ArgKind::Optional("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Fallible(hsplit),
    },
    TypedCommand {
        name: "quit",
        aliases: &["q"],
        doc: "Close the view; on the last one quit, asking first when documents are unsaved; ! quits without asking.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: TypedHandler::Fallible(quit),
    },
    TypedCommand {
        name: "quit-all",
        aliases: &["qa"],
        doc: "Quit, asking first when documents are unsaved; ! quits without asking.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: TypedHandler::Plain(quit_all),
    },
    TypedCommand {
        name: "write-quit",
        aliases: &["wq"],
        doc: "Save the document, then close the view, on the last one quit; ! saves over a changed file and quits whatever is unsaved.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: TypedHandler::Fallible(write_quit),
    },
    TypedCommand {
        name: "log",
        aliases: &[],
        doc: "Open the log file.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Plain(log),
    },
    TypedCommand {
        name: "recover",
        aliases: &[],
        doc: "Look for unsaved documents a crash left and offer to restore them.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Plain(recover),
    },
    TypedCommand {
        name: "goto",
        aliases: &["g"],
        doc: "Go to a line by its number; past the end goes to the last line.",
        args: ArgKind::Required("line number"),
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Fallible(goto),
    },
    TypedCommand {
        name: "replace",
        aliases: &["s"],
        doc: "Replace each match of a regex inside each selection: /pattern/replacement/, any delimiter, $1 and ${name} for groups.",
        args: ArgKind::Required("pattern"),
        bang: false,
        delimited: true,
        completes: None,
        run: TypedHandler::Fallible(replace),
    },
    TypedCommand {
        name: "config-reload",
        aliases: &[],
        doc: "Read config.toml, its theme, keymap.toml, languages.toml and databases.toml again and apply what changed.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Plain(config_reload),
    },
    TypedCommand {
        name: "theme",
        aliases: &[],
        doc: "Use a theme until the next config reload; without a name, show the theme in use.",
        args: ArgKind::Optional("theme"),
        bang: false,
        delimited: false,
        completes: Some(Completes::Themes),
        run: TypedHandler::Plain(theme),
    },
    TypedCommand {
        name: "buffer-next",
        aliases: &["bn"],
        doc: "Show the next tab's document.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Plain(buffer_next),
    },
    TypedCommand {
        name: "buffer-previous",
        aliases: &["bp"],
        doc: "Show the previous tab's document.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: TypedHandler::Plain(buffer_previous),
    },
    TypedCommand {
        name: "buffer-close",
        aliases: &["bc"],
        doc: "Close the document, its views showing another one; ! closes it unsaved.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: TypedHandler::Fallible(buffer_close),
    },
];

/// In table order.
#[must_use]
pub fn typed_commands() -> &'static [TypedCommand] {
    &TYPED
}

/// `None` for a blank line. The argument is what follows the spaces after
/// the name, trailing spaces cut; for a delimited command it may follow
/// the name at once, kept as typed.
pub(crate) fn parse(line: &str) -> Option<Line<'_>> {
    let line = line.trim_start();
    if line.is_empty() {
        return None;
    }
    if let Some(line) = delimited(line) {
        return Some(line);
    }
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let (name, bang) = word
        .strip_suffix('!')
        .map_or((word, false), |name| (name, true));
    let argument = rest.trim_start_matches(' ').trim_end();
    Some(Line {
        name,
        bang,
        argument: (!argument.is_empty()).then_some(argument),
    })
}

fn delimited(line: &str) -> Option<Line<'_>> {
    TYPED
        .iter()
        .filter(|command| command.delimited)
        .flat_map(|command| std::iter::once(command.name).chain(command.aliases.iter().copied()))
        .find_map(|name| {
            let argument = line.strip_prefix(name)?;
            let next = argument.chars().next()?;
            let punctuation = !next.is_alphanumeric()
                && !next.is_whitespace()
                && !matches!(next, '!' | '\\' | '-' | '_');
            punctuation.then_some(Line {
                name,
                bang: false,
                argument: Some(argument),
            })
        })
}

pub(crate) fn find(name: &str) -> Option<&'static TypedCommand> {
    TYPED
        .iter()
        .find(|command| command.name == name || command.aliases.contains(&name))
}

/// # Errors
///
/// `UnknownCommand` for `!` on a command without it, `NoArgument` and
/// `MissingArgument` when the argument does not fit.
pub(crate) fn check(command: &TypedCommand, line: Line<'_>) -> Result<(), EditorError> {
    if line.bang && !command.bang {
        return Err(EditorError::UnknownCommand(format!("{}!", line.name)));
    }
    match (command.args, line.argument) {
        (ArgKind::None, Some(_)) => Err(EditorError::NoArgument(line.name.to_owned())),
        (ArgKind::Required(what), None) => Err(EditorError::MissingArgument {
            command: line.name.to_owned(),
            what,
        }),
        _ => Ok(()),
    }
}

fn open(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    match line.argument {
        Some(path) => ctx
            .editor_mut()
            .open_path(PathBuf::from(path), Place::Focused),
        None => Ok(()),
    }
}

fn vsplit(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    split(ctx, line, Axis::Vertical)
}

fn hsplit(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    split(ctx, line, Axis::Horizontal)
}

fn split(ctx: &mut Context<'_>, line: Line<'_>, axis: Axis) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    match line.argument {
        Some(path) => {
            let from = editor.focused();
            editor.open_path(PathBuf::from(path), Place::Split { from, axis })
        }
        None => editor.split_view(axis).map(drop),
    }
}

fn write(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    ctx.save(line.argument.map(PathBuf::from), line.bang)
}

fn write_all(ctx: &mut Context<'_>, line: Line<'_>) {
    let now = ctx.now();
    ctx.editor_mut().write_all(line.bang, now);
}

fn format(ctx: &mut Context<'_>, _: Line<'_>) {
    ctx.editor_mut().format_focused();
}

/// Closes the focused view while there are others; quits on the last.
fn quit(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    if ctx.editor_mut().close_focused_view()? {
        return Ok(());
    }
    quit_all(ctx, line);
    Ok(())
}

fn quit_all(ctx: &mut Context<'_>, line: Line<'_>) {
    if line.bang {
        ctx.request(Request::Quit { force: true });
    } else {
        ctx.editor_mut().ask_quit();
    }
}

fn write_quit(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    ctx.save(None, line.bang)?;
    if ctx.editor_mut().close_focused_view()? {
        return Ok(());
    }
    ctx.editor_mut().quit_after_saves(line.bang);
    Ok(())
}

fn log(ctx: &mut Context<'_>, _: Line<'_>) {
    ctx.request(Request::OpenLog);
}

fn recover(ctx: &mut Context<'_>, _: Line<'_>) {
    ctx.request(Request::ScanRecovery);
}

fn replace(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    match line.argument {
        Some(argument) => search::replace(ctx, argument),
        None => Ok(()),
    }
}

fn buffer_next(ctx: &mut Context<'_>, _: Line<'_>) {
    ctx.editor_mut().step_tab(1, true);
}

fn buffer_previous(ctx: &mut Context<'_>, _: Line<'_>) {
    ctx.editor_mut().step_tab(1, false);
}

fn buffer_close(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().close_buffer(line.bang)
}

fn config_reload(ctx: &mut Context<'_>, _: Line<'_>) {
    ctx.request(Request::ReloadConfig);
}

fn theme(ctx: &mut Context<'_>, line: Line<'_>) {
    if let Some(name) = line.argument {
        ctx.request(Request::SetTheme {
            name: name.to_owned(),
        });
    } else {
        let editor = ctx.editor_mut();
        let message = format!("theme {}", editor.theme_name());
        editor.set_message(message);
    }
}

fn goto(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let Some(argument) = line.argument else {
        return Ok(());
    };
    let number: usize = argument
        .parse()
        .map_err(|_| EditorError::NotALineNumber(argument.to_owned()))?;
    jump::jumping(ctx, |ctx| {
        motion::goto_line_index(ctx, number.saturating_sub(1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn line<'a>(name: &'a str, bang: bool, argument: Option<&'a str>) -> Line<'a> {
        Line {
            name,
            bang,
            argument,
        }
    }

    #[test]
    fn lines_split_into_name_bang_and_argument() {
        assert_eq!(parse("w"), Some(line("w", false, None)));
        assert_eq!(parse("w!"), Some(line("w", true, None)));
        assert_eq!(
            parse("w path with  spaces "),
            Some(line("w", false, Some("path with  spaces")))
        );
        assert_eq!(parse("  q  "), Some(line("q", false, None)));
        assert_eq!(parse("wq!"), Some(line("wq", true, None)));
        assert_eq!(parse("w!   a"), Some(line("w", true, Some("a"))));
        assert_eq!(parse(""), None);
        assert_eq!(parse("   "), None);
    }

    #[test]
    fn delimited_arguments_follow_the_name() {
        assert_eq!(parse("s/a/b/"), Some(line("s", false, Some("/a/b/"))));
        assert_eq!(parse("  s#a b #"), Some(line("s", false, Some("#a b #"))));
        assert_eq!(
            parse("replace/a/b "),
            Some(line("replace", false, Some("/a/b ")))
        );
        assert_eq!(parse("s /a/b/"), Some(line("s", false, Some("/a/b/"))));
        assert_eq!(parse("s!"), Some(line("s", true, None)));
        assert_eq!(parse("sx/a/"), Some(line("sx/a/", false, None)));
        assert_eq!(parse("s-a-b-"), Some(line("s-a-b-", false, None)));
        assert_eq!(parse("s"), Some(line("s", false, None)));
    }

    #[test]
    fn names_and_aliases_are_found() {
        for (name, found) in [
            ("o", "open"),
            ("open", "open"),
            ("w", "write"),
            ("q", "quit"),
            ("qa", "quit-all"),
            ("quit-all", "quit-all"),
            ("vs", "vsplit"),
            ("hs", "hsplit"),
            ("wq", "write-quit"),
            ("write-quit", "write-quit"),
            ("log", "log"),
            ("recover", "recover"),
            ("goto", "goto"),
            ("g", "goto"),
            ("s", "replace"),
            ("replace", "replace"),
        ] {
            assert_eq!(find(name).map(|c| c.name), Some(found), "{name}");
        }
        assert!(find("undo").is_none());
        assert!(find("").is_none());
    }

    #[test]
    fn arguments_and_bang_are_checked() {
        let check_line = |text| {
            let line = parse(text).unwrap_or_else(|| panic!("blank"));
            let command = find(line.name).unwrap_or_else(|| panic!("{text}"));
            check(command, line)
        };
        assert_eq!(check_line("w"), Ok(()));
        assert_eq!(check_line("w! a"), Ok(()));
        assert_eq!(check_line("o a"), Ok(()));
        assert_eq!(
            check_line("o"),
            Err(EditorError::MissingArgument {
                command: "o".to_owned(),
                what: "path"
            })
        );
        assert_eq!(
            check_line("q a"),
            Err(EditorError::NoArgument("q".to_owned()))
        );
        assert_eq!(
            check_line("log!"),
            Err(EditorError::UnknownCommand("log!".to_owned()))
        );
        assert_eq!(
            check_line("log x"),
            Err(EditorError::NoArgument("log".to_owned()))
        );
    }
}

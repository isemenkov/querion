use std::path::PathBuf;

use crate::command::Context;
use crate::error::EditorError;
use crate::motion;
use crate::request::Request;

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
    pub run: fn(&mut Context<'_>, Line<'_>) -> Result<(), EditorError>,
}

/// A `:` line split into `name[!] [argument]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line<'a> {
    pub name: &'a str,
    pub bang: bool,
    pub argument: Option<&'a str>,
}

const TYPED: [TypedCommand; 7] = [
    TypedCommand {
        name: "open",
        aliases: &["o"],
        doc: "Open a file in the focused view.",
        args: ArgKind::Required("path"),
        bang: false,
        run: open,
    },
    TypedCommand {
        name: "write",
        aliases: &["w"],
        doc: "Save the document, to a new path if one is given; ! saves over a file changed on disk.",
        args: ArgKind::Optional("path"),
        bang: true,
        run: write,
    },
    TypedCommand {
        name: "quit",
        aliases: &["q"],
        doc: "Quit, asking first when documents are unsaved; ! quits without asking.",
        args: ArgKind::None,
        bang: true,
        run: quit,
    },
    TypedCommand {
        name: "write-quit",
        aliases: &["wq"],
        doc: "Save the document and quit; ! saves over a changed file and quits whatever is unsaved.",
        args: ArgKind::None,
        bang: true,
        run: write_quit,
    },
    TypedCommand {
        name: "log",
        aliases: &[],
        doc: "Open the log file.",
        args: ArgKind::None,
        bang: false,
        run: log,
    },
    TypedCommand {
        name: "recover",
        aliases: &[],
        doc: "Look for unsaved documents a crash left and offer to restore them.",
        args: ArgKind::None,
        bang: false,
        run: recover,
    },
    TypedCommand {
        name: "goto",
        aliases: &["g"],
        doc: "Go to a line by its number; past the end goes to the last line.",
        args: ArgKind::Required("line number"),
        bang: false,
        run: goto,
    },
];

/// In table order.
#[must_use]
pub fn typed_commands() -> &'static [TypedCommand] {
    &TYPED
}

/// `None` for a blank line. The argument is what follows the spaces after
/// the name, trailing spaces cut.
pub(crate) fn parse(line: &str) -> Option<Line<'_>> {
    let line = line.trim_start();
    if line.is_empty() {
        return None;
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

#[allow(clippy::unnecessary_wraps)]
fn open(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    if let Some(path) = line.argument {
        ctx.editor_mut().open_path(PathBuf::from(path));
    }
    Ok(())
}

fn write(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    ctx.save(line.argument.map(PathBuf::from), line.bang)
}

#[allow(clippy::unnecessary_wraps)]
fn quit(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    if line.bang {
        ctx.request(Request::Quit { force: true });
    } else {
        ctx.editor_mut().ask_quit();
    }
    Ok(())
}

fn write_quit(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    ctx.save(None, line.bang)?;
    ctx.request(Request::Quit { force: line.bang });
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn log(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.request(Request::OpenLog);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn recover(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.request(Request::ScanRecovery);
    Ok(())
}

fn goto(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let Some(argument) = line.argument else {
        return Ok(());
    };
    let number: usize = argument
        .parse()
        .map_err(|_| EditorError::NotALineNumber(argument.to_owned()))?;
    motion::goto_line_index(ctx, number.saturating_sub(1))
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
    fn names_and_aliases_are_found() {
        for (name, found) in [
            ("o", "open"),
            ("open", "open"),
            ("w", "write"),
            ("q", "quit"),
            ("wq", "write-quit"),
            ("write-quit", "write-quit"),
            ("log", "log"),
            ("recover", "recover"),
            ("goto", "goto"),
            ("g", "goto"),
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
    }
}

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
    pub run: fn(&mut Context<'_>, Line<'_>) -> Result<(), EditorError>,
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

const TYPED: [TypedCommand; 33] = [
    TypedCommand {
        name: "open",
        aliases: &["o"],
        doc: "Open a file in the focused view.",
        args: ArgKind::Required("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: open,
    },
    TypedCommand {
        name: "write",
        aliases: &["w"],
        doc: "Save the document, to a new path if one is given; ! saves over a file changed on disk.",
        args: ArgKind::Optional("path"),
        bang: true,
        delimited: false,
        completes: None,
        run: write,
    },
    TypedCommand {
        name: "write-all",
        aliases: &["wa"],
        doc: "Save every modified document with a file; ! saves over files changed on disk.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: write_all,
    },
    TypedCommand {
        name: "format",
        aliases: &["fmt"],
        doc: "Format the document with its language's formatter or its language server.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: format,
    },
    TypedCommand {
        name: "vsplit",
        aliases: &["vs"],
        doc: "Split the view, the new one to the right, showing a file if one is given.",
        args: ArgKind::Optional("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: vsplit,
    },
    TypedCommand {
        name: "hsplit",
        aliases: &["hs"],
        doc: "Split the view, the new one below, showing a file if one is given.",
        args: ArgKind::Optional("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: hsplit,
    },
    TypedCommand {
        name: "new-window",
        aliases: &[],
        doc: "Open another window on this project, showing the same documents.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: new_window,
    },
    TypedCommand {
        name: "quit",
        aliases: &["q"],
        doc: "Close the view; on a window's last one close the window while others are open, else quit, asking first when documents are unsaved; ! quits without asking.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: quit,
    },
    TypedCommand {
        name: "quit-all",
        aliases: &["qa"],
        doc: "Quit, asking first when documents are unsaved; ! quits without asking.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: quit_all,
    },
    TypedCommand {
        name: "write-quit",
        aliases: &["wq"],
        doc: "Save the document, then close the view, on a window's last one the window while others are open, else quit; ! saves over a changed file and quits whatever is unsaved.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: write_quit,
    },
    TypedCommand {
        name: "log",
        aliases: &[],
        doc: "Open the log file.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: log,
    },
    TypedCommand {
        name: "profile",
        aliases: &[],
        doc: "Show how long frames and background jobs took since the last report.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: profile,
    },
    TypedCommand {
        name: "problems",
        aliases: &[],
        doc: "Show the problems of the open files.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: problems,
    },
    TypedCommand {
        name: "locations",
        aliases: &[],
        doc: "Show the kept locations.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: locations,
    },
    TypedCommand {
        name: "recover",
        aliases: &[],
        doc: "Look for unsaved documents a crash left and offer to restore them.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: recover,
    },
    TypedCommand {
        name: "goto",
        aliases: &["g"],
        doc: "Go to a line by its number; past the end goes to the last line.",
        args: ArgKind::Required("line number"),
        bang: false,
        delimited: false,
        completes: None,
        run: goto,
    },
    TypedCommand {
        name: "replace",
        aliases: &["s"],
        doc: "Replace each match of a regex inside each selection: /pattern/replacement/, any delimiter, $1 and ${name} for groups.",
        args: ArgKind::Required("pattern"),
        bang: false,
        delimited: true,
        completes: None,
        run: replace,
    },
    TypedCommand {
        name: "lsp-restart",
        aliases: &[],
        doc: "Start the file's language server again, also after it stopped crashing.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: lsp_restart,
    },
    TypedCommand {
        name: "lsp-messages",
        aliases: &[],
        doc: "List the language servers, their states and their messages.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: lsp_messages,
    },
    TypedCommand {
        name: "config-reload",
        aliases: &[],
        doc: "Read config.toml, its theme, keymap.toml, languages.toml and databases.toml again and apply what changed.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: config_reload,
    },
    TypedCommand {
        name: "theme",
        aliases: &[],
        doc: "Use a theme until the next config reload; without a name, show the theme in use.",
        args: ArgKind::Optional("theme"),
        bang: false,
        delimited: false,
        completes: Some(Completes::Themes),
        run: theme,
    },
    TypedCommand {
        name: "buffer-next",
        aliases: &["bn"],
        doc: "Show the next tab's document.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: buffer_next,
    },
    TypedCommand {
        name: "buffer-previous",
        aliases: &["bp"],
        doc: "Show the previous tab's document.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: buffer_previous,
    },
    TypedCommand {
        name: "buffer-close",
        aliases: &["bc"],
        doc: "Close the document, its views showing another one; ! closes it unsaved.",
        args: ArgKind::None,
        bang: true,
        delimited: false,
        completes: None,
        run: buffer_close,
    },
    TypedCommand {
        name: "copy-location",
        aliases: &[],
        doc: "Copy where each selection is as path:line or path:start-end, the path relative to the repository root.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: copy_location,
    },
    TypedCommand {
        name: "grep",
        aliases: &[],
        doc: "Search the text of the files under the project root, the argument typed.",
        args: ArgKind::Optional("text"),
        bang: false,
        delimited: false,
        completes: None,
        run: grep,
    },
    TypedCommand {
        name: "picker-resume",
        aliases: &[],
        doc: "Open the last closed picker again with its query, selection and marks.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: picker_resume,
    },
    TypedCommand {
        name: "explorer-move",
        aliases: &[],
        doc: "Move or rename the file; into a directory that exists keeping its name, missing parents made.",
        args: ArgKind::Required("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: explorer_move,
    },
    TypedCommand {
        name: "explorer-copy",
        aliases: &[],
        doc: "Copy the file as saved on disk; into a directory that exists keeping its name.",
        args: ArgKind::Required("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: explorer_copy,
    },
    TypedCommand {
        name: "explorer-delete",
        aliases: &[],
        doc: "Move the file to the trash after a question; the document stays open.",
        args: ArgKind::None,
        bang: false,
        delimited: false,
        completes: None,
        run: explorer_delete,
    },
    TypedCommand {
        name: "explorer-new",
        aliases: &[],
        doc: "Create an empty file and open it, or a directory for a path ending in /.",
        args: ArgKind::Required("path"),
        bang: false,
        delimited: false,
        completes: None,
        run: explorer_new,
    },
    TypedCommand {
        name: "git-add",
        aliases: &[],
        doc: "Stage the changed files a glob matches from the repository root: * within a directory, ** across.",
        args: ArgKind::Required("glob"),
        bang: false,
        delimited: false,
        completes: None,
        run: crate::git_status::git_add,
    },
    TypedCommand {
        name: "git-unstage",
        aliases: &[],
        doc: "Unstage the staged files a glob matches from the repository root: * within a directory, ** across.",
        args: ArgKind::Required("glob"),
        bang: false,
        delimited: false,
        completes: None,
        run: crate::git_status::git_unstage,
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

#[allow(clippy::unnecessary_wraps)]
fn grep(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let text = line.argument.unwrap_or_default();
    ctx.editor_mut().grep_picker(text, text.chars().count());
    Ok(())
}

fn open(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    match line.argument {
        Some(path) => ctx
            .editor_mut()
            .open_path(PathBuf::from(path), Place::Focused),
        None => Ok(()),
    }
}

#[allow(clippy::unnecessary_wraps)]
fn new_window(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().new_window();
    Ok(())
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

#[allow(clippy::unnecessary_wraps)]
fn write_all(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let now = ctx.now();
    ctx.editor_mut().write_all(line.bang, now);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn format(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().format_focused(false);
    Ok(())
}

fn copy_location(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    crate::commands::copy_location(ctx)
}

#[allow(clippy::unnecessary_wraps)]
fn picker_resume(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().resume_picker();
    Ok(())
}

/// Closes the focused view while there are others; quits on the last.
fn quit(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    if ctx.editor_mut().close_focused_or_window()? {
        return Ok(());
    }
    quit_all(ctx, line)
}

#[allow(clippy::unnecessary_wraps)]
fn quit_all(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    if line.bang {
        ctx.request(Request::Quit { force: true });
    } else {
        ctx.editor_mut().ask_quit();
    }
    Ok(())
}

fn write_quit(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    ctx.save(None, line.bang)?;
    if ctx.editor_mut().close_focused_or_window()? {
        return Ok(());
    }
    ctx.editor_mut().quit_after_saves(line.bang);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn log(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.request(Request::OpenLog);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn profile(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.request(Request::ProfileReport);
    Ok(())
}

fn problems(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    crate::panels::problems_panel(ctx)
}

fn locations(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    crate::panels::locations_panel(ctx)
}

#[allow(clippy::unnecessary_wraps)]
fn recover(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.request(Request::ScanRecovery);
    Ok(())
}

fn replace(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    match line.argument {
        Some(argument) => search::replace(ctx, argument),
        None => Ok(()),
    }
}

#[allow(clippy::unnecessary_wraps)]
fn buffer_next(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().step_tab(1, true);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn buffer_previous(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().step_tab(1, false);
    Ok(())
}

fn buffer_close(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().close_buffer(line.bang)
}

fn lsp_restart(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    let document = ctx.view().document();
    if !ctx.document().has_language_server() {
        return Err(EditorError::NoLanguageServer);
    }
    ctx.request(Request::RestartLanguageServer { document });
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn lsp_messages(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_server_messages();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn config_reload(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.request(Request::ReloadConfig);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn theme(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    if let Some(name) = line.argument {
        ctx.request(Request::SetTheme {
            name: name.to_owned(),
        });
    } else {
        let editor = ctx.editor_mut();
        let message = format!("theme {}", editor.theme_name());
        editor.set_message(message);
    }
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn explorer_move(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let typed = line.argument.unwrap_or_default();
    ctx.editor_mut().move_focused_file(typed, false);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn explorer_copy(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let typed = line.argument.unwrap_or_default();
    ctx.editor_mut().move_focused_file(typed, true);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn explorer_delete(ctx: &mut Context<'_>, _: Line<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().delete_focused_file();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn explorer_new(ctx: &mut Context<'_>, line: Line<'_>) -> Result<(), EditorError> {
    let typed = line.argument.unwrap_or_default();
    ctx.editor_mut().new_file(typed);
    Ok(())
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
            ("profile", "profile"),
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
            check_line("profile!"),
            Err(EditorError::UnknownCommand("profile!".to_owned()))
        );
        assert_eq!(
            check_line("profile x"),
            Err(EditorError::NoArgument("profile".to_owned()))
        );
    }
}

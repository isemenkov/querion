use std::path::Path;
use std::time::Instant;

use querion_config::keymap::{self, KeymapFile};
use querion_config::{Experiment, Experiments, KeyCode, KeySequence, Modifiers};
use querion_editor::{
    Command, Context, Editor, EditorError, Invocation, KeyPress, Keymap, Lookup, Mode, Scope,
};

const KNOWN: &[Experiment] = &[Experiment {
    name: "demo",
    about: "Enter insert mode.",
}];
const USER: &str = "/c/querion/keymap.toml";

#[allow(clippy::unnecessary_wraps)]
fn enter_insert(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.set_mode(Mode::Insert);
    Ok(())
}

fn experiments(on: bool) -> Experiments {
    let mut experiments = Experiments::none(KNOWN);
    assert!(experiments.set("demo", on));
    experiments
}

fn editor(on: bool) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let registered = editor.register(Command {
        name: "exp_demo",
        doc: "Enter insert mode, as an experiment.",
        run: enter_insert,
        scope: Scope::Text,
    });
    assert_eq!(registered, Ok(()));
    let user = keymap::parse("[normal]\nX = \"exp_demo\"\n", Path::new(USER))
        .unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_experiments(experiments(on));
    editor
}

fn press(editor: &mut Editor, text: &str) -> Result<(), EditorError> {
    let seq = KeySequence::parse(text).unwrap_or_else(|err| panic!("{err}"));
    let mut result = Ok(());
    for &key in seq.keys() {
        let text = match key.code {
            KeyCode::Char(c) if key.mods.is_empty() || key.mods == Modifiers::SHIFT => {
                Some(c.to_string())
            }
            _ => None,
        };
        result = editor.key(
            &KeyPress {
                key,
                fallback: None,
                text,
            },
            Instant::now(),
        );
    }
    result
}

fn palette_labels(editor: &mut Editor) -> Vec<String> {
    let opened = editor.run("command_palette", Invocation::new(Instant::now()));
    assert_eq!(opened, Ok(()));
    let labels = editor.picker().map_or_default(|picker| {
        picker
            .items()
            .iter()
            .map(|item| item.cells[0].text.to_string())
            .collect()
    });
    editor.close_picker();
    labels
}

#[test]
fn experiments_are_off_until_set() {
    let mut editor = Editor::new();
    editor.set_experiments(experiments(true));
    assert!(editor.experiment("demo"));
    editor.set_experiments(experiments(false));
    assert!(!editor.experiment("demo"));
}

#[test]
fn an_off_experiment_hides_its_commands_from_the_palette() {
    let mut off = editor(false);
    let labels = palette_labels(&mut off);
    assert!(!labels.iter().any(|label| label == "exp_demo"));
    assert!(labels.iter().any(|label| label == "command_palette"));
    let mut on = editor(true);
    let shown = palette_labels(&mut on);
    assert!(shown.iter().any(|label| label == "exp_demo"));
    assert_eq!(shown.len(), labels.len() + 1);
}

#[test]
fn running_an_off_command_says_so_and_changes_nothing() {
    let mut editor = editor(false);
    let error = editor.run("exp_demo", Invocation::new(Instant::now()));
    assert_eq!(error, Err(EditorError::ExperimentOff("demo".to_owned())));
    assert_eq!(
        error.err().map(|e| e.to_string()).as_deref(),
        Some("demo is an experimental feature that is off")
    );
    assert_eq!(editor.mode(), Mode::Normal);
    assert_eq!(
        press(&mut editor, "X"),
        Err(EditorError::ExperimentOff("demo".to_owned()))
    );
    assert_eq!(editor.mode(), Mode::Normal);
    assert_eq!(
        editor.run_typed("exp_demo", Instant::now()),
        Err(EditorError::ExperimentOff("demo".to_owned()))
    );
    assert_eq!(editor.mode(), Mode::Normal);
}

#[test]
fn running_an_on_command_runs_it() {
    let mut editor = editor(true);
    assert_eq!(press(&mut editor, "X"), Ok(()));
    assert_eq!(editor.mode(), Mode::Insert);
}

#[test]
fn an_exp_command_of_no_known_experiment_is_off() {
    let mut editor = Editor::with_builtin_commands();
    let registered = editor.register(Command {
        name: "exp_stray",
        doc: "Enter insert mode.",
        run: enter_insert,
        scope: Scope::Text,
    });
    assert_eq!(registered, Ok(()));
    editor.set_experiments(experiments(true));
    assert_eq!(
        editor.run("exp_stray", Invocation::new(Instant::now())),
        Err(EditorError::ExperimentOff("stray".to_owned()))
    );
    assert!(!palette_labels(&mut editor).iter().any(|l| l == "exp_stray"));
}

#[test]
fn completion_leaves_out_off_commands() {
    for (on, completed) in [(false, ":exp_"), (true, ":exp_demo")] {
        let mut editor = editor(on);
        assert_eq!(press(&mut editor, ": e x p _ tab"), Ok(()));
        assert_eq!(
            editor.prompt().map(|prompt| format!(":{}", prompt.input())),
            Some(completed.to_owned()),
            "{on}"
        );
    }
}

#[test]
fn every_experimental_builtin_command_has_its_experiment() {
    let editor = Editor::with_builtin_commands();
    let experimental: Vec<&str> = editor
        .registry()
        .iter()
        .map(|command| command.name)
        .chain(
            querion_editor::typed_commands()
                .iter()
                .map(|command| command.name),
        )
        .filter(|name| name.starts_with(querion_config::EXPERIMENTAL_PREFIX))
        .collect();
    let known = Experiments::default();
    let orphans: Vec<&str> = experimental
        .iter()
        .copied()
        .filter(|name| known.of_command(name).is_none())
        .collect();
    assert_eq!(orphans, Vec::<&str>::new());
    assert_eq!(
        experimental,
        ["exp_snippets_end", "exp_snippets_next", "exp_snippets_prev"]
    );
}

#[test]
fn bindings_to_promoted_commands_warn_under_their_old_names() {
    let editor = Editor::with_builtin_commands();
    let user = keymap::parse(
        "[normal]\nw = \"exp_git_status\"\nX = \"exp_explorer_root\"\nu = \"exp_hex_toggle\"\nU = \"exp_ssh_connect\"\nb = \"exp_ssh_reconnect\"\n",
        Path::new(USER),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let resolved = Keymap::resolve_with_warnings(&keymap::defaults(), &user, editor.registry());
    let Ok((keymap, warnings)) = resolved else {
        panic!("{resolved:?}");
    };
    assert_eq!(
        warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
        [
            format!("{USER}:2: no command named exp_git_status, ignored"),
            format!("{USER}:3: no command named exp_explorer_root, ignored"),
            format!("{USER}:4: no command named exp_hex_toggle, ignored"),
            format!("{USER}:5: no command named exp_ssh_connect, ignored"),
            format!("{USER}:6: no command named exp_ssh_reconnect, ignored"),
        ]
    );
    let w = KeySequence::parse("w").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        keymap.lookup(Mode::Normal, w.keys()),
        Lookup::Command("move_next_word_start")
    );
}

#[test]
fn bindings_to_gone_experiments_are_warnings() {
    let editor = editor(false);
    let user = keymap::parse(
        "[normal]\nu = \"redo\"\nw = \"exp_gone\"\nX = \"exp_demo\"\n[select]\nq = \"exp_gone_run\"\n",
        Path::new(USER),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let resolved = Keymap::resolve_with_warnings(&keymap::defaults(), &user, editor.registry());
    let Ok((keymap, warnings)) = resolved else {
        panic!("{resolved:?}");
    };
    assert_eq!(
        warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
        [
            format!("{USER}:3: no command named exp_gone, ignored"),
            format!("{USER}:6: no command named exp_gone_run, ignored"),
        ]
    );
    let builtin = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let w = KeySequence::parse("w").unwrap_or_else(|err| panic!("{err}"));
    let u = KeySequence::parse("u").unwrap_or_else(|err| panic!("{err}"));
    let x = KeySequence::parse("X").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        keymap.lookup(Mode::Normal, w.keys()),
        builtin.lookup(Mode::Normal, w.keys())
    );
    assert_eq!(
        keymap.lookup(Mode::Normal, u.keys()),
        Lookup::Command("redo")
    );
    assert_eq!(
        keymap.lookup(Mode::Normal, x.keys()),
        Lookup::Command("exp_demo")
    );
}

#[test]
fn other_unknown_commands_stay_errors() {
    let editor = Editor::with_builtin_commands();
    let user = keymap::parse(
        "[normal]\nw = \"exp_gone\"\nx = \"no_such\"\n",
        Path::new(USER),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let resolved = Keymap::resolve_with_warnings(&keymap::defaults(), &user, editor.registry());
    assert_eq!(
        resolved.map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>()),
        Err(vec![format!("{USER}:3: no command named no_such")])
    );
}

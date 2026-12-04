use std::path::PathBuf;
use std::time::Instant;

use querion_config::keymap;
use querion_config::{Key, KeyCode, KeySequence};
use querion_core::{Range, Rope, Selection};
use querion_editor::{
    BranchOutcome, Commit, Editor, EditorError, FileText, Invocation, KeyPress, Keymap, LOG_NAME,
    LogBatch, LogRow, LogStart, ObjectId, PickerKind, Place, PromptKind, Ref, RefKind, RefsFor,
    RefsMode, RefsState, Repo, Request, SharedGraph, SwitchRef,
};
use querion_git::{Order, RefEntry};

fn on() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from("/r"), PathBuf::from("/r"));
    editor
}

pub(crate) fn repo() -> Repo {
    Repo {
        root: PathBuf::from("/r"),
        git_dir: PathBuf::from("/r/.git"),
        common_dir: PathBuf::from("/r/.git"),
    }
}

pub(crate) fn id(n: usize) -> ObjectId {
    ObjectId::parse(&format!("{n:040x}")).unwrap_or_else(|| panic!("{n}"))
}

/// Commits `n - 1` down to 0, each the parent of the one before.
pub(crate) fn chain(n: usize) -> Vec<Commit> {
    (0..n)
        .rev()
        .map(|k| Commit {
            id: id(k + 1),
            parents: if k == 0 { Vec::new() } else { vec![id(k)] },
            refs: if k + 1 == n {
                vec![Ref {
                    kind: RefKind::Head,
                    name: "main".into(),
                }]
            } else {
                Vec::new()
            },
            author: "Ann".into(),
            time: 0,
            subject: format!("c{k}"),
        })
        .collect()
}

pub(crate) fn run(editor: &mut Editor, name: &str) -> Result<(), EditorError> {
    editor.run(name, Invocation::new(Instant::now()))
}

/// Runs `git_log` and answers its load: the load and its graph.
pub(crate) fn opened(editor: &mut Editor) -> (u64, SharedGraph) {
    run(editor, "git_log").unwrap_or_else(|err| panic!("{err}"));
    let load = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitLogLoad {
                load,
                start: LogStart::Discover { .. },
                order: Order::Topo,
                scope: None,
                graph,
            } => Some((load, graph)),
            _ => None,
        });
    load.unwrap_or_else(|| panic!("no load asked"))
}

/// Sends the commits as one batch each, laid out in turn.
pub(crate) struct Feed {
    graph: SharedGraph,
    waiting: Vec<Commit>,
    first: bool,
    refs: RefsState,
}

impl Feed {
    pub(crate) fn new(graph: SharedGraph) -> Self {
        Self {
            graph,
            waiting: Vec::new(),
            first: true,
            refs: RefsState::default(),
        }
    }

    /// The refs the first batch carries.
    pub(crate) fn with_refs(mut self, refs: RefsState) -> Self {
        self.refs = refs;
        self
    }

    pub(crate) fn send(
        &mut self,
        editor: &mut Editor,
        load: u64,
        commits: &[Commit],
        done: bool,
    ) -> bool {
        self.waiting.extend(commits.iter().cloned());
        let laid = {
            let mut graph = self.graph.lock();
            let mut laid = graph.push(commits);
            if done {
                laid.extend(graph.finish());
            }
            laid
        };
        let rows: Vec<LogRow> = laid
            .into_iter()
            .map(|graph| LogRow {
                commit: self.waiting.remove(0),
                graph,
            })
            .collect();
        let first = std::mem::replace(&mut self.first, false);
        editor.git_log_batch(
            load,
            LogBatch {
                repo: first.then(repo),
                refs: first.then(|| self.refs.clone()),
                rows,
                done,
            },
        )
    }
}

fn log_text(editor: &Editor) -> String {
    let doc = editor
        .git_log_document()
        .unwrap_or_else(|| panic!("no log"));
    editor
        .document(doc)
        .map_or_default(|doc| doc.text().to_string())
}

pub(crate) fn cursor_line(editor: &Editor) -> usize {
    let view = editor.focused_view();
    let text = editor.focused_document().text();
    text.char_to_line(view.selection().primary().head)
}

#[test]
fn the_log_is_a_read_only_tab_kept_out_of_sessions_and_saves() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    assert_eq!(editor.git_log_document(), None);
    let mut feed = Feed::new(graph);
    assert!(feed.send(&mut editor, load, &chain(3), true));
    let doc = editor
        .git_log_document()
        .unwrap_or_else(|| panic!("no log"));
    assert_eq!(editor.focused_view().document(), doc);
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.name(), LOG_NAME);
    assert!(document.is_generated() && !document.is_modified());
    assert_eq!(document.path(), None);
    assert_eq!(log_text(&editor).lines().count(), 3);
    assert!(log_text(&editor).starts_with("main c2"));
    assert!(editor.tabs().contains(&doc));
    assert!(matches!(
        run(&mut editor, "delete_selection"),
        Err(EditorError::ReadOnly(_))
    ));
    assert!(matches!(
        editor.run_typed("w", Instant::now()),
        Err(EditorError::ReadOnly(_))
    ));
    assert!(editor.session().is_none(), "no view on a file is kept");
    assert_eq!(editor.modified_documents(), []);
    let scratch = editor.open_document(Rope::from("x"), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.document(doc).is_ok(), "the log stays open when left");
    assert!(editor.tabs().contains(&doc));
    run(&mut editor, "git_log").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused_view().document(), doc);
    assert!(
        !editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::GitLogLoad { .. })),
        "an open log is shown, not loaded again"
    );
}

#[test]
fn closing_the_log_stops_its_load() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(3), false);
    editor.take_requests();
    run(&mut editor, "buffer_close").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.git_log_document(), None);
    assert!(
        editor
            .take_requests()
            .contains(&Request::GitLogStop { load })
    );
}

#[test]
fn appending_a_batch_keeps_the_cursor_and_more_is_asked_near_the_end() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    let commits = chain(8);
    let mut feed = Feed::new(graph);
    feed.send(&mut editor, load, &commits[..4], false);
    let more = |editor: &mut Editor| {
        editor
            .take_requests()
            .contains(&Request::GitLogMore { load })
    };
    assert!(more(&mut editor), "the view is within the ahead rows");
    assert!(!more(&mut editor), "asked once until it comes");
    let text = editor.focused_document().text().clone();
    let pos = text.line_to_char(1) + 2;
    let view = editor.focused();
    editor
        .set_selection(view, Selection::point(pos))
        .unwrap_or_else(|err| panic!("{err}"));
    feed.send(&mut editor, load, &commits[4..], true);
    assert_eq!(
        editor.focused_view().selection().primary(),
        Range::point(pos)
    );
    assert_eq!(log_text(&editor).lines().count(), 8);
    assert!(!more(&mut editor), "the log ended");
}

#[test]
fn an_answer_of_an_older_load_is_dropped() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(2), true);
    assert!(!editor.git_log_batch(load + 7, LogBatch::default()));
}

#[test]
fn copy_hash_copies_the_commit_of_each_cursor() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(3), true);
    let text = editor.focused_document().text().clone();
    let view = editor.focused();
    let selection = Selection::new(
        vec![
            Range::point(text.line_to_char(0)),
            Range::point(text.line_to_char(2) + 3),
        ],
        0,
    )
    .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "git_log_copy_hash").unwrap_or_else(|err| panic!("{err}"));
    let copied: Vec<String> = editor
        .registers()
        .get('+')
        .unwrap_or_default()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(copied, [id(3).to_string(), id(1).to_string()]);
    assert_eq!(editor.message(), Some("copied 2 hashes"));
    let one = Selection::point(text.line_to_char(1));
    editor
        .set_selection(view, one)
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "git_log_copy_hash").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.message(), Some("copied 0000000"));
}

#[test]
fn a_jump_to_a_ref_loads_batches_until_its_commit_comes() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    let commits = chain(9);
    let mut feed = Feed::new(graph);
    feed.send(&mut editor, load, &commits[..3], false);
    editor.take_requests();
    run(&mut editor, "git_log_branches").unwrap_or_else(|err| panic!("{err}"));
    let asked = editor.take_requests().into_iter().any(|request| {
        request
            == Request::GitLogRefs {
                load,
                repo: repo(),
                purpose: RefsFor::Picker { filter: false },
            }
    });
    assert!(asked);
    let tag = RefEntry {
        kind: RefKind::Tag,
        name: "v1".into(),
        target: id(2),
        current: false,
        track: None,
        date: 0,
    };
    let state = RefsState {
        refs: vec![tag],
        head: Some(id(9)),
    };
    assert!(editor.git_log_refs(load, RefsFor::Picker { filter: false }, Ok(state)));
    assert_eq!(editor.picker().map(querion_editor::Picker::len), Some(1));
    editor
        .key(
            &KeyPress::new(Key::parse("ret").unwrap_or_else(|err| panic!("{err}"))),
            Instant::now(),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_none());
    assert!(
        !editor
            .take_requests()
            .contains(&Request::GitLogMore { load }),
        "the batch asked before is still on its way"
    );
    assert!(editor.git_log_jumping());
    assert_eq!(editor.deadline(), None);
    feed.send(&mut editor, load, &commits[3..6], false);
    assert!(
        editor
            .take_requests()
            .contains(&Request::GitLogMore { load })
    );
    feed.send(&mut editor, load, &commits[6..], true);
    assert_eq!(cursor_line(&editor), 7);
    assert!(!editor.git_log_jumping());
    assert_eq!(editor.message(), None);
}

#[test]
fn esc_stops_a_jump_waiting_for_its_commit() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    let mut feed = Feed::new(graph);
    feed.send(&mut editor, load, &chain(5)[..2], false);
    run(&mut editor, "git_log_branches").unwrap_or_else(|err| panic!("{err}"));
    let state = RefsState {
        refs: vec![RefEntry {
            kind: RefKind::Local,
            name: "old".into(),
            target: id(1),
            current: false,
            track: None,
            date: 0,
        }],
        head: None,
    };
    editor.git_log_refs(load, RefsFor::Picker { filter: false }, Ok(state));
    let key = |text: &str| KeyPress::new(Key::parse(text).unwrap_or_else(|err| panic!("{err}")));
    editor
        .key(&key("ret"), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .key(&key("esc"), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.message(), Some("stopped loading"));
    assert_eq!(editor.deadline(), None);
}

#[test]
fn refresh_reloads_only_when_refs_moved_and_keeps_the_commit() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(4), true);
    let view = editor.focused();
    let text = editor.focused_document().text().clone();
    editor
        .set_selection(view, Selection::point(text.line_to_char(2)))
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    run(&mut editor, "git_log_refresh").unwrap_or_else(|err| panic!("{err}"));
    let refs_asked = |editor: &mut Editor| {
        editor.take_requests().into_iter().any(|request| {
            matches!(
                request,
                Request::GitLogRefs {
                    purpose: RefsFor::Refresh,
                    ..
                }
            )
        })
    };
    assert!(refs_asked(&mut editor));
    assert!(editor.git_log_refs(load, RefsFor::Refresh, Ok(RefsState::default())));
    assert!(
        !editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::GitLogLoad { .. })),
        "nothing moved"
    );
    editor.refresh_git_log();
    assert!(refs_asked(&mut editor));
    let moved = RefsState {
        refs: Vec::new(),
        head: Some(id(5)),
    };
    editor.git_log_refs(load, RefsFor::Refresh, Ok(moved));
    let reload = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitLogLoad {
                load,
                start: LogStart::Repo(_),
                graph,
                ..
            } => Some((load, graph)),
            _ => None,
        });
    let (load, graph) = reload.unwrap_or_else(|| panic!("no reload"));
    let mut commits = chain(5);
    commits[0].refs.clear();
    Feed::new(graph).send(&mut editor, load, &commits, true);
    assert_eq!(cursor_line(&editor), 3, "still on c1");
}

#[test]
fn the_order_toggles_and_reloads() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(2), true);
    editor.take_requests();
    run(&mut editor, "git_log_order").unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.take_requests().into_iter().any(|request| matches!(
        request,
        Request::GitLogLoad {
            order: Order::Date,
            ..
        }
    )));
}

#[test]
fn a_failed_first_load_leaves_no_log() {
    let mut editor = on();
    let (load, _) = opened(&mut editor);
    assert!(editor.git_log_failed(load, "not a git repository"));
    assert_eq!(editor.git_log_document(), None);
    assert_eq!(editor.message(), Some("not a git repository"));
    let (again, _) = opened(&mut editor);
    assert!(again > load);
}

#[test]
fn a_wider_view_pads_the_lines_again() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(2), true);
    let view = editor.focused();
    editor
        .set_view_size(view, 10, 80)
        .unwrap_or_else(|err| panic!("{err}"));
    let first = log_text(&editor)
        .lines()
        .next()
        .map(|line| line.chars().count());
    assert_eq!(first, Some(80));
    editor
        .set_view_size(view, 10, 100)
        .unwrap_or_else(|err| panic!("{err}"));
    let first = log_text(&editor)
        .lines()
        .next()
        .map(|line| line.chars().count());
    assert_eq!(first, Some(100));
}

pub(crate) fn keyed(user: &str) -> Editor {
    let mut editor = on();
    let file = keymap::parse(user, std::path::Path::new("/c/keymap.toml"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = Keymap::resolve(&keymap::defaults(), &file, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor
}

pub(crate) fn type_keys(editor: &mut Editor, typed: &str) {
    let sequence = KeySequence::parse(typed).unwrap_or_else(|err| panic!("{err}"));
    for key in sequence.keys() {
        let text = match key.code {
            KeyCode::Char(c) if key.mods.is_empty() => Some(c.to_string()),
            _ => None,
        };
        let press = KeyPress {
            key: *key,
            fallback: None,
            text,
        };
        editor
            .key(&press, Instant::now())
            .unwrap_or_else(|err| panic!("{typed}: {err}"));
    }
}

fn shows_details(editor: &mut Editor) -> bool {
    editor
        .take_requests()
        .iter()
        .any(|request| matches!(request, Request::GitLogShow { .. }))
}

#[test]
fn the_log_keys_run_there_and_other_keys_reach_the_mode() {
    let mut editor = keyed("");
    editor.open_file(
        PathBuf::from("/r/a.txt"),
        FileText::new(Rope::from_str("text\n")),
        Place::Focused,
    );
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(3), true);
    editor.take_requests();
    type_keys(&mut editor, "y");
    assert_eq!(editor.message(), Some("copied 0000000"));
    type_keys(&mut editor, "j");
    assert_eq!(cursor_line(&editor), 1);
    type_keys(&mut editor, "ret");
    assert!(shows_details(&mut editor));
    type_keys(&mut editor, "v ret");
    assert!(shows_details(&mut editor));
    type_keys(&mut editor, "esc");
    let log = editor.git_log_document();
    type_keys(&mut editor, "g p");
    assert_ne!(Some(editor.focused_view().document()), log);
    type_keys(&mut editor, "ret");
    assert!(!shows_details(&mut editor));
}

#[test]
fn a_user_log_key_replaces_or_unbinds_the_default() {
    let mut editor = keyed("[git-log]\nret = \"\"\nr = \"git_log_details\"\n");
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(3), true);
    editor.take_requests();
    type_keys(&mut editor, "ret");
    assert!(!shows_details(&mut editor));
    type_keys(&mut editor, "r");
    assert!(shows_details(&mut editor));
}

#[test]
fn the_palette_shows_log_keys_after_the_others() {
    let mut editor = keyed("[normal]\n\"space g z\" = \"git_log_details\"\n");
    run(&mut editor, "command_palette").unwrap_or_else(|err| panic!("{err}"));
    let keys = editor.picker().and_then(|picker| {
        picker
            .items()
            .iter()
            .find(|item| &*item.cells[0].text == "git_log_details")
            .map(|item| item.cells[1].text.to_string())
    });
    assert_eq!(keys.as_deref(), Some("space g z, ret (git log)"));
}

#[test]
fn the_log_draws_no_code_blocks() {
    let mut editor = on();
    let (load, graph) = opened(&mut editor);
    let mut commits = chain(3);
    for (n, commit) in commits.iter_mut().enumerate().skip(1) {
        commit.subject = format!("  indented {n}");
    }
    let mut feed = Feed::new(graph);
    assert!(feed.send(&mut editor, load, &commits, true));
    let text = log_text(&editor);
    assert!(
        text.lines()
            .nth(1)
            .is_some_and(|line| line.starts_with("  ")),
        "{text}"
    );
    let found = editor.code_blocks(editor.focused(), 0..3);
    assert!(found.blocks.is_empty() && found.cursor.is_none());
}

fn named(kind: RefKind, name: &str) -> Ref {
    Ref {
        kind,
        name: name.into(),
    }
}

/// A keyed editor showing `chain(3)` with `top` the newest row's refs,
/// and its load.
fn switch_log(top: Vec<Ref>) -> (Editor, u64) {
    let mut editor = keyed("");
    let (load, graph) = opened(&mut editor);
    let mut commits = chain(3);
    commits[0].refs = top;
    Feed::new(graph).send(&mut editor, load, &commits, true);
    editor.take_requests();
    (editor, load)
}

fn switch_requests(editor: &mut Editor) -> Vec<Request> {
    editor
        .take_requests()
        .into_iter()
        .filter(|request| {
            matches!(
                request,
                Request::GitSwitch { .. } | Request::GitSwitchRefs { .. }
            )
        })
        .collect()
}

fn switch(to: SwitchRef) -> Request {
    Request::GitSwitch {
        root: PathBuf::from("/r"),
        to,
        modified: Vec::new(),
    }
}

#[test]
fn switch_goes_to_the_one_ref_on_the_row() {
    let (mut editor, _) = switch_log(vec![
        named(RefKind::Head, "main"),
        named(RefKind::Local, "dev"),
        named(RefKind::Remote, "origin/HEAD"),
    ]);
    type_keys(&mut editor, "c");
    assert_eq!(
        switch_requests(&mut editor),
        [switch(SwitchRef::Ref {
            kind: RefKind::Local,
            name: "dev".into(),
        })]
    );
}

#[test]
fn several_refs_open_a_picker_of_them_alone_that_resumes_over_them() {
    let (mut editor, _) = switch_log(vec![
        named(RefKind::Local, "dev"),
        named(RefKind::Remote, "origin/dev"),
        named(RefKind::Tag, "v1"),
    ]);
    type_keys(&mut editor, "c");
    let kind = PickerKind::Refs {
        mode: RefsMode::Switch {
            root: PathBuf::from("/r"),
            commit: Some(id(3)),
        },
    };
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(kind)
    );
    assert_eq!(
        crate::picker::rows(&editor),
        ["branch  dev", "remote  origin/dev", "tag  v1"]
    );
    type_keys(&mut editor, "esc");
    run(&mut editor, "picker_resume").unwrap_or_else(|err| panic!("{err}"));
    let asked = switch_requests(&mut editor);
    let [Request::GitSwitchRefs { seq, .. }] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    let entry = |kind, name: &str, at: usize, current, date| RefEntry {
        kind,
        name: name.into(),
        target: id(at),
        current,
        track: None,
        date,
    };
    let refs = vec![
        entry(RefKind::Local, "main", 3, true, 9),
        entry(RefKind::Local, "dev", 3, false, 5),
        entry(RefKind::Local, "old", 1, false, 8),
        entry(RefKind::Tag, "v1", 3, false, 7),
    ];
    let root = PathBuf::from("/r");
    assert!(editor.git_switch_refs(*seq, BranchOutcome::Refs { root, refs }));
    assert_eq!(crate::picker::rows(&editor), ["tag  v1", "branch  dev"]);
    type_keys(&mut editor, "ret");
    assert_eq!(
        switch_requests(&mut editor),
        [switch(SwitchRef::Ref {
            kind: RefKind::Local,
            name: "dev".into(),
        })],
        "the resume keeps the row chosen before"
    );
}

#[test]
fn a_row_without_refs_asks_then_detaches_and_the_cursor_stays_on_it() {
    let (mut editor, load) = switch_log(vec![named(RefKind::Head, "main")]);
    type_keys(&mut editor, "j c");
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::GitDetach {
            root: PathBuf::from("/r"),
            id: id(2),
        })
    );
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::label),
        Some("detach HEAD at 0000000? (y/n)")
    );
    type_keys(&mut editor, "n");
    assert_eq!(editor.prompt(), None);
    assert_eq!(switch_requests(&mut editor), []);
    type_keys(&mut editor, "c y");
    assert_eq!(
        switch_requests(&mut editor),
        [switch(SwitchRef::Commit(id(2)))]
    );
    editor.refresh_git_log();
    editor.take_requests();
    let moved = RefsState {
        refs: Vec::new(),
        head: Some(id(2)),
    };
    assert!(editor.git_log_refs(load, RefsFor::Refresh, Ok(moved)));
    let reload = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitLogLoad {
                load,
                start: LogStart::Repo(_),
                graph,
                ..
            } => Some((load, graph)),
            _ => None,
        });
    let (load, graph) = reload.unwrap_or_else(|| panic!("no reload"));
    let mut commits = chain(3);
    commits[0].refs = vec![named(RefKind::Local, "main")];
    commits[1].refs = vec![named(RefKind::Head, "HEAD")];
    Feed::new(graph).send(&mut editor, load, &commits, true);
    assert_eq!(cursor_line(&editor), 1);
}

#[test]
fn the_current_branch_or_a_detached_head_alone_is_already_there() {
    let (mut editor, _) = switch_log(vec![named(RefKind::Head, "main")]);
    type_keys(&mut editor, "c");
    assert_eq!(editor.message(), Some("already on main"));
    let (mut editor, _) = switch_log(vec![named(RefKind::Head, "HEAD")]);
    type_keys(&mut editor, "c");
    assert_eq!(editor.message(), Some("already at 0000000"));
    assert_eq!(editor.prompt(), None);
    assert_eq!(switch_requests(&mut editor), []);
}

#[test]
fn switch_refuses_outside_the_log_and_with_modified_files() {
    let mut editor = keyed("");
    run(&mut editor, "git_log_switch").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.message(), Some("not in the git log"));
    editor.open_file(
        PathBuf::from("/r/a.txt"),
        FileText::new(Rope::from_str("text\n")),
        Place::Focused,
    );
    type_keys(&mut editor, "i x esc");
    let (load, graph) = opened(&mut editor);
    let mut commits = chain(3);
    commits[0].refs = vec![named(RefKind::Local, "dev")];
    Feed::new(graph).send(&mut editor, load, &commits, true);
    editor.take_requests();
    type_keys(&mut editor, "c");
    assert_eq!(editor.message(), Some("save or close modified files first"));
    assert_eq!(switch_requests(&mut editor), []);
}

#![allow(dead_code)]
mod common;

use std::path::PathBuf;
use std::time::Instant;

use common::{Case, png};
use insta::assert_snapshot;
use querion_core::Rope;
use querion_core::Selection;
use querion_editor::{
    Base, ChangedFile, Changes, Commit, CommitText, FileChange, FileSide, Invocation, LogBatch,
    LogRow, ObjectId, Ref, RefKind, RefsState, Repo, Request, SharedGraph, Side,
};

fn id(n: usize) -> ObjectId {
    ObjectId::parse(&format!("{n:040x}")).unwrap_or_else(|| panic!("{n}"))
}

fn commit(n: usize, parents: &[usize], refs: &[(RefKind, &str)]) -> Commit {
    Commit {
        id: id(n),
        parents: parents.iter().map(|&p| id(p)).collect(),
        refs: refs
            .iter()
            .map(|&(kind, name)| Ref {
                kind,
                name: name.into(),
            })
            .collect(),
        author: "Ann".into(),
        time: 0,
        subject: format!("c{n}"),
    }
}

/// A case showing the git log of `commits`, children first, the view
/// sized as the binary does.
fn log_case(commits: &[Commit]) -> Case {
    let mut case = Case::sized("", None, (640.0, 200.0));
    case.editor
        .run("git_log", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let (load, graph) = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitLogLoad { load, graph, .. } => Some((load, graph)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no load"));
    let rows = lay(&graph, commits);
    let batch = LogBatch {
        repo: Some(Repo {
            root: PathBuf::from("/r"),
            git_dir: PathBuf::from("/r/.git"),
            common_dir: PathBuf::from("/r/.git"),
        }),
        refs: Some(RefsState::default()),
        rows,
        done: true,
    };
    assert!(case.editor.git_log_batch(load, batch));
    case.resize();
    case.resize();
    case
}

fn lay(graph: &SharedGraph, commits: &[Commit]) -> Vec<LogRow> {
    let mut graph = graph.lock();
    let mut laid = graph.push(commits);
    laid.extend(graph.finish());
    laid.into_iter()
        .zip(commits.iter().cloned())
        .map(|(graph, commit)| LogRow { commit, graph })
        .collect()
}

fn on_line(case: &mut Case, line: usize) {
    let view = case.editor.focused();
    let pos = case.editor.focused_document().text().line_to_char(line);
    case.editor
        .set_selection(view, Selection::point(pos))
        .unwrap_or_else(|err| panic!("{err}"));
}

fn linear() -> Vec<Commit> {
    vec![
        commit(
            3,
            &[2],
            &[(RefKind::Head, "main"), (RefKind::Remote, "origin/main")],
        ),
        commit(2, &[1], &[(RefKind::Tag, "v1")]),
        commit(1, &[], &[(RefKind::Local, "old")]),
    ]
}

/// `5` merges `4` into `3`; both come from `2`.
fn fork_and_merge() -> Vec<Commit> {
    vec![
        commit(5, &[3, 4], &[(RefKind::Head, "main")]),
        commit(4, &[2], &[(RefKind::Local, "side")]),
        commit(3, &[2], &[]),
        commit(2, &[1], &[]),
        commit(1, &[], &[]),
    ]
}

/// The log of `linear()` with `src/a.rs` of commit 3 opened from
/// `git_log_files`, its changes against commit 2 diffed and shown.
#[test]
fn a_commit_file_opens_read_only_with_its_signs() {
    let case = log_case(&linear()).keys("d");
    let mut case = case;
    let seq = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitCommitFiles { seq, .. } => Some(seq),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no files asked"));
    let file = ChangedFile {
        change: FileChange::Modified,
        path: PathBuf::from("src/a.rs"),
        old: None,
        new: Some(FileSide { blob: Some(id(20)) }),
        before: Some(FileSide { blob: Some(id(10)) }),
        added: Some(2),
        deleted: Some(1),
    };
    assert!(case.editor.git_commit_files(seq, Ok(vec![file])));
    let mut case = case.keys("ret");
    let (seq, file) = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitCommitFile { seq, file } => Some((seq, file)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no file asked"));
    let base = Base {
        head: Some(Side {
            oid: id(10),
            text: Some(Rope::from_str("fn a() {}\nfn old() {}\nfn c() {}\n")),
        }),
        index: None,
    };
    let read = CommitText {
        text: Some(Rope::from_str(
            "fn a() {}\nfn new() {}\nfn c() {}\nfn added() {}\n",
        )),
        base: Some(base),
    };
    assert!(case.editor.git_commit_file(seq, &file, Ok(read)));
    let (document, version, generation, base, text) = case
        .editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitDiff {
                document,
                version,
                generation,
                base,
                text,
            } => Some((document, version, generation, base, text)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no diff asked"));
    let changes = Changes::compute(&base, &text, version);
    assert!(
        case.editor
            .set_git_changes(document, version, generation, changes)
    );
    case.resize();
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn a_linear_history_with_badges() {
    let mut case = log_case(&linear());
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_fork_and_a_merge_drawn_with_curves_and_a_ring() {
    let mut case = log_case(&fork_and_merge());
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn lines_off_the_ancestry_of_the_cursor_are_dimmed() {
    let mut case = log_case(&fork_and_merge());
    on_line(&mut case, 1);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn a_long_line_is_cut_with_arrows() {
    let mut commits = vec![
        commit(200, &[100], &[(RefKind::Head, "main")]),
        commit(199, &[1], &[(RefKind::Local, "far")]),
    ];
    for n in (2..=100).rev() {
        commits.push(commit(n, &[n - 1], &[]));
    }
    commits.push(commit(1, &[], &[]));
    let mut case = log_case(&commits);
    let doc = case
        .editor
        .git_log_document()
        .unwrap_or_else(|| panic!("no log"));
    let cut = case.editor.git_log_view(doc).and_then(|log| {
        (0..log.len()).find(|&n| log.graph_row(n).is_some_and(|row| !row.cuts.is_empty()))
    });
    assert!(cut.is_some(), "no cut");
    let at = cut.unwrap_or(0);
    on_line(&mut case, at);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn thirteen_branches_stay_within_twelve_lanes() {
    let mut commits = vec![commit(100, &[1], &[(RefKind::Head, "main")])];
    for n in 0..13 {
        commits.push(commit(50 + n, &[1], &[(RefKind::Local, &format!("b{n}"))]));
    }
    commits.push(commit(1, &[], &[]));
    let mut case = log_case(&commits);
    let doc = case
        .editor
        .git_log_document()
        .unwrap_or_else(|| panic!("no log"));
    let lanes = case.editor.git_log_view(doc).map(|log| log.lanes());
    assert!(lanes.is_some_and(|lanes| lanes <= 12), "{lanes:?}");
    assert_snapshot!(case.snapshot(true));
}

/// The graph gutter of the fork and merge, its shapes alone over the
/// background, at scale 2, against `tests/png/graph_2.png`.
#[test]
fn the_graph_gutter_at_scale_2_matches_its_reference() {
    let mut case = log_case(&fork_and_merge());
    on_line(&mut case, 1);
    let scene = case.scene(true);
    let shapes = scene
        .layers
        .iter()
        .flat_map(|layer| layer.shapes.iter().copied())
        .filter(|shape| !matches!(shape, querion_render::Shape::RoundBox { .. }))
        .collect();
    png::assert_shapes_match("graph_2", shapes, (40.0, 110.0), 2.0);
}

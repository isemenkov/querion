use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_core::Rope;
use glyph_core::diff;
use glyph_editor::{
    Base, Changes, Editor, Encoding, FileText, Hunk, IndexWrite, Mode, ObjectId, Place, Repo,
    Request, Side, stage_text, unstage_text,
};
use proptest::prelude::*;

use crate::common::{parse, run};
use crate::git_hunks::git_on;

const STAGE: &str = "exp_git_diff_stage_hunk";
const UNSTAGE: &str = "exp_git_diff_unstage_hunk";
const PATH: &str = "/r/a.rs";

fn oid(n: u8) -> ObjectId {
    let hex = format!("{n:040x}");
    ObjectId::parse(&hex).unwrap_or_else(|| panic!("{hex}"))
}

fn side(text: &str, n: u8) -> Side {
    Side {
        oid: oid(n),
        text: Some(Rope::from_str(text)),
    }
}

/// `head` and `index` as sides, the same blob when equal.
fn base(head: Option<&str>, index: Option<&str>) -> Base {
    let same = head.is_some() && head == index;
    Base {
        head: head.map(|text| side(text, 1)),
        index: index.map(|text| side(text, if same { 1 } else { 2 })),
    }
}

fn changes(base: &Base, text: &str) -> Changes {
    Changes::compute(base, &Rope::from_str(text), 0).unwrap_or_else(|| panic!("not diffable"))
}

/// The hunks of `changes` whose current lines start at `starts`.
fn at<'a>(changes: &'a Changes, starts: &[usize]) -> Vec<&'a Hunk> {
    changes
        .hunks
        .iter()
        .filter(|hunk| starts.contains(&hunk.current.start))
        .collect()
}

fn staged(
    head: Option<&str>,
    index: Option<&str>,
    text: &str,
    starts: &[usize],
) -> Option<(String, usize)> {
    let base = base(head, index);
    let changes = changes(&base, text);
    stage_text(
        &base,
        &changes,
        &Rope::from_str(text),
        &at(&changes, starts),
    )
    .map(|(text, count)| (text.to_string(), count))
}

fn unstaged(
    head: Option<&str>,
    index: Option<&str>,
    text: &str,
    starts: &[usize],
) -> Option<(String, usize)> {
    let base = base(head, index);
    let changes = changes(&base, text);
    unstage_text(&base, &changes, &at(&changes, starts))
        .map(|(text, count)| (text.to_string(), count))
}

fn own(text: &str, count: usize) -> (String, usize) {
    (text.to_owned(), count)
}

const HEAD: &str = "a\nb\nc\nd\ne\nf\ng\n";
const TEXT: &str = "a\nB\nc\nd\nf\ng\nx\n";

#[test]
fn staging_takes_the_hunks_lines_into_the_index() {
    let head = Some(HEAD);
    assert_eq!(
        staged(head, head, TEXT, &[1]),
        Some(own("a\nB\nc\nd\ne\nf\ng\n", 1))
    );
    assert_eq!(
        staged(head, head, TEXT, &[1, 6]),
        Some(own("a\nB\nc\nd\ne\nf\ng\nx\n", 2))
    );
    assert_eq!(
        staged(head, head, TEXT, &[4]),
        Some(own("a\nb\nc\nd\nf\ng\n", 1))
    );
    assert_eq!(staged(head, head, TEXT, &[1, 4, 6]), Some(own(TEXT, 3)));
}

#[test]
fn staging_a_partly_staged_hunk_takes_only_its_unstaged_lines() {
    let index = "a\nB\nc\nd\ne\nf\ng\n";
    assert_eq!(staged(Some(HEAD), Some(index), TEXT, &[1]), None);
    assert_eq!(
        staged(Some("a\nb\nc\n"), Some("a\nB\nc\n"), "a\nB2\nc\n", &[1]),
        Some(own("a\nB2\nc\n", 1))
    );
    assert_eq!(
        staged(Some(HEAD), Some(index), TEXT, &[1, 4]),
        Some(own("a\nB\nc\nd\nf\ng\n", 1))
    );
}

#[test]
fn an_added_file_and_a_missing_index_entry_stage_too() {
    assert_eq!(
        staged(None, Some(""), "x\ny\n", &[0]),
        Some(own("x\ny\n", 1))
    );
    assert_eq!(
        staged(None, Some("x\n"), "x\ny\n", &[0]),
        Some(own("x\ny\n", 1))
    );
    assert_eq!(
        staged(Some(HEAD), None, TEXT, &[1]),
        Some(own("a\nB\nc\nd\ne\nf\ng\n", 1))
    );
}

#[test]
fn a_missing_final_break_is_kept_where_it_belongs() {
    assert_eq!(
        staged(Some("a\nb"), Some("a\nb"), "a\nb\nc\n", &[1]),
        Some(own("a\nb\nc\n", 1))
    );
    assert_eq!(
        staged(Some("a\nb\n"), Some("a\nb\n"), "a\nB", &[1]),
        Some(own("a\nB", 1))
    );
}

#[test]
fn unstaging_puts_the_head_lines_back() {
    let index = "a\nB\nc\nd\nf\ng\n";
    assert_eq!(
        unstaged(Some(HEAD), Some(index), TEXT, &[1]),
        Some(own("a\nb\nc\nd\nf\ng\n", 1))
    );
    assert_eq!(
        unstaged(Some(HEAD), Some(index), TEXT, &[1, 4]),
        Some(own(HEAD, 2))
    );
    assert_eq!(unstaged(Some(HEAD), Some(index), TEXT, &[6]), None);
    assert_eq!(unstaged(Some(HEAD), Some(HEAD), TEXT, &[1, 4, 6]), None);
    assert_eq!(
        unstaged(Some("a\nb\nc\n"), Some("a\nB\nc\n"), "a\nB2\nc\n", &[1]),
        Some(own("a\nb\nc\n", 1))
    );
}

#[test]
fn unstaging_a_new_file_empties_its_index_text() {
    assert_eq!(
        unstaged(None, Some("x\ny\n"), "x\ny\nz\n", &[0]),
        Some(own("", 1))
    );
    assert_eq!(unstaged(Some(HEAD), None, TEXT, &[1]), None);
}

/// Staging and unstaging every hunk of `text` against `head` with the
/// `chosen` hunks staged.
fn round_trip(head: &str, text: &str, chosen: &[bool]) -> (String, String) {
    let index = partly(head, text, chosen);
    let base = base(Some(head), Some(&index));
    let changes = changes(&base, text);
    let all: Vec<&Hunk> = changes.hunks.iter().collect();
    let stage = stage_text(&base, &changes, &Rope::from_str(text), &all);
    let unstage = unstage_text(&base, &changes, &all);
    (
        stage.map_or_else(|| index.clone(), |(text, _)| text.to_string()),
        unstage.map_or(index, |(text, _)| text.to_string()),
    )
}

#[test]
fn an_edit_the_diffs_align_differently_still_stages_and_unstages() {
    let cases: [(&str, &str, &[bool]); 3] = [
        ("b\na\na\nc\n", "a\nc\nc\n", &[false, true]),
        (
            "\nd\nb\nb\nc\nc\na\nb\nb\na\n",
            "d\na\nb\nc\na\nc\nb\nc\nc\n",
            &[true, false, false],
        ),
        ("a\na\nb\na\nc\n", "b\na\nb\nb\na\n", &[false, false, true]),
    ];
    for (head, text, chosen) in cases {
        assert_eq!(
            round_trip(head, text, chosen),
            (text.to_owned(), head.to_owned()),
            "{head:?} -> {text:?}"
        );
    }
}

/// `base` with the lines of the chosen `hunks` of `diff::lines(base,
/// text)` as `text` has them.
fn partly(base: &str, text: &str, chosen: &[bool]) -> String {
    let (base, text) = (Rope::from_str(base), Rope::from_str(text));
    let lines = |rope: &Rope, range: std::ops::Range<usize>| {
        rope.slice(rope.line_to_char(range.start)..rope.line_to_char(range.end))
            .to_string()
    };
    let mut out = String::new();
    let mut at = 0;
    for (hunk, &take) in diff::lines(&base, &text).iter().zip(chosen.iter().cycle()) {
        if take {
            out.push_str(&lines(&base, at..hunk.base.start));
            out.push_str(&lines(&text, hunk.current.clone()));
            at = hunk.base.end;
        }
    }
    out.push_str(&lines(&base, at..base.len_lines()));
    out
}

fn file() -> impl Strategy<Value = String> {
    proptest::collection::vec(prop_oneof!["a", "b", "c", "d", ""], 0..12).prop_map(|lines| {
        lines
            .iter()
            .flat_map(|line| [line.as_str(), "\n"])
            .collect()
    })
}

proptest! {
    #[test]
    fn staging_every_hunk_stages_the_text_and_unstaging_every_hunk_gives_head(
        head in file(),
        text in file(),
        chosen in proptest::collection::vec(any::<bool>(), 1..6),
    ) {
        let index = partly(&head, &text, &chosen);
        let base = base(Some(&head), Some(&index));
        let changes = changes(&base, &text);
        let all: Vec<&Hunk> = changes.hunks.iter().collect();
        let rope = Rope::from_str(&text);
        let stage = stage_text(&base, &changes, &rope, &all).map(|(text, _)| text.to_string());
        prop_assert_eq!(stage.unwrap_or_else(|| index.clone()), text.clone());
        let unstage = unstage_text(&base, &changes, &all).map(|(text, _)| text.to_string());
        prop_assert_eq!(unstage.unwrap_or_else(|| index.clone()), head.clone());
    }
}

/// `marked` as the file at `PATH`, its base `base`, diffed.
fn stage_editor(base: &Base, marked: &str, encoding: Encoding) -> Editor {
    let (text, selection) = parse(marked);
    let mut editor = git_on();
    let mut file = FileText::new(Rope::from_str(&text));
    file.encoding = encoding;
    let doc = editor.open_file(PathBuf::from(PATH), file, Place::Focused);
    let view = editor.focused();
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(Mode::Normal);
    let repo = Repo {
        root: PathBuf::from("/r"),
        git_dir: PathBuf::from("/r/.git"),
        common_dir: PathBuf::from("/r/.git"),
    };
    assert!(editor.set_git_repo(doc, Path::new(PATH), Some(repo)));
    assert!(editor.set_git_base(doc, 1, Some(base.clone())));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    let (version, generation) = (document.version(), document.git_base_generation());
    let changes = Changes::compute(base, document.text(), version);
    assert!(editor.set_git_changes(doc, version, generation, changes));
    editor.take_requests();
    editor
}

/// The index writes asked for.
fn writes(editor: &mut Editor) -> Vec<(IndexWrite, bool, usize)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitWriteIndex {
                path,
                write,
                unstage,
                count,
                ..
            } => {
                assert_eq!(path, Path::new(PATH));
                Some((write, unstage, count))
            }
            _ => None,
        })
        .collect()
}

fn blob(text: &str) -> IndexWrite {
    IndexWrite::Blob(text.as_bytes().to_vec())
}

#[test]
fn the_commands_ask_for_the_index_write_of_the_hunks_touched() {
    let head = base(Some(HEAD), Some(HEAD));
    let mut editor = stage_editor(&head, "a\n#[B|]#\nc\nd\nf\ng\nx\n", Encoding::Utf8);
    run(&mut editor, STAGE, 1, Instant::now());
    assert_eq!(
        writes(&mut editor),
        [(blob("a\nB\nc\nd\ne\nf\ng\n"), false, 1)]
    );
    assert_eq!(editor.message(), None);
    let mut all = stage_editor(&head, "#[a\nB\nc\nd\nf\ng\nx\n|]#", Encoding::Utf8);
    run(&mut all, STAGE, 1, Instant::now());
    assert_eq!(writes(&mut all), [(blob(TEXT), false, 3)]);
    let index = base(Some(HEAD), Some("a\nB\nc\nd\ne\nf\ng\n"));
    let mut unstage = stage_editor(&index, "a\n#[B|]#\nc\nd\nf\ng\nx\n", Encoding::Utf8);
    run(&mut unstage, UNSTAGE, 1, Instant::now());
    assert_eq!(writes(&mut unstage), [(blob(HEAD), true, 1)]);
}

#[test]
fn a_bom_file_is_written_with_its_bom_and_crlf_stays() {
    let head = base(Some("a\r\nb\r\n"), Some("a\r\nb\r\n"));
    let mut editor = stage_editor(&head, "a\r\n#[B|]#\r\n", Encoding::Utf8Bom);
    run(&mut editor, STAGE, 1, Instant::now());
    assert_eq!(
        writes(&mut editor),
        [(blob("\u{feff}a\r\nB\r\n"), false, 1)]
    );
}

#[test]
fn unstaging_a_new_file_entirely_removes_its_entry() {
    let new = base(None, Some("x\n"));
    let mut editor = stage_editor(&new, "#[x|]#\ny\n", Encoding::Utf8);
    run(&mut editor, UNSTAGE, 1, Instant::now());
    assert_eq!(writes(&mut editor), [(IndexWrite::Remove, true, 1)]);
}

#[test]
fn nothing_to_do_says_so_and_asks_nothing() {
    let head = base(Some(HEAD), Some(HEAD));
    let cases = [
        (&head, "a\nB\n#[c|]#\nd\nf\ng\nx\n", STAGE, "no change here"),
        (
            &head,
            "a\n#[B|]#\nc\nd\nf\ng\nx\n",
            UNSTAGE,
            "nothing to unstage",
        ),
    ];
    for (base, marked, command, said) in cases {
        let mut editor = stage_editor(base, marked, Encoding::Utf8);
        run(&mut editor, command, 1, Instant::now());
        assert_eq!(writes(&mut editor), [], "{command} {marked:?}");
        assert_eq!(editor.message(), Some(said), "{command} {marked:?}");
    }
    let staged = base(Some(HEAD), Some(TEXT));
    let mut editor = stage_editor(&staged, "a\n#[B|]#\nc\nd\nf\ng\nx\n", Encoding::Utf8);
    run(&mut editor, STAGE, 1, Instant::now());
    assert_eq!(writes(&mut editor), []);
    assert_eq!(editor.message(), Some("nothing to stage"));
    let mut binary = Base {
        head: Some(side(HEAD, 1)),
        index: Some(side(HEAD, 2)),
    };
    if let Some(index) = binary.index.as_mut() {
        index.text = None;
    }
    let mut editor = stage_editor(&binary, "a\n#[B|]#\nc\nd\nf\ng\nx\n", Encoding::Utf8);
    run(&mut editor, STAGE, 1, Instant::now());
    assert_eq!(writes(&mut editor), []);
    assert_eq!(
        editor.message(),
        Some("cannot stage: the staged file is not text")
    );
}

#[test]
fn without_changes_the_commands_say_not_a_git_file() {
    let mut editor = git_on();
    for command in [STAGE, UNSTAGE] {
        run(&mut editor, command, 1, Instant::now());
        assert_eq!(editor.message(), Some("not a git file"));
    }
    assert_eq!(writes(&mut editor), []);
}

//! The jobs of a commit's files: the files it changed against its first
//! parent, and the text of one of them in the commit and in the parent,
//! read by the rules of opening a file.

use std::path::Path;

use querion_core::Rope;
use querion_editor::{
    Base, CommitFile, CommitText, ObjectId, PREVIEW_BYTES, PreviewFile, Side, WHOLE_FILE_LIMIT,
};
use querion_git::{CHECK_ARGS, ChangedFile, Check, FileChange};

use crate::git::{GitError, MAX_ANSWER, Runner, message};

/// A blob as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Blob {
    Text(Rope),
    /// Binary, not UTF-8, a Git LFS pointer or not a blob.
    NotText,
    /// Past the limit it was read with.
    TooLarge,
}

impl Blob {
    fn text(self) -> Option<Rope> {
        match self {
            Self::Text(text) => Some(text),
            Self::NotText | Self::TooLarge => None,
        }
    }
}

/// The files commit `id` of the repository at `root` changed against
/// `parent`, or a root commit against the empty tree.
pub(crate) fn read_commit_files(
    runner: &Runner,
    root: &Path,
    id: &ObjectId,
    parent: Option<&ObjectId>,
) -> Result<Vec<ChangedFile>, String> {
    let args = querion_git::commit_files_args(id, parent);
    let out = runner
        .run(root, &args, None, MAX_ANSWER)
        .map_err(|err| format!("git diff-tree failed: {}", message(&err.into())))?;
    if out.len() > MAX_ANSWER {
        return Err("too many changed files to list".to_owned());
    }
    querion_git::parse_commit_files(&out)
        .ok_or_else(|| "git diff-tree gave unreadable output".to_owned())
}

/// Each of `blobs` (its object and the path its filters are chosen by,
/// relative to `root`) as a checkout would write it, by the text rules
/// of opening a file; one past `limit` bytes, stored or filtered, is not
/// read. One batch-check, then one filtered read per blob.
///
/// # Errors
///
/// `git` missing or failing.
pub(crate) fn read_blobs(
    runner: &Runner,
    root: &Path,
    blobs: &[(&ObjectId, &Path)],
    limit: usize,
) -> Result<Vec<Blob>, GitError> {
    if blobs.is_empty() {
        return Ok(Vec::new());
    }
    let input: Vec<u8> = blobs
        .iter()
        .flat_map(|(oid, _)| querion_git::oid_line(oid))
        .collect();
    let out = runner.run(root, CHECK_ARGS, Some(input), MAX_ANSWER)?;
    let checks = querion_git::parse_check(&out, blobs.len())
        .ok_or_else(|| GitError::Failed("git cat-file gave unreadable output".to_owned()))?;
    blobs
        .iter()
        .zip(checks)
        .map(|(&(_, path), check)| {
            let Check::Blob { oid, size } = check else {
                return Ok(Blob::NotText);
            };
            if size > limit as u64 {
                return Ok(Blob::TooLarge);
            }
            let bytes = runner.run(root, &querion_git::read_args(&oid, path), None, limit)?;
            if bytes.len() > limit {
                return Ok(Blob::TooLarge);
            }
            Ok(querion_git::text(&bytes)
                .map_or(Blob::NotText, |text| Blob::Text(Rope::from_str(text))))
        })
        .collect()
}

/// The text of the version of `file` that opens and the parent's
/// version it is compared with.
pub(crate) fn read_commit_file(runner: &Runner, file: &CommitFile) -> Result<CommitText, String> {
    let Some(shown) = file.shown_blob() else {
        return Ok(CommitText {
            text: None,
            base: None,
        });
    };
    let changed = file.file.change != FileChange::Deleted;
    let before = file
        .file
        .before
        .as_ref()
        .filter(|_| changed)
        .and_then(|side| side.blob.as_ref());
    let mut blobs = vec![(shown, file.shown_path())];
    blobs.extend(before.map(|oid| (oid, file.file.before_path())));
    let mut read = read_blobs(runner, &file.root, &blobs, WHOLE_FILE_LIMIT)
        .map_err(|err| {
            format!(
                "cannot read {}: {}",
                file.shown_path().display(),
                message(&err)
            )
        })?
        .into_iter();
    let text = read.next().and_then(Blob::text);
    let base = match (changed, file.file.before.as_ref(), before) {
        (true, None, _) => Some(Base::default()),
        (true, Some(_), Some(oid)) => Some(Base {
            head: Some(Side {
                oid: oid.clone(),
                text: read.next().and_then(Blob::text),
            }),
            index: None,
        }),
        (false, _, _) | (true, Some(_), None) => None,
    };
    Ok(CommitText { text, base })
}

/// The preview of `path` (relative to `root`) as `blob` holds it.
pub(crate) fn preview(
    runner: &Runner,
    root: &Path,
    path: &Path,
    blob: Option<&ObjectId>,
) -> PreviewFile {
    let Some(blob) = blob else {
        return PreviewFile::Message("not text".to_owned());
    };
    match read_blobs(runner, root, &[(blob, path)], PREVIEW_BYTES) {
        Ok(read) => match read.into_iter().next() {
            Some(Blob::Text(text)) => PreviewFile::Text { text, syntax: None },
            Some(Blob::TooLarge) => PreviewFile::Message("file too large to preview".to_owned()),
            Some(Blob::NotText) | None => PreviewFile::Message("not text".to_owned()),
        },
        Err(err) => PreviewFile::Message(format!("cannot read the file: {}", message(&err))),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::git::tests::{git, repo_dir, runner, write};

    fn head(root: &Path, rev: &str) -> ObjectId {
        let hex = git(root, &["rev-parse", rev]);
        ObjectId::parse(hex.trim()).unwrap_or_else(|| panic!("{hex}"))
    }

    fn listed(root: &Path, rev: &str, parent: Option<&str>) -> Vec<ChangedFile> {
        let parent = parent.map(|parent| head(root, parent));
        read_commit_files(&runner(), root, &head(root, rev), parent.as_ref())
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn changes(files: &[ChangedFile]) -> Vec<(char, String)> {
        files
            .iter()
            .map(|file| {
                let path = match &file.old {
                    Some(old) => format!("{} -> {}", old.display(), file.path.display()),
                    None => file.path.display().to_string(),
                };
                (file.change.letter(), path)
            })
            .collect()
    }

    fn opened(root: &Path, rev: &str, parent: Option<&str>, path: &str) -> CommitText {
        let files = listed(root, rev, parent);
        let file = files
            .into_iter()
            .find(|file| file.path == Path::new(path))
            .unwrap_or_else(|| panic!("{path} not changed"));
        let file = CommitFile {
            root: root.to_path_buf(),
            id: head(root, rev),
            parent: parent.map(|parent| head(root, parent)),
            file,
        };
        read_commit_file(&runner(), &file).unwrap_or_else(|err| panic!("{err}"))
    }

    fn text(rope: Option<&Rope>) -> Option<String> {
        rope.map(ToString::to_string)
    }

    fn head_text(read: &CommitText) -> Option<String> {
        text(read.base.as_ref().and_then(Base::head_text))
    }

    #[test]
    fn a_commit_lists_its_changes_and_opens_against_its_parent() {
        let (_dir, root) = repo_dir("commit-files");
        write(&root.join("b.txt"), &"line\n".repeat(20));
        write(&root.join("gone.txt"), "old\n");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "second"]);
        write(&root.join("a.txt"), "one\nTWO\n");
        fs::create_dir_all(root.join("d")).unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["mv", "b.txt", "d/c.txt"]);
        git(&root, &["rm", "-q", "gone.txt"]);
        write(&root.join("new.txt"), "n\n");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "third"]);
        let files = listed(&root, "HEAD", Some("HEAD~1"));
        assert_eq!(
            changes(&files),
            [
                ('M', "a.txt".to_owned()),
                ('R', "b.txt -> d/c.txt".to_owned()),
                ('D', "gone.txt".to_owned()),
                ('A', "new.txt".to_owned()),
            ]
        );
        assert_eq!((files[0].added, files[0].deleted), (Some(1), Some(1)));
        let modified = opened(&root, "HEAD", Some("HEAD~1"), "a.txt");
        assert_eq!(text(modified.text.as_ref()).as_deref(), Some("one\nTWO\n"));
        assert_eq!(head_text(&modified).as_deref(), Some("one\ntwo\n"));
        let added = opened(&root, "HEAD", Some("HEAD~1"), "new.txt");
        assert_eq!(added.base, Some(Base::default()));
        let deleted = opened(&root, "HEAD", Some("HEAD~1"), "gone.txt");
        assert_eq!(text(deleted.text.as_ref()).as_deref(), Some("old\n"));
        assert_eq!(deleted.base, None);
        let renamed = opened(&root, "HEAD", Some("HEAD~1"), "d/c.txt");
        assert_eq!(head_text(&renamed), Some("line\n".repeat(20)));
    }

    #[test]
    fn a_root_commit_adds_every_file_and_a_merge_lists_its_first_parents_changes() {
        let (_dir, root) = repo_dir("commit-files-merge");
        assert_eq!(
            changes(&listed(&root, "HEAD", None)),
            [('A', "a.txt".to_owned())]
        );
        git(&root, &["checkout", "-qb", "side"]);
        write(&root.join("side.txt"), "s\n");
        git(&root, &["add", "side.txt"]);
        git(&root, &["commit", "-qm", "side"]);
        git(&root, &["checkout", "-q", "main"]);
        write(&root.join("main.txt"), "m\n");
        git(&root, &["add", "main.txt"]);
        git(&root, &["commit", "-qm", "main"]);
        git(&root, &["merge", "-q", "--no-edit", "side"]);
        assert_eq!(
            changes(&listed(&root, "HEAD", Some("HEAD^1"))),
            [('A', "side.txt".to_owned())]
        );
        assert_eq!(listed(&root, "HEAD", Some("HEAD")), []);
    }

    #[test]
    fn a_binary_file_is_not_text_and_filters_apply() {
        let (_dir, root) = repo_dir("commit-files-filters");
        fs::write(root.join("img.bin"), b"a\0b").unwrap_or_else(|err| panic!("{err}"));
        write(&root.join(".gitattributes"), "*.txt text eol=crlf\n");
        write(&root.join("a.txt"), "one\ntwo\nthree\n");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "second"]);
        let binary = opened(&root, "HEAD", Some("HEAD~1"), "img.bin");
        assert_eq!(binary.text, None);
        let crlf = opened(&root, "HEAD", Some("HEAD~1"), "a.txt");
        assert_eq!(
            text(crlf.text.as_ref()).as_deref(),
            Some("one\r\ntwo\r\nthree\r\n")
        );
        assert_eq!(head_text(&crlf).as_deref(), Some("one\r\ntwo\r\n"));
        let blob = head(&root, "HEAD:a.txt");
        let shown = preview(&runner(), &root, Path::new("a.txt"), Some(&blob));
        assert!(matches!(
            shown,
            PreviewFile::Text { text, .. } if text == "one\r\ntwo\r\nthree\r\n"
        ));
        let blob = head(&root, "HEAD:img.bin");
        let shown = preview(&runner(), &root, &PathBuf::from("img.bin"), Some(&blob));
        assert!(matches!(shown, PreviewFile::Message(message) if message == "not text"));
    }
}

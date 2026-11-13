//! The explorer's directory listings: one directory's entries read on a
//! worker, sorted and handed over in chunks.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use glyph_editor::explorer::sort_entries;
use glyph_editor::{DirEntry, EntryKind, PickerId, PreviewFile};
use ignore::WalkBuilder;
use log::debug;

/// Entries handed to the editor at once.
pub(crate) const CHUNK: usize = 512;
/// Entries a directory's preview shows at most.
pub(crate) const PREVIEW_ENTRIES: usize = 1000;

/// One listing the explorer asked for.
#[derive(Debug, Clone)]
pub(crate) struct ListDir {
    pub(crate) explorer: PickerId,
    pub(crate) generation: u64,
    pub(crate) dir: PathBuf,
    pub(crate) hidden: bool,
    /// Whether git's global excludes file applies; off in tests, which
    /// must not see the host's.
    pub(crate) global: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DirListed {
    /// `done` on the last chunk.
    Chunk {
        explorer: PickerId,
        generation: u64,
        entries: Vec<DirEntry>,
        done: bool,
    },
    Failed {
        explorer: PickerId,
        generation: u64,
        message: String,
    },
}

impl ListDir {
    pub(crate) const fn new(
        explorer: PickerId,
        generation: u64,
        dir: PathBuf,
        hidden: bool,
    ) -> Self {
        Self {
            explorer,
            generation,
            dir,
            hidden,
            global: true,
        }
    }

    /// Lists the directory and hands every chunk but the last to
    /// `deliver`; the last is returned.
    pub(crate) fn run(&self, mut deliver: impl FnMut(DirListed)) -> DirListed {
        let mut entries = match entries(&self.dir, self.hidden, self.global) {
            Ok(entries) => entries,
            Err(err) => return self.failed(err.to_string()),
        };
        while entries.len() > CHUNK {
            let rest = entries.split_off(CHUNK);
            deliver(self.chunk(std::mem::replace(&mut entries, rest), false));
        }
        self.chunk(entries, true)
    }

    const fn chunk(&self, entries: Vec<DirEntry>, done: bool) -> DirListed {
        DirListed::Chunk {
            explorer: self.explorer,
            generation: self.generation,
            entries,
            done,
        }
    }

    pub(crate) const fn failed(&self, message: String) -> DirListed {
        DirListed::Failed {
            explorer: self.explorer,
            generation: self.generation,
            message,
        }
    }
}

/// The entries of `dir`, directories first, each group in natural name
/// order. Unless `hidden`, entries `.gitignore`, `.ignore`, git's exclude
/// files and the ignore files of parent directories leave out and
/// dot-files are not listed, as in the file picker. A symlink is the kind
/// it points to, `Other` when dangling, with its target as it reads.
/// Names that are not UTF-8 are skipped.
pub(crate) fn entries(dir: &Path, hidden: bool, global: bool) -> io::Result<Vec<DirEntry>> {
    fs::read_dir(dir)?;
    let walker = WalkBuilder::new(dir)
        .standard_filters(!hidden)
        .git_global(global && !hidden)
        .follow_links(false)
        .max_depth(Some(1))
        .build();
    let mut entries = Vec::new();
    for entry in walker {
        let entry = match entry {
            Ok(entry) if entry.depth() == 1 => entry,
            Ok(_) => continue,
            Err(err) => {
                debug!("explorer: {err}");
                continue;
            }
        };
        let Some(name) = entry.file_name().to_str() else {
            debug!("explorer: skipping {}", entry.path().display());
            continue;
        };
        let link = entry.path_is_symlink();
        let kind = if link {
            fs::metadata(entry.path()).ok().map(|meta| meta.file_type())
        } else {
            entry.file_type()
        };
        let kind = match kind {
            Some(kind) if kind.is_dir() => EntryKind::Dir,
            Some(kind) if kind.is_file() => EntryKind::File,
            _ => EntryKind::Other,
        };
        let link = link
            .then(|| fs::read_link(entry.path()).ok())
            .flatten()
            .map(|target| target.display().to_string());
        entries.push(DirEntry {
            name: name.to_owned(),
            kind,
            link,
        });
    }
    sort_entries(&mut entries);
    Ok(entries)
}

/// A directory's entries as its preview shows them, one per line,
/// directories with `/` after the name, at most `PREVIEW_ENTRIES`.
pub(crate) fn listing(dir: &Path, hidden: bool) -> PreviewFile {
    let entries = match entries(dir, hidden, true) {
        Ok(entries) => entries,
        Err(err) => {
            return PreviewFile::Message(format!("cannot read the directory: {err}"));
        }
    };
    let mut text = String::new();
    for entry in entries.iter().take(PREVIEW_ENTRIES) {
        let slash = if entry.kind == EntryKind::Dir {
            "/"
        } else {
            ""
        };
        let _ = writeln!(text, "{}{slash}", entry.name);
    }
    if let Some(more) = entries
        .len()
        .checked_sub(PREVIEW_ENTRIES)
        .filter(|&n| n > 0)
    {
        let _ = writeln!(text, "… {more} more");
    }
    PreviewFile::Listing(text)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Instant;

    use glyph_config::Experiments;
    use glyph_editor::{Editor, Invocation, Request};

    use super::*;
    use crate::test_dir::TestDir;

    /// The listing of `dir` an explorer opened on it asks for.
    fn job(dir: &Path, generation: u64) -> ListDir {
        let mut editor = Editor::with_builtin_commands();
        let mut experiments = Experiments::default();
        assert!(experiments.set("explorer", true));
        editor.set_experiments(experiments);
        editor.set_directories(dir.to_path_buf(), dir.to_path_buf());
        editor
            .run("exp_explorer_root", Invocation::new(Instant::now()))
            .unwrap_or_else(|err| panic!("{err}"));
        let explorer = editor
            .take_requests()
            .into_iter()
            .find_map(|request| match request {
                Request::ListDir { explorer, .. } => Some(explorer),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no ListDir"));
        ListDir {
            global: false,
            ..ListDir::new(explorer, generation, dir.to_path_buf(), false)
        }
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|err| panic!("{err}"));
        }
        fs::write(path, text).unwrap_or_else(|err| panic!("{err}"));
    }

    fn tree() -> TestDir {
        let dir = TestDir::new("list-dir");
        let root = dir.path();
        fs::create_dir(root.join(".git")).unwrap_or_else(|err| panic!("{err}"));
        write(root, ".gitignore", "*.log\ntarget/\n");
        write(root, "b10.rs", "");
        write(root, "b2.rs", "");
        write(root, "x.log", "");
        write(root, "target/out", "");
        write(root, ".hidden", "");
        write(root, "src/z.rs", "");
        write(root, "Docs/a.md", "");
        symlink(root.join("src"), root.join("linked")).unwrap_or_else(|err| panic!("{err}"));
        symlink(root.join("b2.rs"), root.join("c.rs")).unwrap_or_else(|err| panic!("{err}"));
        symlink(root.join("gone"), root.join("dangling")).unwrap_or_else(|err| panic!("{err}"));
        dir
    }

    fn names(entries: &[DirEntry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.name.as_str()).collect()
    }

    #[test]
    fn lists_one_directory_as_the_file_picker_filters() {
        let dir = tree();
        let entries = entries(dir.path(), false, false).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            names(&entries),
            [
                "Docs", "linked", "src", "b2.rs", "b10.rs", "c.rs", "dangling"
            ]
        );
        let linked = &entries[1];
        assert_eq!(linked.kind, EntryKind::Dir);
        assert_eq!(
            linked.link.as_deref(),
            Some(dir.path().join("src").to_str().unwrap_or_default())
        );
        assert_eq!(entries[5].kind, EntryKind::File);
        assert!(entries[5].link.is_some());
        assert_eq!(entries[6].kind, EntryKind::Other);
        assert!(entries[6].link.is_some());
        assert_eq!(entries[3].link, None);
    }

    #[test]
    fn hidden_lists_every_entry() {
        let dir = tree();
        let entries = entries(dir.path(), true, false).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            names(&entries),
            [
                ".git",
                "Docs",
                "linked",
                "src",
                "target",
                ".gitignore",
                ".hidden",
                "b2.rs",
                "b10.rs",
                "c.rs",
                "dangling",
                "x.log"
            ]
        );
    }

    #[test]
    fn an_unreadable_directory_fails() {
        let dir = TestDir::new("list-dir-unreadable");
        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap_or_else(|err| panic!("{err}"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))
            .unwrap_or_else(|err| panic!("{err}"));
        let readable = fs::read_dir(&locked).is_ok();
        let last = job(&locked, 3).run(|_| panic!("no chunk"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
        if !readable {
            assert!(matches!(last, DirListed::Failed { generation: 3, .. }));
        }
        let gone = job(&dir.path().join("gone"), 4).run(|_| {});
        assert!(matches!(gone, DirListed::Failed { generation: 4, .. }));
    }

    #[test]
    fn many_entries_come_in_chunks() {
        let dir = TestDir::new("list-dir-chunks");
        for n in 0..CHUNK * 2 + 7 {
            write(dir.path(), &format!("f{n}"), "");
        }
        let job = job(dir.path(), 1);
        let mut sizes = Vec::new();
        let mut all = Vec::new();
        let last = job.run(|chunk| {
            let DirListed::Chunk { entries, done, .. } = chunk else {
                panic!("{chunk:?}");
            };
            assert!(!done);
            sizes.push(entries.len());
            all.extend(entries);
        });
        let DirListed::Chunk { entries, done, .. } = last else {
            panic!("{last:?}");
        };
        assert!(done);
        sizes.push(entries.len());
        all.extend(entries);
        assert_eq!(sizes, [CHUNK, CHUNK, 7]);
        assert_eq!(all.first().map(|entry| entry.name.as_str()), Some("f0"));
        assert_eq!(all.get(10).map(|entry| entry.name.as_str()), Some("f10"));
    }

    #[test]
    fn previews_list_names_with_slashes_on_directories() {
        let dir = TestDir::new("list-dir-preview");
        write(dir.path(), "a/x", "");
        write(dir.path(), "b", "");
        match listing(dir.path(), false) {
            PreviewFile::Listing(text) => assert_eq!(text, "a/\nb\n"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            listing(&dir.path().join("gone"), false),
            PreviewFile::Message(_)
        ));
        for n in 0..PREVIEW_ENTRIES + 2 {
            write(dir.path(), &format!("many/f{n}"), "");
        }
        let PreviewFile::Listing(text) = listing(&dir.path().join("many"), false) else {
            panic!("no listing");
        };
        assert_eq!(text.lines().count(), PREVIEW_ENTRIES + 1);
        assert!(text.ends_with("… 2 more\n"));
    }
}

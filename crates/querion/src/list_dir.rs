//! The entries of a directory the database file prompt completes from.

use std::fs;
use std::path::Path;

use querion_editor::dir_entry::sort_entries;
use querion_editor::{DirEntry, EntryKind};

/// Entries a listing holds at most.
const PATH_ENTRIES: usize = 10_000;

/// The entries of `dir` the database file prompt completes from: every
/// one, hidden and ignored ones too, a symlink the kind it points to, directories first
/// in natural name order, at most `PATH_ENTRIES`. None when the directory
/// cannot be read: a mistyped path is no error. Names that are not UTF-8
/// are skipped.
pub(crate) fn path_entries(dir: &Path) -> Vec<DirEntry> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<DirEntry> = read
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let kind = entry.file_type().ok()?;
            let kind = if kind.is_symlink() {
                fs::metadata(entry.path()).ok().map(|meta| meta.file_type())
            } else {
                Some(kind)
            };
            let kind = match kind {
                Some(kind) if kind.is_dir() => EntryKind::Dir,
                Some(kind) if kind.is_file() => EntryKind::File,
                _ => EntryKind::Other,
            };
            Some(DirEntry {
                name,
                kind,
                link: None,
            })
        })
        .collect();
    sort_entries(&mut entries);
    entries.truncate(PATH_ENTRIES);
    entries
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::test_dir::TestDir;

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

    #[test]
    fn path_entries_hold_every_entry_up_to_the_cap() {
        let dir = tree();
        let names: Vec<String> = path_entries(dir.path())
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(
            names,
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
        let many = TestDir::new("path-entries-cap");
        for n in 0..PATH_ENTRIES + 3 {
            fs::write(many.path().join(format!("f{n}")), "").unwrap_or_else(|err| panic!("{err}"));
        }
        assert_eq!(path_entries(many.path()).len(), PATH_ENTRIES);
        assert_eq!(path_entries(&many.path().join("gone")), []);
    }
}

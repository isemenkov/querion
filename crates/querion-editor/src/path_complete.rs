//! Path completion: the path before the cursor, the directory it names
//! and the menu items of that directory's entries.

use std::path::{Path, PathBuf};

use querion_core::RopeSlice;

use crate::completion::{CompletionItem, Source};
use crate::explorer::{DirEntry, EntryKind};

/// Entries a listing holds at most.
pub const PATH_ENTRIES: usize = 10_000;
/// The `CompletionItemKind` of a file.
pub const FILE_KIND: u32 = 17;
/// The `CompletionItemKind` of a folder.
pub const FOLDER_KIND: u32 = 19;

/// Chars a path token never holds: they end it on the left.
const DELIMITERS: &str = "\"'`()[]{}<>,;=|";
/// Chars scanned back from the cursor at most; a longer run is no path.
const MAX_TOKEN: usize = 4096;

/// A path before the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathToken {
    /// The directory its part up to the last `/` names.
    pub dir: PathBuf,
    /// The text after the last `/`.
    pub query: String,
    /// Where the query starts.
    pub start: usize,
}

/// The path ending at `pos`: the run back to whitespace or a delimiter,
/// starting with `/`, `./`, `../` or `~/` and holding no `//`. A relative
/// path is taken from `base`, `~` is `home`; `None` without them, and for
/// a lone `/`.
#[must_use]
pub fn token(
    text: RopeSlice<'_>,
    pos: usize,
    base: &Path,
    home: Option<&Path>,
) -> Option<PathToken> {
    let pos = pos.min(text.len_chars());
    let mut from = pos;
    while from > 0 {
        let c = text.char(from - 1);
        if c.is_whitespace() || DELIMITERS.contains(c) {
            break;
        }
        if pos - from == MAX_TOKEN {
            return None;
        }
        from -= 1;
    }
    let token: String = text.slice(from..pos).chars().collect();
    if token == "/" || token.contains("//") {
        return None;
    }
    let slash = token.rfind('/')?;
    let (dir, query) = token.split_at(slash + 1);
    let dir = if let Some(rest) = dir.strip_prefix("~/") {
        home?.join(rest)
    } else if dir.starts_with('/') {
        PathBuf::from(dir)
    } else if dir.starts_with("./") || dir.starts_with("../") {
        if base.as_os_str().is_empty() {
            return None;
        }
        base.join(dir)
    } else {
        return None;
    };
    Some(PathToken {
        dir: dir.components().collect(),
        query: query.to_owned(),
        start: from + token[..=slash].chars().count(),
    })
}

/// The items of a directory's entries, in their order; hidden ones only
/// when `hidden`.
#[must_use]
pub fn items(entries: &[DirEntry], hidden: bool) -> Vec<CompletionItem> {
    entries
        .iter()
        .filter(|entry| hidden || !entry.name.starts_with('.'))
        .map(item)
        .collect()
}

/// A folder's label ends in `/`, which accepting it inserts; it is
/// filtered by its name alone.
fn item(entry: &DirEntry) -> CompletionItem {
    let folder = entry.kind == EntryKind::Dir;
    CompletionItem {
        source: Source::Path,
        label: if folder {
            format!("{}/", entry.name)
        } else {
            entry.name.clone()
        },
        kind: Some(if folder { FOLDER_KIND } else { FILE_KIND }),
        filter_text: folder.then(|| entry.name.clone()),
        ..CompletionItem::default()
    }
}

/// Whether accepting `item` opens a directory.
#[must_use]
pub fn is_folder(item: &CompletionItem) -> bool {
    item.source == Source::Path && item.kind == Some(FOLDER_KIND)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::Rope;

    use super::*;

    fn at_end(text: &str) -> Option<PathToken> {
        let rope = Rope::from_str(text);
        token(
            rope.slice(..),
            rope.len_chars(),
            Path::new("/w/docs"),
            Some(Path::new("/home/u")),
        )
    }

    fn parts(text: &str) -> Option<(String, String, usize)> {
        at_end(text).map(|token| (token.dir.display().to_string(), token.query, token.start))
    }

    fn parsed(dir: &str, query: &str, start: usize) -> (String, String, usize) {
        (dir.to_owned(), query.to_owned(), start)
    }

    #[test]
    fn paths_start_with_a_slash_dot_slash_dot_dot_or_tilde() {
        assert_eq!(parts("/usr/li"), Some(parsed("/usr", "li", 5)));
        assert_eq!(parts("see ./"), Some(parsed("/w/docs", "", 6)));
        assert_eq!(parts("../src/ma"), Some(parsed("/w/docs/../src", "ma", 7)));
        assert_eq!(parts("~/.conf"), Some(parsed("/home/u", ".conf", 2)));
        assert_eq!(parts("./a.b-c_d"), Some(parsed("/w/docs", "a.b-c_d", 2)));
        assert_eq!(parts("./a/./b/"), Some(parsed("/w/docs/a/b", "", 8)));
        assert_eq!(parts("src/ma"), None);
        assert_eq!(parts(".../x"), None);
        assert_eq!(parts("~x/"), None);
        assert_eq!(parts("~"), None);
        assert_eq!(parts(""), None);
        assert_eq!(parts("plain"), None);
    }

    #[test]
    fn delimiters_and_whitespace_end_the_token() {
        assert_eq!(parts("[a](./d"), Some(parsed("/w/docs", "d", 6)));
        assert_eq!(parts("x=\"/etc/"), Some(parsed("/etc", "", 8)));
        for open in [
            "\"", "'", "`", "(", ")", "[", "]", "{", "}", "<", ">", ",", ";", "=", "|",
        ] {
            assert_eq!(
                parts(&format!("x{open}/a/b")),
                Some(parsed("/a", "b", 5)),
                "{open}"
            );
        }
        assert_eq!(parts("a\t/b/"), Some(parsed("/b", "", 5)));
        assert_eq!(parts("a:/b/"), None);
    }

    #[test]
    fn a_lone_slash_and_double_slashes_are_no_paths() {
        assert_eq!(parts("a /"), None);
        assert_eq!(parts("x /= y"), None);
        assert_eq!(parts("a / b"), None);
        assert_eq!(parts("a /b"), Some(parsed("/", "b", 3)));
        assert_eq!(parts("// ./x"), Some(parsed("/w/docs", "x", 5)));
        assert_eq!(parts("//x"), None);
        assert_eq!(parts("./a//b"), None);
        assert_eq!(parts("http://x/"), None);
    }

    #[test]
    fn without_a_base_or_home_relative_and_tilde_paths_are_none() {
        let rope = Rope::from_str("./a ~/b");
        let text = rope.slice(..);
        assert_eq!(token(text, 3, Path::new(""), None), None);
        assert_eq!(token(text, 7, Path::new("/w"), None), None);
        let found = token(text, 3, Path::new("/root"), None).map(|token| token.dir);
        assert_eq!(found, Some(PathBuf::from("/root")));
    }

    #[test]
    fn the_cursor_bounds_the_token() {
        let rope = Rope::from_str("./src/main.rs");
        let found = token(rope.slice(..), 6, Path::new("/w"), None);
        assert_eq!(
            found,
            Some(PathToken {
                dir: PathBuf::from("/w/src"),
                query: String::new(),
                start: 6,
            })
        );
        assert_eq!(
            token(rope.slice(..), 99, Path::new("/w"), None).map(|t| t.query),
            Some("main.rs".to_owned())
        );
        let long = format!("/{}", "a".repeat(MAX_TOKEN + 1));
        assert_eq!(parts(&long), None);
        assert_eq!(parts("/é/ü"), Some(parsed("/é", "ü", 3)));
    }

    fn entry(name: &str, kind: EntryKind) -> DirEntry {
        DirEntry {
            name: name.to_owned(),
            kind,
            link: None,
        }
    }

    #[test]
    fn items_mark_folders_and_hide_dot_entries() {
        let entries = [
            entry(".git", EntryKind::Dir),
            entry("src", EntryKind::Dir),
            entry(".env", EntryKind::File),
            entry("main.rs", EntryKind::File),
            entry("sock", EntryKind::Other),
        ];
        let shown: Vec<(String, &str)> = items(&entries, false)
            .iter()
            .map(|item| (item.label.clone(), item.kind_tag()))
            .collect();
        assert_eq!(
            shown,
            [
                ("src/".to_owned(), "fo"),
                ("main.rs".to_owned(), "fi"),
                ("sock".to_owned(), "fi")
            ]
        );
        let all = items(&entries, true);
        assert_eq!(all.len(), 5);
        assert!(is_folder(&all[0]));
        assert!(!is_folder(&all[2]));
        assert_eq!(all[1].new_text(), "src/");
        assert_eq!(all[1].filter_text.as_deref(), Some("src"));
        assert_eq!(all[3].filter_text, None);
        assert!(all.iter().all(|item| item.source == Source::Path));
    }

    proptest! {
        #[test]
        fn a_token_is_the_text_from_its_start(text in "[a-z./~ \"(=-]{0,24}") {
            let rope = Rope::from_str(&text);
            let len = rope.len_chars();
            if let Some(found) = token(rope.slice(..), len, Path::new("/w"), Some(Path::new("/h"))) {
                let query: String = rope.slice(found.start..len).chars().collect();
                prop_assert_eq!(&query, &found.query);
                prop_assert!(!found.query.contains('/'));
                prop_assert!(found.dir.is_absolute());
                prop_assert!(found.start > 0);
                prop_assert_eq!(rope.char(found.start - 1), '/');
            }
        }
    }
}

//! Entries of a listed directory and the order they are shown in.

use std::cmp::Ordering;

/// What a directory entry is; a symlink is what it points to, `Other`
/// when that is gone or neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Other,
}

/// One entry of a listed directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub kind: EntryKind,
    /// A symlink's target as it reads.
    pub link: Option<String>,
}

/// `a` against `b` with runs of digits compared as numbers, so `a2`
/// comes before `a10`, and letters case folded; names equal that way
/// keep their byte order.
#[must_use]
pub fn natural_cmp(left: &str, right: &str) -> Ordering {
    let mut lefts = left.chars().peekable();
    let mut rights = right.chars().peekable();
    loop {
        match (lefts.peek().copied(), rights.peek().copied()) {
            (None, None) => return left.cmp(right),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(one), Some(other)) if one.is_ascii_digit() && other.is_ascii_digit() => {
                let one = digits(&mut lefts);
                let other = digits(&mut rights);
                let one = one.trim_start_matches('0');
                let other = other.trim_start_matches('0');
                let order = one.len().cmp(&other.len()).then_with(|| one.cmp(other));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(one), Some(other)) => {
                lefts.next();
                rights.next();
                let order = one.to_lowercase().cmp(other.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

fn digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut run = String::new();
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        run.push(c);
    }
    run
}

/// Directories first, then the rest, each in `natural_cmp` order.
pub fn sort_entries(entries: &mut [DirEntry]) {
    entries.sort_by(|a, b| {
        (b.kind == EntryKind::Dir)
            .cmp(&(a.kind == EntryKind::Dir))
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> DirEntry {
        DirEntry {
            name: name.to_owned(),
            kind,
            link: None,
        }
    }

    #[test]
    fn names_sort_with_numbers_as_numbers_and_case_folded() {
        assert_eq!(natural_cmp("a2", "a10"), Ordering::Less);
        assert_eq!(natural_cmp("a10", "a2"), Ordering::Greater);
        assert_eq!(natural_cmp("B", "a"), Ordering::Greater);
        assert_eq!(natural_cmp("a", "B"), Ordering::Less);
        assert_eq!(natural_cmp("a02", "a2"), Ordering::Less);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("x9y", "x10"), Ordering::Less);
        assert_eq!(natural_cmp("same", "same"), Ordering::Equal);
        assert_eq!(natural_cmp("A", "a"), Ordering::Less);
    }

    #[test]
    fn directories_come_first() {
        let mut entries = vec![
            entry("b.txt", EntryKind::File),
            entry("src", EntryKind::Dir),
            entry("a10", EntryKind::File),
            entry("A2", EntryKind::Dir),
            entry("a2", EntryKind::File),
            entry("gone", EntryKind::Other),
        ];
        sort_entries(&mut entries);
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["A2", "src", "a2", "a10", "b.txt", "gone"]);
    }
}

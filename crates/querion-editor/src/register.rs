use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use querion_core::Rope;

use crate::document::LineEnding;

/// The register `y`, `p`, `P`, `d` and `C-r` use when none is named.
pub const DEFAULT_REGISTER: char = '"';
/// Reads empty; writes to it are dropped.
pub const BLACK_HOLE: char = '_';
pub const CLIPBOARD: char = '+';
pub const PRIMARY: char = '*';
/// The last search pattern.
pub const SEARCH_REGISTER: char = '/';

/// A selection other apps share with Querion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SelectionTarget {
    Clipboard,
    Primary,
}

impl SelectionTarget {
    #[must_use]
    pub const fn register(self) -> char {
        match self {
            Self::Clipboard => CLIPBOARD,
            Self::Primary => PRIMARY,
        }
    }

    #[must_use]
    pub const fn of_register(name: char) -> Option<Self> {
        match name {
            CLIPBOARD => Some(Self::Clipboard),
            PRIMARY => Some(Self::Primary),
            _ => None,
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Clipboard => 0,
            Self::Primary => 1,
        }
    }
}

/// Text handed to the system: the values, one per selection range,
/// joined with `separator`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipText {
    values: Vec<Rope>,
    separator: LineEnding,
}

impl ClipText {
    #[must_use]
    pub const fn new(values: Vec<Rope>, separator: LineEnding) -> Self {
        Self { values, separator }
    }

    #[must_use]
    pub fn values(&self) -> &[Rope] {
        &self.values
    }

    /// The text in pieces, without building it whole.
    pub fn chunks(&self) -> impl Iterator<Item = &str> {
        let separator = self.separator.as_str();
        self.values
            .iter()
            .enumerate()
            .flat_map(move |(idx, value)| {
                let before = (idx > 0).then_some(separator);
                before.into_iter().chain(value.chunks())
            })
    }

    #[must_use]
    pub fn len_bytes(&self) -> usize {
        let separators = self.values.len().saturating_sub(1) * self.separator.as_str().len();
        self.values.iter().map(Rope::len_bytes).sum::<usize>() + separators
    }
}

impl fmt::Display for ClipText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.chunks().try_for_each(|chunk| f.write_str(chunk))
    }
}

/// Whether `name` names a register: `"`, `a`–`z`, `_`, `+`, `*` or `/`.
#[must_use]
pub const fn is_register(name: char) -> bool {
    matches!(
        name,
        DEFAULT_REGISTER | 'a'..='z' | BLACK_HOLE | CLIPBOARD | PRIMARY | SEARCH_REGISTER
    )
}

/// Register values, one rope per selection range, and what Querion knows
/// about the system selections.
#[derive(Debug, Clone, Default)]
pub struct Registers {
    values: BTreeMap<char, Vec<Rope>>,
    /// The registers set since start, not counting seeded ones.
    changed: BTreeSet<char>,
    owned: [bool; 2],
    available: bool,
    told_unavailable: bool,
}

impl Registers {
    /// `None` for an empty register, the black hole and unknown names.
    #[must_use]
    pub fn get(&self, name: char) -> Option<&[Rope]> {
        self.values
            .get(&name)
            .map(Vec::as_slice)
            .filter(|values| !values.is_empty())
    }

    /// Dropped for the black hole and unknown names.
    pub(crate) fn set(&mut self, name: char, values: Vec<Rope>) {
        if name != BLACK_HOLE && is_register(name) {
            self.values.insert(name, values);
            self.changed.insert(name);
        }
    }

    /// `set` for a value kept from an earlier run: not counted as changed.
    pub(crate) fn seed(&mut self, name: char, values: Vec<Rope>) {
        if name != BLACK_HOLE && is_register(name) {
            self.values.insert(name, values);
        }
    }

    /// The registers with a value.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (char, &[Rope])> {
        self.values
            .iter()
            .filter(|(_, values)| !values.is_empty())
            .map(|(&name, values)| (name, values.as_slice()))
    }

    pub(crate) const fn changed(&self) -> &BTreeSet<char> {
        &self.changed
    }

    /// Whether Querion holds `target` now, so its kept value is what other
    /// apps paste.
    #[must_use]
    pub const fn owns(&self, target: SelectionTarget) -> bool {
        self.owned[target.index()]
    }

    pub(crate) const fn set_owned(&mut self, target: SelectionTarget, owned: bool) {
        self.owned[target.index()] = owned;
    }

    /// Whether the system clipboard can be reached.
    #[must_use]
    pub const fn available(&self) -> bool {
        self.available
    }

    pub(crate) const fn set_available(&mut self, available: bool) {
        self.available = available;
        if !available {
            self.owned = [false; 2];
        }
    }

    /// True once, on the first use of a system register while the system
    /// clipboard cannot be reached.
    pub(crate) const fn tell_unavailable(&mut self) -> bool {
        if self.available || self.told_unavailable {
            return false;
        }
        self.told_unavailable = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ropes(texts: &[&str]) -> Vec<Rope> {
        texts.iter().map(|text| Rope::from_str(text)).collect()
    }

    #[test]
    fn names() {
        for name in ['"', 'a', 'm', 'z', '_', '+', '*', '/'] {
            assert!(is_register(name), "{name}");
        }
        for name in ['A', '0', '-', ' ', 'é', '`'] {
            assert!(!is_register(name), "{name}");
        }
    }

    #[test]
    fn values_are_kept_per_name() {
        let mut registers = Registers::default();
        assert_eq!(registers.get('a'), None);
        registers.set('a', ropes(&["x"]));
        registers.set('b', ropes(&["y", "z"]));
        assert_eq!(registers.get('a'), Some(ropes(&["x"]).as_slice()));
        assert_eq!(registers.get('b'), Some(ropes(&["y", "z"]).as_slice()));
        registers.set('a', Vec::new());
        assert_eq!(registers.get('a'), None);
    }

    #[test]
    fn seeded_values_are_not_changed_ones() {
        let mut registers = Registers::default();
        registers.seed('a', ropes(&["x"]));
        registers.seed('_', ropes(&["x"]));
        assert_eq!(registers.get('a'), Some(ropes(&["x"]).as_slice()));
        assert_eq!(registers.get('_'), None);
        assert!(registers.changed().is_empty());
        registers.set('b', ropes(&["y"]));
        registers.set('_', ropes(&["y"]));
        registers.set('A', ropes(&["y"]));
        assert_eq!(registers.changed(), &BTreeSet::from(['b']));
    }

    #[test]
    fn black_hole_and_unknown_names_keep_nothing() {
        let mut registers = Registers::default();
        registers.set('_', ropes(&["x"]));
        registers.set('A', ropes(&["x"]));
        assert_eq!(registers.get('_'), None);
        assert_eq!(registers.get('A'), None);
    }

    #[test]
    fn ownership_per_target_and_lost_with_availability() {
        let mut registers = Registers::default();
        registers.set_available(true);
        registers.set_owned(SelectionTarget::Primary, true);
        assert!(registers.owns(SelectionTarget::Primary));
        assert!(!registers.owns(SelectionTarget::Clipboard));
        registers.set_owned(SelectionTarget::Clipboard, true);
        registers.set_available(false);
        assert!(!registers.owns(SelectionTarget::Primary));
        assert!(!registers.owns(SelectionTarget::Clipboard));
    }

    #[test]
    fn unavailable_is_told_once() {
        let mut registers = Registers::default();
        registers.set_available(true);
        assert!(!registers.tell_unavailable());
        registers.set_available(false);
        assert!(registers.tell_unavailable());
        assert!(!registers.tell_unavailable());
    }

    #[test]
    fn targets_and_registers() {
        for target in [SelectionTarget::Clipboard, SelectionTarget::Primary] {
            assert_eq!(
                SelectionTarget::of_register(target.register()),
                Some(target)
            );
        }
        assert_eq!(SelectionTarget::of_register('"'), None);
    }

    #[test]
    fn clip_text_joins_values_with_the_separator() {
        let text = ClipText::new(ropes(&["ab", "", "c\n"]), LineEnding::Crlf);
        assert_eq!(text.to_string(), "ab\r\n\r\nc\n");
        assert_eq!(text.len_bytes(), 8);
        assert_eq!(text.values().len(), 3);
        let one = ClipText::new(ropes(&["é"]), LineEnding::Lf);
        assert_eq!(one.to_string(), "é");
        assert_eq!(one.len_bytes(), 2);
        let none = ClipText::new(Vec::new(), LineEnding::Lf);
        assert_eq!(none.to_string(), "");
        assert_eq!(none.len_bytes(), 0);
    }
}

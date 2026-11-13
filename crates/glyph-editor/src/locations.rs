//! The Locations panel: a kept list of places sent from a picker, mapped
//! through edits and stepped through with `next_location` and
//! `prev_location`.

use std::path::PathBuf;

use crate::cursor;
use crate::editor::Editor;
use crate::jump::{Spot, Where};
use crate::panel::{Entry, Group};
use crate::problems::{column_in_line, group_key, path_label};

/// Characters of a line kept as a place's label.
const LABEL_CHARS: usize = 200;

/// One kept place and the text of its line when it was sent, shown
/// while its file is closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Location {
    pub(crate) spot: Spot,
    pub(crate) text: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Locations {
    /// In group order: the places of one file together, the files in the
    /// order they were first sent.
    pub(crate) places: Vec<Location>,
    /// The place `next_location` stepped to last.
    pub(crate) current: Option<usize>,
    /// Raised on every change the panel must show.
    pub(crate) serial: u64,
}

impl Locations {
    pub(crate) fn spots_mut(&mut self) -> impl Iterator<Item = &mut Spot> {
        self.places.iter_mut().map(|place| &mut place.spot)
    }

    pub(crate) fn touched(&mut self) {
        self.serial += 1;
    }
}

impl Editor {
    /// The file a spot is in, as a group key and the path.
    fn spot_file(&self, spot: &Spot) -> (String, Option<PathBuf>) {
        match &spot.at {
            Where::Open(id) => {
                let path = self.documents.get(id).and_then(|doc| doc.path());
                (group_key(*id, path), path.map(PathBuf::from))
            }
            Where::Closed { path, .. } => (path.display().to_string(), Some(path.clone())),
        }
    }

    /// Replaces the list with `places`, grouped by file in the order the
    /// files first come.
    pub(crate) fn set_locations(&mut self, places: Vec<Location>) {
        let mut keys: Vec<String> = Vec::new();
        let mut grouped: Vec<Vec<Location>> = Vec::new();
        for place in places {
            let (key, _) = self.spot_file(&place.spot);
            if let Some(at) = keys.iter().position(|known| *known == key) {
                grouped[at].push(place);
            } else {
                keys.push(key);
                grouped.push(vec![place]);
            }
        }
        self.locations.places = grouped.into_iter().flatten().collect();
        self.locations.current = None;
        self.locations.touched();
    }

    /// The Locations panel's groups, one per file.
    pub(crate) fn location_groups(&self) -> Vec<Group> {
        let mut groups: Vec<Group> = Vec::new();
        for (n, place) in self.locations.places.iter().enumerate() {
            let (key, path) = self.spot_file(&place.spot);
            let (line, column, label) = self.place_line(place);
            let entry = Entry {
                key: n.to_string(),
                label,
                detail: String::new(),
                right: format!("{}:{}", line + 1, column + 1),
                severity: None,
                spot: place.spot.clone(),
            };
            if let Some(group) = groups.last_mut().filter(|group| group.key == key) {
                group.entries.push(entry);
                continue;
            }
            let (label, detail) = match (&place.spot.at, &path) {
                (_, Some(path)) => path_label(self, path),
                (Where::Open(id), None) => self.documents.get(id).map_or_else(
                    || (String::new(), String::new()),
                    |doc| self.file_label(doc),
                ),
                (Where::Closed { .. }, None) => (String::new(), String::new()),
            };
            groups.push(Group {
                key,
                label,
                detail,
                right: String::new(),
                entries: vec![entry],
            });
        }
        for group in &mut groups {
            group.right = group.entries.len().to_string();
        }
        groups
    }

    /// The zero-based line and grapheme column of the place's primary
    /// cursor and its line's text, trimmed.
    fn place_line(&self, place: &Location) -> (usize, usize, String) {
        match &place.spot.at {
            Where::Open(id) => {
                let Some(doc) = self.documents.get(id) else {
                    return (0, 0, place.text.clone());
                };
                let text = doc.rope.slice(..);
                let pos = cursor::cursor_position(text, place.spot.selection.primary())
                    .min(text.len_chars());
                let line = text.char_to_line(pos);
                let shown: String = text.line(line).chars().take(LABEL_CHARS).collect();
                (
                    line,
                    column_in_line(text, line, pos),
                    shown.trim().to_owned(),
                )
            }
            Where::Closed { line, column, .. } => (*line, *column, place.text.clone()),
        }
    }
}

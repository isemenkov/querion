use std::collections::VecDeque;

use crate::prompt::{self, HISTORY_LEN};
use crate::session::RECENT_COMMANDS;

/// What this run remembers of the lines typed and the commands run.
#[derive(Debug, Default)]
pub(crate) struct Histories {
    /// Accepted `:` lines, oldest first.
    commands: VecDeque<String>,
    /// Accepted search patterns, oldest first.
    searches: VecDeque<String>,
    /// Palette labels of the commands run from it, newest first.
    palette: VecDeque<String>,
}

impl Histories {
    pub(crate) fn commands(&self) -> impl Iterator<Item = &str> {
        self.commands.iter().map(String::as_str)
    }

    pub(crate) fn searches(&self) -> impl Iterator<Item = &str> {
        self.searches.iter().map(String::as_str)
    }

    pub(crate) fn palette(&self) -> impl Iterator<Item = &str> {
        self.palette.iter().map(String::as_str)
    }

    pub(crate) fn remember_command(&mut self, line: &str) {
        prompt::remember(&mut self.commands, line);
    }

    pub(crate) fn remember_search(&mut self, line: &str) {
        prompt::remember(&mut self.searches, line);
    }

    /// The search patterns or the `:` lines, for browsing.
    pub(crate) const fn lines(&self, search: bool) -> &VecDeque<String> {
        if search {
            &self.searches
        } else {
            &self.commands
        }
    }

    /// Puts a palette label first.
    pub(crate) fn note_palette(&mut self, label: String) {
        self.palette.retain(|recent| *recent != label);
        self.palette.push_front(label);
        self.palette.truncate(RECENT_COMMANDS);
    }

    /// The newest lines and palette labels of earlier runs, up to the
    /// caps.
    pub(crate) fn seed(
        &mut self,
        commands: Vec<String>,
        searches: Vec<String>,
        palette: Vec<String>,
    ) {
        fn newest(lines: Vec<String>) -> VecDeque<String> {
            let skip = lines.len().saturating_sub(HISTORY_LEN);
            lines.into_iter().skip(skip).collect()
        }
        self.commands = newest(commands);
        self.searches = newest(searches);
        self.palette = palette.into_iter().take(RECENT_COMMANDS).collect();
    }
}

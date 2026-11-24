use glyph_core::RopeSlice;
use glyph_core::grapheme::{
    next_grapheme_boundary, prev_grapheme_boundary, snap_to_grapheme_next, snap_to_grapheme_prev,
};

/// One line of typed text and the cursor in it as a char index on a
/// grapheme boundary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LineInput {
    input: String,
    cursor: usize,
    /// The text is secret: growing moves it into a new buffer and wipes
    /// the old one.
    wiping: bool,
}

impl LineInput {
    pub(crate) fn text(&self) -> &str {
        &self.input
    }

    pub(crate) const fn cursor(&self) -> usize {
        self.cursor
    }

    fn slice(&self) -> RopeSlice<'_> {
        RopeSlice::from(self.input.as_str())
    }

    fn byte(&self, char_idx: usize) -> usize {
        self.input
            .char_indices()
            .nth(char_idx)
            .map_or(self.input.len(), |(byte, _)| byte)
    }

    fn len_chars(&self) -> usize {
        self.input.chars().count()
    }

    pub(crate) fn insert(&mut self, text: &str) {
        let needed = self.input.len() + text.len();
        if self.wiping && needed > self.input.capacity() {
            let mut grown = String::with_capacity(needed.saturating_mul(2));
            grown.push_str(&self.input);
            wipe(std::mem::replace(&mut self.input, grown));
        }
        let at = self.byte(self.cursor);
        self.input.insert_str(at, text);
        let end = self.cursor + text.chars().count();
        self.cursor = snap_to_grapheme_next(self.slice(), end);
    }

    fn remove(&mut self, from: usize, to: usize) {
        let (start, end) = (self.byte(from), self.byte(to));
        self.input.replace_range(start..end, "");
        self.cursor = from;
    }

    pub(crate) fn backspace(&mut self) {
        let from = prev_grapheme_boundary(self.slice(), self.cursor);
        self.remove(from, self.cursor);
    }

    pub(crate) fn delete(&mut self) {
        let to = next_grapheme_boundary(self.slice(), self.cursor);
        self.remove(self.cursor, to);
    }

    pub(crate) fn left(&mut self) {
        self.cursor = prev_grapheme_boundary(self.slice(), self.cursor);
    }

    pub(crate) fn right(&mut self) {
        self.cursor = next_grapheme_boundary(self.slice(), self.cursor);
    }

    pub(crate) const fn home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn end(&mut self) {
        self.cursor = self.len_chars();
    }

    pub(crate) fn clear_to_start(&mut self) {
        self.remove(0, self.cursor);
    }

    /// Back over spaces, then over the word before them.
    pub(crate) fn delete_word_back(&mut self) {
        let chars: Vec<char> = self.input.chars().take(self.cursor).collect();
        let mut from = chars.len();
        while from > 0 && chars[from - 1].is_whitespace() {
            from -= 1;
        }
        while from > 0 && !chars[from - 1].is_whitespace() {
            from -= 1;
        }
        let from = snap_to_grapheme_prev(self.slice(), from);
        self.remove(from, self.cursor);
    }

    /// Room for `bytes` without moving the text; from then on the text
    /// is secret, and a buffer it outgrows is wiped.
    pub(crate) fn reserve(&mut self, bytes: usize) {
        self.input.reserve(bytes);
        self.wiping = true;
    }

    /// Overwrites the text with zeros and empties it. Best effort: an
    /// earlier move of the text outside `insert` may have left a copy.
    pub(crate) fn wipe(&mut self) {
        wipe(std::mem::take(&mut self.input));
        self.cursor = 0;
    }

    /// The cursor goes to the end.
    pub(crate) fn set(&mut self, input: String) {
        self.input = input;
        self.cursor = self.len_chars();
    }
}

/// Overwrites `text` with zeros before freeing it.
pub(crate) fn wipe(text: String) {
    let mut bytes = text.into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(input: &str) -> LineInput {
        let mut line = LineInput::default();
        line.insert(input);
        line
    }

    #[test]
    fn insert_lands_after_a_whole_cluster() {
        let mut l = line("e");
        l.insert("\u{301}");
        assert_eq!(l.text(), "e\u{301}");
        assert_eq!(l.cursor(), 2);
        l.home();
        l.insert("x");
        assert_eq!(l.text(), "xe\u{301}");
        assert_eq!(l.cursor(), 1);
    }

    #[test]
    fn word_back_stops_at_the_space_before_the_word() {
        let mut l = line("w a b  ");
        l.delete_word_back();
        assert_eq!(l.text(), "w a ");
        l.delete_word_back();
        assert_eq!(l.text(), "w ");
        l.delete_word_back();
        assert_eq!(l.text(), "");
        l.delete_word_back();
        assert_eq!(l.text(), "");
    }

    #[test]
    fn a_secret_line_outgrowing_its_room_doubles_it() {
        let mut l = LineInput::default();
        l.reserve(4);
        l.insert("ab");
        let room = l.input.capacity();
        l.home();
        l.insert(&"x".repeat(room));
        let needed = room + 2;
        assert_eq!(l.text(), format!("{}ab", "x".repeat(room)));
        assert_eq!(l.cursor(), room);
        assert!(l.input.capacity() >= needed * 2);
        let grown = l.input.capacity();
        l.insert("y");
        assert_eq!(l.input.capacity(), grown);
    }

    #[test]
    fn moves_and_deletes_by_grapheme() {
        let mut l = line("ae\u{301}b");
        l.left();
        l.left();
        assert_eq!(l.cursor(), 1);
        l.delete();
        assert_eq!(l.text(), "ab");
        l.end();
        l.backspace();
        assert_eq!((l.text(), l.cursor()), ("a", 1));
        l.insert("bc");
        l.left();
        l.clear_to_start();
        assert_eq!((l.text(), l.cursor()), ("c", 0));
        l.right();
        assert_eq!(l.cursor(), 1);
        l.set("xyz".to_owned());
        assert_eq!((l.text(), l.cursor()), ("xyz", 3));
    }
}

const SPECIAL: [&str; 4] = [
    "\tTabs:\tone\ttwo\tthree\t|",
    "Ligatures: -> => != == >= <= :: && || |> <!-- --> www",
    "ZWJ emoji: \u{1f469}\u{200d}\u{1f4bb} \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} \u{1f3f3}\u{fe0f}\u{200d}\u{1f308} \u{1f980}",
    "Arabic: \u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645} (hello world)",
];
const SOURCES: [&str; 2] = [include_str!("app.rs"), include_str!("main.rs")];

/// Compiled-in text with a top line, until the editor pane draws a
/// document.
#[derive(Debug)]
pub(crate) struct Sample {
    lines: Vec<&'static str>,
    top: usize,
}

impl Sample {
    pub(crate) fn new() -> Self {
        let mut lines: Vec<&'static str> = SPECIAL.to_vec();
        for source in SOURCES {
            lines.push("");
            lines.extend(source.lines());
        }
        Self::from_lines(lines)
    }

    fn from_lines(lines: Vec<&'static str>) -> Self {
        Self { lines, top: 0 }
    }

    pub(crate) fn top(&self) -> usize {
        self.top
    }

    /// Returns whether the top line moved.
    pub(crate) fn scroll_down(&mut self) -> bool {
        let moved = self.top + 1 < self.lines.len();
        if moved {
            self.top += 1;
        }
        moved
    }

    /// Returns whether the top line moved.
    pub(crate) fn scroll_up(&mut self) -> bool {
        let moved = self.top > 0;
        self.top = self.top.saturating_sub(1);
        moved
    }

    /// Up to `count` lines from the top, with their line indices.
    pub(crate) fn visible(&self, count: usize) -> impl Iterator<Item = (usize, &'static str)> + '_ {
        self.lines
            .iter()
            .copied()
            .enumerate()
            .skip(self.top)
            .take(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_has_the_special_lines_and_the_sources() {
        let sample = Sample::new();
        assert!(sample.lines.len() > 300);
        assert!(sample.lines[0].contains('\t'));
    }

    #[test]
    fn scroll_down_stops_at_the_last_line() {
        let mut sample = Sample::from_lines(vec!["a", "b", "c"]);
        assert!(sample.scroll_down());
        assert!(sample.scroll_down());
        assert!(!sample.scroll_down());
        assert_eq!(sample.top(), 2);
        assert_eq!(sample.visible(5).collect::<Vec<_>>(), [(2, "c")]);
    }

    #[test]
    fn scroll_up_stops_at_the_first_line() {
        let mut sample = Sample::from_lines(vec!["a", "b"]);
        assert!(!sample.scroll_up());
        assert_eq!(sample.top(), 0);
        sample.scroll_down();
        assert!(sample.scroll_up());
        assert_eq!(sample.top(), 0);
    }

    #[test]
    fn visible_takes_count_lines_from_the_top() {
        let mut sample = Sample::from_lines(vec!["a", "b", "c", "d"]);
        sample.scroll_down();
        assert_eq!(sample.visible(2).collect::<Vec<_>>(), [(1, "b"), (2, "c")]);
    }
}

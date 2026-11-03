const SPECIAL: [&str; 4] = [
    "\tTabs:\tone\ttwo\tthree\t|",
    "Ligatures: -> => != == >= <= :: && || |> <!-- --> www",
    "ZWJ emoji: \u{1f469}\u{200d}\u{1f4bb} \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} \u{1f3f3}\u{fe0f}\u{200d}\u{1f308} \u{1f980}",
    "Arabic: \u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645} (hello world)",
];
const SOURCES: [&str; 2] = [include_str!("app.rs"), include_str!("main.rs")];

/// Compiled-in text shown as a scratch document until files open.
pub(crate) fn text() -> String {
    let mut lines: Vec<&str> = SPECIAL.to_vec();
    for source in SOURCES {
        lines.push("");
        lines.extend(source.lines());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_has_the_special_lines_and_the_sources() {
        let text = text();
        assert!(text.lines().count() > 300);
        assert!(text.starts_with('\t'));
        assert!(text.contains("fn sample_editor()"));
    }
}

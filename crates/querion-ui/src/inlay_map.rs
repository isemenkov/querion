use std::ops;

use querion_editor::{Affinity, Inlay};
use querion_render::ColorSpan;

/// The inlays on one drawn row and where they sit in its shaped text,
/// which is the row's text with each inlay's text put in before the
/// char it is at. Offsets are chars from the row's start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InlayMap {
    /// In the order they show, so sorted by `at`.
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    /// The char of the row the inlay shows before.
    at: usize,
    /// Its chars in the shaped text.
    chars: usize,
    affinity: Affinity,
    /// Its index among the inlays the map was built from.
    index: usize,
}

/// One inlay as shaped: its chars in the shaped text and its index among
/// the inlays the map was built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) shaped: ops::Range<usize>,
    pub(crate) index: usize,
}

/// The map of a row without inlays.
pub(crate) static NO_INLAYS: InlayMap = InlayMap {
    entries: Vec::new(),
};

impl InlayMap {
    /// The map of `inlays`, given as `(index, char of the row, inlay)` in
    /// the order they show.
    pub(crate) fn new<'i>(inlays: impl IntoIterator<Item = (usize, usize, &'i Inlay)>) -> Self {
        Self {
            entries: inlays
                .into_iter()
                .map(|(index, at, inlay)| Entry {
                    at,
                    chars: inlay.content.text().chars().count(),
                    affinity: inlay.affinity,
                    index,
                })
                .collect(),
        }
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn shaped(&self, at: usize, before: impl Fn(&Entry) -> bool) -> usize {
        at + self
            .entries
            .iter()
            .take_while(|entry| entry.at <= at)
            .filter(|entry| before(entry))
            .map(|entry| entry.chars)
            .sum::<usize>()
    }

    /// The shaped offset of the char `at`'s left edge, after the inlays
    /// there.
    pub(crate) fn start(&self, at: usize) -> usize {
        self.shaped(at, |_| true)
    }

    /// The shaped offset of the right edge of the char before `at`,
    /// before the inlays at `at`.
    pub(crate) fn end(&self, at: usize) -> usize {
        self.shaped(at, |entry| entry.at < at)
    }

    /// Where text typed at `at` goes in the shaped text: after the
    /// inlays there that stay before it, before those that move along.
    pub(crate) fn caret(&self, at: usize) -> usize {
        self.shaped(at, |entry| {
            entry.at < at || entry.affinity == Affinity::Before
        })
    }

    /// The char of the row at the shaped offset `shaped`; any offset in
    /// an inlay gives the char it is at.
    pub(crate) fn to_buffer(&self, shaped: usize) -> usize {
        let mut shift = 0;
        for entry in &self.entries {
            let start = entry.at + shift;
            if shaped < start {
                break;
            }
            if shaped < start + entry.chars {
                return entry.at;
            }
            shift += entry.chars;
        }
        shaped - shift
    }

    /// Each inlay with its chars in the shaped text.
    pub(crate) fn placed(&self) -> impl Iterator<Item = Placed> + '_ {
        let mut shift = 0;
        self.entries.iter().map(move |entry| {
            let start = entry.at + shift;
            shift += entry.chars;
            Placed {
                shaped: start..start + entry.chars,
                index: entry.index,
            }
        })
    }

    /// Each inlay's char of the row and its index among the inlays the
    /// map was built from.
    pub(crate) fn inlays(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.entries.iter().map(|entry| (entry.at, entry.index))
    }
}

/// `text` with each of `inserts`, sorted by byte, put in at its byte, and
/// `colors` moved with the bytes they cover: a span an insert falls
/// inside goes on on both sides of it. Each insert's text gets the color
/// of the span it comes with.
pub(crate) fn insert_inlays<'t>(
    text: &str,
    colors: impl IntoIterator<Item = ColorSpan>,
    inserts: impl IntoIterator<Item = (usize, &'t str, ColorSpan)>,
) -> (String, Vec<ColorSpan>) {
    let mut out = String::with_capacity(text.len());
    let mut at: Vec<(usize, usize)> = Vec::new();
    let mut spans = Vec::new();
    let mut last = 0;
    for (byte, inserted, span) in inserts {
        let byte = byte.clamp(last, text.len());
        out.push_str(&text[last..byte]);
        let start = out.len();
        out.push_str(inserted);
        at.push((byte, out.len() - byte));
        spans.push(ColorSpan {
            bytes: start..out.len(),
            ..span
        });
        last = byte;
    }
    out.push_str(&text[last..]);
    let shift = |byte: usize, through: bool| -> usize {
        let n = at.partition_point(|&(pos, _)| pos < byte || (through && pos == byte));
        n.checked_sub(1).map_or(0, |last| at[last].1)
    };
    for span in colors {
        let (a, b) = (span.bytes.start, span.bytes.end);
        let mut from = a;
        let inside = at.partition_point(|&(pos, _)| pos <= a);
        for &(pos, _) in at[inside..].iter().take_while(|&&(pos, _)| pos < b) {
            if pos > from {
                spans.push(ColorSpan {
                    bytes: from + shift(from, true)..pos + shift(pos, false),
                    ..span.clone()
                });
            }
            from = pos;
        }
        spans.push(ColorSpan {
            bytes: from + shift(from, true)..b + shift(b, false),
            ..span
        });
    }
    spans.sort_by_key(|span| span.bytes.start);
    (out, spans)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_config::Color;
    use querion_editor::{InlayContent, Role};
    use querion_render::{Face, Rgba};

    use super::*;

    fn hint(text: &str, affinity: Affinity) -> Inlay {
        Inlay {
            pos: 0,
            affinity,
            content: InlayContent::Text {
                text: text.to_owned(),
                role: Role::Text,
            },
        }
    }

    fn swatch() -> Inlay {
        Inlay {
            pos: 0,
            affinity: Affinity::After,
            content: InlayContent::Swatch {
                color: Color::rgb(1, 2, 3),
            },
        }
    }

    fn map(inlays: &[(usize, Inlay)]) -> InlayMap {
        InlayMap::new(
            inlays
                .iter()
                .enumerate()
                .map(|(index, (at, inlay))| (index, *at, inlay)),
        )
    }

    fn span(bytes: ops::Range<usize>, n: u8) -> ColorSpan {
        ColorSpan {
            bytes,
            color: Rgba::rgb(n, n, n),
            face: Face::Regular,
        }
    }

    #[test]
    fn no_inlays_is_the_identity() {
        let empty = InlayMap::default();
        assert!(empty.is_empty());
        for at in 0..5 {
            assert_eq!(
                (empty.start(at), empty.end(at), empty.caret(at)),
                (at, at, at)
            );
            assert_eq!(empty.to_buffer(at), at);
        }
    }

    #[test]
    fn one_text_inlay_moves_the_chars_after_it() {
        let one = map(&[(2, hint(": i32", Affinity::Before))]);
        assert_eq!((one.start(1), one.end(1)), (1, 1));
        assert_eq!((one.start(2), one.end(2), one.caret(2)), (7, 2, 7));
        assert_eq!(one.start(3), 8);
        assert_eq!(
            (0..10).map(|s| one.to_buffer(s)).collect::<Vec<_>>(),
            [0, 1, 2, 2, 2, 2, 2, 2, 3, 4]
        );
        assert_eq!(
            one.placed().collect::<Vec<_>>(),
            [Placed {
                shaped: 2..7,
                index: 0
            }]
        );
    }

    #[test]
    fn a_swatch_takes_two_chars_and_text_typed_at_it_goes_before() {
        let one = map(&[(0, swatch())]);
        assert_eq!((one.start(0), one.end(0), one.caret(0)), (2, 0, 0));
        assert_eq!(one.to_buffer(1), 0);
        assert_eq!(one.to_buffer(2), 0);
        assert_eq!(one.to_buffer(3), 1);
    }

    #[test]
    fn two_inlays_at_one_char_show_in_order() {
        let two = map(&[
            (3, hint("ab", Affinity::Before)),
            (3, hint("cde", Affinity::After)),
        ]);
        assert_eq!((two.start(3), two.end(3), two.caret(3)), (8, 3, 5));
        assert_eq!(
            two.placed().map(|p| p.shaped).collect::<Vec<_>>(),
            [3..5, 5..8]
        );
        assert_eq!(two.inlays().collect::<Vec<_>>(), [(3, 0), (3, 1)]);
    }

    #[test]
    fn an_inlay_at_the_row_end_follows_its_last_char() {
        let end = map(&[(4, hint("x", Affinity::Before))]);
        assert_eq!((end.end(4), end.start(4)), (4, 5));
        assert_eq!(end.to_buffer(5), 4);
    }

    #[test]
    fn inserts_move_and_cut_the_colors() {
        let text = "fn mé(x)";
        let colors = [span(0..2, 1), span(3..6, 2), span(6..9, 3)];
        let inlay = span(0..0, 9);
        let (shown, moved) = insert_inlays(
            text,
            colors,
            [
                (0, "<", inlay.clone()),
                (4, "!!", inlay.clone()),
                (7, "x: ", inlay.clone()),
            ],
        );
        assert_eq!(shown, "<fn m!!é(x: x)");
        let texts: Vec<(&str, u8)> = moved
            .iter()
            .map(|span| (&shown[span.bytes.clone()], span.color.0[0]))
            .collect();
        assert_eq!(
            texts,
            [
                ("<", 9),
                ("fn", 1),
                ("m", 2),
                ("!!", 9),
                ("é", 2),
                ("(", 3),
                ("x: ", 9),
                ("x)", 3)
            ]
        );
    }

    proptest! {
        #[test]
        fn every_char_maps_back_to_itself(
            at in proptest::collection::vec((0usize..12, any::<bool>(), 1usize..4), 0..6),
        ) {
            let mut at = at;
            at.sort_by_key(|&(at, before, _)| (at, !before));
            let inlays: Vec<(usize, Inlay)> = at
                .iter()
                .map(|&(at, before, len)| {
                    let affinity = if before { Affinity::Before } else { Affinity::After };
                    (at, hint(&"é".repeat(len), affinity))
                })
                .collect();
            let map = map(&inlays);
            for pos in 0..14 {
                prop_assert_eq!(map.to_buffer(map.start(pos)), pos);
                prop_assert_eq!(map.to_buffer(map.end(pos)), pos);
                prop_assert_eq!(map.to_buffer(map.caret(pos)), pos);
                prop_assert!(map.end(pos) <= map.caret(pos) && map.caret(pos) <= map.start(pos));
            }
        }
    }
}

use std::collections::BTreeMap;

use cosmic_text::LayoutGlyph;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug)]
struct GlyphBox {
    start: usize,
    end: usize,
    x: f32,
    w: f32,
    rtl: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Cluster {
    left: f32,
    right: f32,
    rtl: bool,
    /// Char offsets of the grapheme starts in the cluster, then its end.
    bounds: Vec<usize>,
}

impl Cluster {
    fn width(&self) -> f32 {
        self.right - self.left
    }

    fn x_of(&self, k: usize) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let step = self.width() * k as f32 / (self.bounds.len() - 1) as f32;
        if self.rtl {
            self.right - step
        } else {
            self.left + step
        }
    }
}

/// Caret positions of one shaped line: an x for every char offset and a
/// char offset for every x. A cluster holding several graphemes (a
/// ligature) is split evenly between them; offsets inside a grapheme take
/// the x of its start; an RTL cluster starts at its right edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Carets {
    xs: Vec<f32>,
    clusters: Vec<Cluster>,
    width: f32,
}

impl Carets {
    #[must_use]
    pub fn new(text: &str, glyphs: &[&LayoutGlyph]) -> Self {
        Self::from_querions(
            text,
            glyphs.iter().map(|glyph| GlyphBox {
                start: glyph.start,
                end: glyph.end,
                x: glyph.x,
                w: glyph.w,
                rtl: glyph.level.is_rtl(),
            }),
        )
    }

    fn from_querions(text: &str, glyphs: impl Iterator<Item = GlyphBox>) -> Self {
        let chars = text.chars().count();
        let char_at = byte_to_char(text);
        let mut spans: BTreeMap<(usize, usize), (f32, f32, bool)> = BTreeMap::new();
        for glyph in glyphs {
            let span = spans.entry((glyph.start, glyph.end)).or_insert((
                glyph.x,
                glyph.x + glyph.w,
                glyph.rtl,
            ));
            span.0 = span.0.min(glyph.x);
            span.1 = span.1.max(glyph.x + glyph.w);
        }
        let starts: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
        let clusters: Vec<Cluster> = spans
            .into_iter()
            .map(|((start, end), (left, right, rtl))| {
                let from = starts.partition_point(|&at| at < start);
                let to = starts.partition_point(|&at| at < end);
                let mut bounds: Vec<usize> =
                    starts[from..to].iter().map(|&at| char_at(at)).collect();
                if bounds.is_empty() {
                    bounds.push(char_at(start));
                }
                bounds.push(char_at(end));
                Cluster {
                    left,
                    right,
                    rtl,
                    bounds,
                }
            })
            .collect();
        let mut stops: Vec<Option<f32>> = vec![None; chars + 1];
        for cluster in &clusters {
            for (k, &offset) in cluster.bounds[..cluster.bounds.len() - 1]
                .iter()
                .enumerate()
            {
                stops[offset].get_or_insert(cluster.x_of(k));
            }
        }
        let last = clusters.iter().max_by_key(|cluster| cluster.bounds.last());
        stops[chars] = Some(last.map_or(0.0, |cluster| {
            if cluster.rtl {
                cluster.left
            } else {
                cluster.right
            }
        }));
        let mut xs = Vec::with_capacity(chars + 1);
        let mut previous = 0.0;
        for stop in stops {
            let x = stop.unwrap_or(previous);
            xs.push(x);
            previous = x;
        }
        let width = clusters.iter().map(|c| c.right).fold(0.0, f32::max);
        Self {
            xs,
            clusters,
            width,
        }
    }

    /// Chars in the line; the largest valid offset.
    #[must_use]
    pub fn len(&self) -> usize {
        self.xs.len() - 1
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The x of the caret before char `offset`; past the end it is the
    /// line end.
    #[must_use]
    pub fn x(&self, offset: usize) -> f32 {
        self.xs[offset.min(self.len())]
    }

    /// The char offset of the caret nearest to `x`; left of the line it
    /// is the start, right of it the end.
    #[must_use]
    pub fn offset(&self, x: f32) -> usize {
        if x >= self.width {
            return self.len();
        }
        let Some(cluster) = self
            .clusters
            .iter()
            .find(|c| c.width() > 0.0 && c.left <= x && x < c.right)
        else {
            return 0;
        };
        let slots = cluster.bounds.len() - 1;
        let into = if cluster.rtl {
            cluster.right - x
        } else {
            x - cluster.left
        };
        #[allow(clippy::cast_precision_loss)]
        let slot = into / cluster.width() * slots as f32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let k = (slot + 0.5).floor().max(0.0) as usize;
        cluster.bounds[k.min(slots)]
    }

    /// Char ranges of the clusters with their left and right edges, in
    /// logical order.
    pub fn clusters(&self) -> impl Iterator<Item = (usize, usize, f32, f32)> + '_ {
        self.clusters
            .iter()
            .map(|c| (c.bounds[0], c.bounds[c.bounds.len() - 1], c.left, c.right))
    }
}

fn byte_to_char(text: &str) -> impl Fn(usize) -> usize {
    let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    move |byte| starts.partition_point(|&at| at < byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph(start: usize, end: usize, x: f32, w: f32, rtl: bool) -> GlyphBox {
        GlyphBox {
            start,
            end,
            x,
            w,
            rtl,
        }
    }

    #[test]
    fn ligature_cluster_splits_evenly() {
        let carets = Carets::from_querions(
            "a->b",
            [
                glyph(0, 1, 0.0, 8.0, false),
                glyph(1, 3, 8.0, 16.0, false),
                glyph(3, 4, 24.0, 8.0, false),
            ]
            .into_iter(),
        );
        let xs: Vec<f32> = (0..=4).map(|offset| carets.x(offset)).collect();
        assert_eq!(xs, [0.0, 8.0, 16.0, 24.0, 32.0]);
        for offset in 0..=4 {
            assert_eq!(carets.offset(carets.x(offset)), offset);
        }
        assert_eq!(carets.offset(11.9), 1);
        assert_eq!(carets.offset(12.0), 2);
    }

    #[test]
    fn rtl_cluster_starts_at_its_right_edge() {
        let carets =
            Carets::from_querions("\u{644}\u{627}", [glyph(0, 4, 0.0, 10.0, true)].into_iter());
        assert_eq!(carets.x(0), 10.0);
        assert_eq!(carets.x(1), 5.0);
        assert_eq!(carets.x(2), 0.0);
        assert_eq!(carets.offset(9.0), 0);
        assert_eq!(carets.offset(4.0), 1);
    }

    #[test]
    fn glyphs_of_one_cluster_merge() {
        let carets = Carets::from_querions(
            "e\u{301}x",
            [
                glyph(0, 3, 0.0, 8.0, false),
                glyph(0, 3, 2.0, 0.0, false),
                glyph(3, 4, 8.0, 8.0, false),
            ]
            .into_iter(),
        );
        assert_eq!(carets.clusters().count(), 2);
        assert_eq!(carets.x(1), 0.0);
        assert_eq!(carets.x(2), 8.0);
    }

    #[test]
    fn empty_line_has_one_position() {
        let carets = Carets::from_querions("", std::iter::empty());
        assert!(carets.is_empty());
        assert_eq!(carets.x(0), 0.0);
        assert_eq!(carets.x(5), 0.0);
        assert_eq!(carets.offset(3.0), 0);
    }
}

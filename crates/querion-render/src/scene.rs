use std::ops::Range;

use crate::image::ImageId;

/// An sRGB color with straight (not premultiplied) alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    pub const TRANSPARENT: Self = Self([0, 0, 0, 0]);

    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }

    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self([r, g, b, a])
    }

    /// Linear red, green and blue with the alpha unchanged, all in 0..=1.
    #[must_use]
    pub fn to_linear(self) -> [f32; 4] {
        let [r, g, b, a] = self.0.map(|c| f32::from(c) / 255.0);
        [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b), a]
    }

    /// The components a shader writes to a target: linear when the
    /// target encodes sRGB on store, the stored sRGB values otherwise.
    #[must_use]
    pub fn for_target(self, srgb_target: bool) -> [f32; 4] {
        if srgb_target {
            self.to_linear()
        } else {
            self.0.map(|c| f32::from(c) / 255.0)
        }
    }

    pub(crate) fn premultiplied(self, srgb_target: bool) -> [f32; 4] {
        let [r, g, b, a] = self.for_target(srgb_target);
        [r * a, g * a, b * a, a]
    }

    pub(crate) fn clear_color(self, srgb_target: bool) -> wgpu::Color {
        let [r, g, b, a] = self.for_target(srgb_target).map(f64::from);
        wgpu::Color { r, g, b, a }
    }
}

/// IEC 61966-2-1 decoding of one component in 0..=1.
#[must_use]
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    #[must_use]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// `[left, top, right, bottom]` in physical pixels, each edge rounded
    /// on its own so rectangles that share a logical edge share a
    /// physical one. Empty (`right <= left` or `bottom <= top`) when the
    /// rectangle is thinner than half a physical pixel.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn to_physical(self, scale: f32) -> [i32; 4] {
        let snap = |v: f32| (v * scale).round() as i32;
        let (left, top) = (snap(self.x), snap(self.y));
        let right = snap(self.x + self.width.max(0.0));
        let bottom = snap(self.y + self.height.max(0.0));
        [left, top, right, bottom]
    }
}

pub(crate) fn is_empty([left, top, right, bottom]: [i32; 4]) -> bool {
    right <= left || bottom <= top
}

/// The corner of a rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CornerAt {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A quad's rounded corner: the arc filling `square`, a radius wide and
/// high, at its corner `at`, the quad's color inside it and `outside`
/// beyond it, anti-aliased over one physical pixel. The quad may be any
/// part of the square, so a corner split over several quads draws one
/// continuous arc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub at: CornerAt,
    pub square: Rect,
    pub outside: Rgba,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub rect: Rect,
    pub color: Rgba,
    pub corner: Option<Corner>,
}

impl Quad {
    #[must_use]
    pub const fn new(rect: Rect, color: Rgba) -> Self {
        Self {
            rect,
            color,
            corner: None,
        }
    }
}

/// Lines `lines` of the last `TextSystem::shape_visible`, drawn from
/// `origin` one line height apart and cut to `clip`.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub lines: Range<usize>,
    pub origin: (f32, f32),
    pub clip: Rect,
    pub color: Rgba,
}

/// An image stretched over `rect`, its edges snapped to physical
/// pixels as a quad's are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageDraw {
    pub image: ImageId,
    pub rect: Rect,
}

/// An anti-aliased vector shape in logical pixels, its edges 1 physical
/// pixel soft. Points are not snapped to physical pixels; a stroke
/// thinner than half a physical pixel is drawn half a pixel wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// A line `width` wide with round caps.
    Segment {
        from: (f32, f32),
        to: (f32, f32),
        width: f32,
        color: Rgba,
    },
    /// A cubic Bézier `width` wide with round caps.
    Curve {
        from: (f32, f32),
        c1: (f32, f32),
        c2: (f32, f32),
        to: (f32, f32),
        width: f32,
        color: Rgba,
    },
    /// A disc, or with `ring` a circle stroked that wide, centered on
    /// `radius`.
    Circle {
        center: (f32, f32),
        radius: f32,
        ring: Option<f32>,
        color: Rgba,
    },
    /// A filled rectangle with corners rounded by `radius`, at most half
    /// its shorter side.
    RoundBox {
        rect: Rect,
        radius: f32,
        color: Rgba,
    },
}

/// Quads blended in order over `color`, drawn without blending as the
/// pixels that blending gives, only where a quad lies. `color` must be
/// what lies under the quads when their layer is drawn: the scene's
/// background where no earlier layer or quad draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Base {
    pub color: Rgba,
    pub quads: Vec<Quad>,
}

/// Drawn in field order: `base`, then `under`, then `images`, then
/// `shapes`, then `text`, then `over`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
    pub base: Base,
    pub under: Vec<Quad>,
    pub images: Vec<ImageDraw>,
    pub shapes: Vec<Shape>,
    pub text: Vec<TextRun>,
    pub over: Vec<Quad>,
}

/// One frame in logical pixels; later layers cover earlier ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub background: Rgba,
    pub layers: Vec<Layer>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn srgb_to_linear_at_the_ends_and_the_knee() {
        assert!(close(srgb_to_linear(0.0), 0.0));
        assert!(close(srgb_to_linear(1.0), 1.0));
        assert!(close(srgb_to_linear(0.040_45), 0.040_45 / 12.92));
        assert!(close(srgb_to_linear(0.040_46), 0.040_46 / 12.92));
        assert!(close(srgb_to_linear(0.5), 0.214_041_14));
    }

    #[test]
    fn linear_keeps_alpha_and_raw_keeps_srgb() {
        let color = Rgba::new(255, 128, 0, 51);
        let linear = color.to_linear();
        assert!(close(linear[0], 1.0));
        assert!(close(linear[1], srgb_to_linear(128.0 / 255.0)));
        assert!(close(linear[2], 0.0));
        assert!(close(linear[3], 0.2));
        let raw = color.for_target(false);
        assert!(close(raw[1], 128.0 / 255.0));
        assert!(close(raw[3], 0.2));
    }

    #[test]
    fn premultiplied_scales_color_by_alpha() {
        let [r, g, b, a] = Rgba::new(255, 255, 0, 128).premultiplied(false);
        let alpha = 128.0 / 255.0;
        assert!(close(r, alpha) && close(g, alpha) && close(b, 0.0) && close(a, alpha));
    }

    #[test]
    fn snapping_at_whole_scales_is_exact() {
        let rect = Rect::new(3.0, 4.0, 10.0, 1.0);
        assert_eq!(rect.to_physical(1.0), [3, 4, 13, 5]);
        assert_eq!(rect.to_physical(2.0), [6, 8, 26, 10]);
    }

    #[test]
    fn snapping_at_fractional_scales_rounds_each_edge() {
        let rect = Rect::new(1.0, 1.0, 1.0, 3.0);
        assert_eq!(rect.to_physical(1.25), [1, 1, 3, 5]);
        assert_eq!(rect.to_physical(1.5), [2, 2, 3, 6]);
    }

    #[test]
    fn adjacent_rects_share_an_edge() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for x in 0..20u8 {
                let x = f32::from(x) * 0.7;
                let left = Rect::new(x, 0.0, 3.3, 1.0).to_physical(scale);
                let right = Rect::new(x + 3.3, 0.0, 2.0, 1.0).to_physical(scale);
                assert_eq!(left[2], right[0], "scale {scale}, x {x}");
            }
        }
    }

    #[test]
    fn sub_pixel_rect_collapses() {
        let edges = Rect::new(2.0, 2.0, 0.2, 5.0).to_physical(1.0);
        assert!(is_empty(edges));
        assert!(is_empty(Rect::new(0.0, 0.0, -4.0, 5.0).to_physical(1.0)));
        assert!(!is_empty(Rect::new(2.0, 2.0, 1.0, 1.0).to_physical(1.0)));
    }

    #[test]
    fn negative_origin_snaps_too() {
        assert_eq!(
            Rect::new(-2.5, -1.0, 4.0, 2.0).to_physical(2.0),
            [-5, -2, 3, 2]
        );
    }
}

use std::f64::consts::PI;

use crate::image::Image;
use crate::scene::srgb_to_linear;

const LOBES: f64 = 3.0;

/// The weights of one output pixel: the first source pixel it reads and
/// one weight per source pixel from there, summing to one.
struct Taps {
    first: usize,
    weights: Vec<f32>,
}

/// `image` resampled to `width` × `height` (a zero side counts as one)
/// by a separable Lanczos3 filter, widened by the shrink factor when
/// downscaling, on premultiplied linear light; results are clamped so
/// the filter's overshoot leaves no halo on transparent edges.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn resize(image: &Image, width: u32, height: u32) -> Image {
    let (width, height) = (width.max(1), height.max(1));
    if (width, height) == (image.width(), image.height()) {
        return image.clone();
    }
    let decode: Vec<f32> = (0..=255u8)
        .map(|c| srgb_to_linear(f32::from(c) / 255.0))
        .collect();
    let texels: Vec<[f32; 4]> = image
        .pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| {
            let a = f32::from(a) / 255.0;
            [
                decode[usize::from(r)] * a,
                decode[usize::from(g)] * a,
                decode[usize::from(b)] * a,
                a,
            ]
        })
        .collect();
    let (from_width, from_height) = (image.width() as usize, image.height() as usize);
    let (to_width, to_height) = (width as usize, height as usize);
    let columns = taps(image.width(), width);
    let mut across = Vec::with_capacity(to_width * from_height);
    for row in texels.chunks_exact(from_width) {
        for column in &columns {
            across.push(weighted(column, |j| row[j]));
        }
    }
    let rows = taps(image.height(), height);
    let mut pixels = Vec::with_capacity(to_width * to_height * 4);
    for row in &rows {
        for x in 0..to_width {
            pixels.extend(straight(weighted(row, |j| across[j * to_width + x])));
        }
    }
    Image::new(width, height, pixels).unwrap_or_else(|| image.clone())
}

fn weighted(taps: &Taps, texel: impl Fn(usize) -> [f32; 4]) -> [f32; 4] {
    let mut sum = [0.0f32; 4];
    for (n, &weight) in taps.weights.iter().enumerate() {
        for (total, value) in sum.iter_mut().zip(texel(taps.first + n)) {
            *total += value * weight;
        }
    }
    sum
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn taps(from: u32, to: u32) -> Vec<Taps> {
    let ratio = f64::from(from) / f64::from(to);
    let scale = ratio.max(1.0);
    let support = LOBES * scale;
    (0..to)
        .map(|n| {
            let center = (f64::from(n) + 0.5) * ratio;
            let first = (center - support).floor().max(0.0) as usize;
            let end = ((center + support).ceil() as usize).min(from as usize);
            #[allow(clippy::cast_precision_loss)]
            let raw: Vec<f64> = (first..end)
                .map(|j| lanczos((j as f64 + 0.5 - center) / scale))
                .collect();
            let sum: f64 = raw.iter().sum();
            Taps {
                first,
                weights: raw.iter().map(|w| (w / sum) as f32).collect(),
            }
        })
        .collect()
}

fn lanczos(x: f64) -> f64 {
    if x.abs() >= LOBES {
        0.0
    } else {
        sinc(x) * sinc(x / LOBES)
    }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        let p = PI * x;
        p.sin() / p
    }
}

/// A premultiplied linear texel clamped to `[0, alpha]`, as straight
/// sRGB bytes.
fn straight([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    let a = a.clamp(0.0, 1.0);
    if a <= 0.0 {
        return [0; 4];
    }
    let color = |c: f32| encode(c.clamp(0.0, a) / a);
    [color(r), color(g), color(b), byte(a)]
}

fn encode(c: f32) -> u8 {
    byte(if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    })
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn byte(value: f32) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Image {
        let pixels = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| pixel(x, y))
            .collect();
        Image::new(width, height, pixels).unwrap_or_else(|| panic!("bad image"))
    }

    fn pixels(image: &Image) -> &[[u8; 4]] {
        image.pixels().as_chunks::<4>().0
    }

    fn near(a: u8, b: u8) -> bool {
        a.abs_diff(b) <= 1
    }

    #[test]
    fn the_output_has_the_asked_size() {
        let source = image(10, 7, |_, _| [1, 2, 3, 255]);
        let out = resize(&source, 4, 13);
        assert_eq!((out.width(), out.height()), (4, 13));
        assert_eq!(out.pixels().len(), 4 * 13 * 4);
        let out = resize(&source, 0, 0);
        assert_eq!((out.width(), out.height()), (1, 1));
    }

    #[test]
    fn the_same_size_is_the_input() {
        let source = image(5, 3, |x, y| {
            [
                u8::try_from(x * 40).unwrap_or(0),
                u8::try_from(y * 70).unwrap_or(0),
                9,
                200,
            ]
        });
        assert_eq!(resize(&source, 5, 3), source);
    }

    #[test]
    fn a_flat_color_stays_flat() {
        let color = [200, 90, 30, 128];
        let source = image(17, 11, |_, _| color);
        for (width, height) in [(5, 4), (40, 30), (17, 3)] {
            let out = resize(&source, width, height);
            for pixel in pixels(&out) {
                assert!(
                    pixel.iter().zip(color).all(|(&a, b)| near(a, b)),
                    "{pixel:?} at {width}x{height}"
                );
            }
        }
    }

    #[test]
    fn a_transparent_edge_keeps_its_color() {
        let source = image(
            12,
            4,
            |x, _| if x < 6 { [40, 180, 220, 255] } else { [0; 4] },
        );
        let out = resize(&source, 5, 2);
        let edge: Vec<_> = pixels(&out)
            .iter()
            .filter(|pixel| pixel[3] > 0 && pixel[3] < 255)
            .collect();
        assert_ne!(edge.len(), 0);
        for pixel in edge {
            assert!(
                near(pixel[0], 40) && near(pixel[1], 180) && near(pixel[2], 220),
                "{pixel:?}"
            );
        }
    }

    #[test]
    fn upscaling_keeps_the_ends() {
        let source = image(12, 1, |x, _| if x < 6 { [0, 0, 0, 255] } else { [255; 4] });
        let out = resize(&source, 48, 3);
        assert_eq!((out.width(), out.height()), (48, 3));
        let row = &pixels(&out)[..48];
        assert_eq!(row[0], [0, 0, 0, 255]);
        assert_eq!(row[47], [255; 4]);
        assert!(row[20..28].windows(2).any(|pair| pair[0][0] < pair[1][0]));
    }

    #[test]
    fn a_thin_line_stays_visible_when_shrunk() {
        let source = image(
            30,
            30,
            |x, _| {
                if x == 15 { [255; 4] } else { [0, 0, 0, 255] }
            },
        );
        let out = resize(&source, 10, 10);
        let brightest = pixels(&out)[..10].iter().map(|pixel| pixel[0]).max();
        assert!(brightest.is_some_and(|value| value > 100), "{brightest:?}");
    }

    #[test]
    fn a_hard_edge_rings_into_range() {
        let source = image(48, 2, |x, _| if x < 24 { [0, 0, 0, 255] } else { [255; 4] });
        let out = resize(&source, 7, 1);
        let row = pixels(&out);
        assert!(row.iter().all(|pixel| pixel[3] == 255));
        assert_eq!(row[0], [0, 0, 0, 255]);
        assert_eq!(row[6], [255; 4]);
    }
}

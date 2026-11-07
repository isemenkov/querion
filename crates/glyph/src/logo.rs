//! The dashboard's logo: decoded on a worker the first time the
//! dashboard shows, held by the renderer while it shows, dropped once it
//! closes.

use std::io::Cursor;

use glyph_render::{Image, ImageId};

/// `assets/glyph_logo_on_dark.png` scaled to 512 px high (see `render.md`).
const LOGO: &[u8] = include_bytes!("../assets/logo.png");

/// The compiled-in logo as sRGB RGBA.
pub(crate) fn builtin() -> Result<Image, String> {
    decode(LOGO)
}

/// A PNG of any color type as 8-bit RGBA.
pub(crate) fn decode(bytes: &[u8]) -> Result<Image, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|err| err.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "the image is too large".to_owned())?;
    let mut pixels = vec![0; size];
    let info = reader
        .next_frame(&mut pixels)
        .map_err(|err| err.to_string())?;
    pixels.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => pixels,
        png::ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[l, a]| [l, l, l, a])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&l| [l, l, l, 255]).collect(),
        png::ColorType::Indexed => return Err("the palette was not expanded".to_owned()),
    };
    Image::new(info.width, info.height, rgba).ok_or_else(|| "the image has no pixels".to_owned())
}

/// Where the logo is.
#[derive(Debug, Default)]
pub(crate) enum Logo {
    #[default]
    Idle,
    Decoding,
    Decoded(Image),
    Held(ImageId),
    /// Decoding failed; the dashboard shows without it from now on.
    Failed,
}

/// What the binary does next for the logo.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Nothing,
    Decode,
    Upload(Image),
    Remove(ImageId),
}

impl Logo {
    /// The next step while the dashboard is `shown` or not.
    pub(crate) fn step(&mut self, shown: bool) -> Step {
        match (std::mem::take(self), shown) {
            (Self::Idle, true) => {
                *self = Self::Decoding;
                Step::Decode
            }
            (Self::Decoded(image), true) => Step::Upload(image),
            (Self::Held(image), false) => Step::Remove(image),
            (Self::Decoded(_) | Self::Idle, false) => Step::Nothing,
            (state @ (Self::Decoding | Self::Held(_) | Self::Failed), _) => {
                *self = state;
                Step::Nothing
            }
        }
    }

    /// The decode's result; a failure is logged once.
    pub(crate) fn decoded(&mut self, result: Result<Image, String>) {
        *self = match result {
            Ok(image) => Self::Decoded(image),
            Err(message) => {
                log::warn!("cannot decode the logo: {message}");
                Self::Failed
            }
        };
    }

    pub(crate) fn uploaded(&mut self, image: ImageId) {
        *self = Self::Held(image);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> Image {
        Image::new(1, 1, vec![1, 2, 3, 4]).unwrap_or_else(|| panic!("bad image"))
    }

    #[test]
    fn the_builtin_logo_is_512_pixels_high() {
        let image = builtin().unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(image.height(), 512);
        assert!((480..=500).contains(&image.width()), "{}", image.width());
        assert!(LOGO.len() < 200 * 1024);
        let pixels = image.pixels().as_chunks::<4>().0;
        assert!(pixels.iter().any(|pixel| pixel[3] == 0));
        assert!(pixels.iter().any(|pixel| pixel[3] == 255));
    }

    #[test]
    fn a_broken_png_is_an_error() {
        assert!(decode(b"not a png").is_err());
        assert!(decode(&LOGO[..LOGO.len() / 2]).is_err());
    }

    #[test]
    fn decoding_starts_once_shown_and_the_image_is_uploaded() {
        let mut logo = Logo::default();
        assert_eq!(logo.step(false), Step::Nothing);
        assert_eq!(logo.step(true), Step::Decode);
        assert_eq!(logo.step(true), Step::Nothing);
        logo.decoded(Ok(tiny()));
        assert_eq!(logo.step(true), Step::Upload(tiny()));
        assert!(matches!(logo, Logo::Idle));
    }

    #[test]
    fn closing_removes_the_texture_and_showing_again_decodes_again() {
        let mut logo = Logo::default();
        assert_eq!(logo.step(true), Step::Decode);
        logo.decoded(Ok(tiny()));
        let Step::Upload(_) = logo.step(true) else {
            panic!("no upload");
        };
        let gpu = glyph_render::Gpu::offscreen();
        let Ok(gpu) = gpu else {
            return;
        };
        let mut renderer = glyph_render::Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
        let id = renderer.add_image(&gpu, &tiny());
        logo.uploaded(id);
        assert_eq!(logo.step(true), Step::Nothing);
        assert_eq!(logo.step(false), Step::Remove(id));
        assert_eq!(logo.step(true), Step::Decode);
    }

    #[test]
    fn a_decode_landing_after_the_dashboard_closed_is_dropped() {
        let mut logo = Logo::default();
        logo.step(true);
        logo.decoded(Ok(tiny()));
        assert_eq!(logo.step(false), Step::Nothing);
        assert!(matches!(logo, Logo::Idle));
    }

    #[test]
    fn a_failed_decode_is_not_tried_again() {
        let mut logo = Logo::default();
        logo.step(true);
        logo.decoded(Err("broken".to_owned()));
        assert_eq!(logo.step(true), Step::Nothing);
        assert_eq!(logo.step(false), Step::Nothing);
        assert!(matches!(logo, Logo::Failed));
    }
}

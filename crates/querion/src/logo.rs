//! The dashboard's logo: decoded on a worker the first time the
//! dashboard shows, resized on a worker to the pixels the dashboard
//! covers, held by the renderer while it shows, dropped once it closes.

use std::io::Cursor;
use std::sync::Arc;

use querion_render::{Image, ImageId};

/// `assets/querion_logo_on_dark.png` (see `render.md`).
const LOGO: &[u8] = include_bytes!("../../../assets/querion_logo_on_dark.png");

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
    Ready(Ready),
    /// Decoding failed; the dashboard shows without it from now on.
    Failed,
}

/// The decoded art and the copies made of it while the dashboard shows.
#[derive(Debug)]
pub(crate) struct Ready {
    source: Arc<Image>,
    /// The copy the renderer holds.
    held: Option<ImageId>,
    /// The size a worker is resizing the art to.
    resizing: Option<(u32, u32)>,
    /// A copy resized for the size wanted last, not uploaded yet.
    done: Option<Image>,
    /// The size the dashboard covered at the last step.
    wanted: Option<(u32, u32)>,
    /// A resize failed; the held copy stays as it is from now on.
    stuck: bool,
}

/// What the binary does next for the logo.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Nothing,
    Decode,
    Resize(Arc<Image>, (u32, u32)),
    Upload(Image),
    Remove(ImageId),
}

impl Logo {
    /// The next step while the dashboard is `shown` or not, covering
    /// `wanted` physical pixels.
    pub(crate) fn step(&mut self, shown: bool, wanted: Option<(u32, u32)>) -> Step {
        match (std::mem::take(self), shown) {
            (Self::Idle, true) => {
                *self = Self::Decoding;
                Step::Decode
            }
            (Self::Ready(ready), false) => ready.held.map_or(Step::Nothing, Step::Remove),
            (Self::Ready(mut ready), true) => {
                let step = ready.step(wanted);
                *self = Self::Ready(ready);
                step
            }
            (Self::Idle, false) => Step::Nothing,
            (state @ (Self::Decoding | Self::Failed), _) => {
                *self = state;
                Step::Nothing
            }
        }
    }

    /// The art's size once decoded.
    pub(crate) fn source_size(&self) -> Option<(u32, u32)> {
        match self {
            Self::Ready(ready) => Some((ready.source.width(), ready.source.height())),
            Self::Idle | Self::Decoding | Self::Failed => None,
        }
    }

    /// The decode's result; a failure is logged once. One landing after
    /// the dashboard closed is dropped.
    pub(crate) fn decoded(&mut self, result: Result<Image, String>) {
        if !matches!(self, Self::Decoding) {
            return;
        }
        *self = match result {
            Ok(image) => Self::Ready(Ready {
                source: Arc::new(image),
                held: None,
                resizing: None,
                done: None,
                wanted: None,
                stuck: false,
            }),
            Err(message) => {
                log::warn!("cannot decode the logo: {message}");
                Self::Failed
            }
        };
    }

    /// A resize to `size` finished; a copy no longer wanted is dropped,
    /// a failure is logged once and not tried again.
    pub(crate) fn resized(&mut self, size: (u32, u32), result: Result<Image, String>) {
        let Self::Ready(ready) = self else {
            return;
        };
        if ready.resizing != Some(size) {
            return;
        }
        ready.resizing = None;
        match result {
            Ok(image) if ready.wanted == Some(size) => ready.done = Some(image),
            Ok(_) => {}
            Err(message) => {
                log::warn!("cannot resize the logo: {message}");
                ready.stuck = true;
            }
        }
    }

    /// The renderer holds `image`; returns the copy it replaces.
    pub(crate) fn uploaded(&mut self, image: ImageId) -> Option<ImageId> {
        match self {
            Self::Ready(ready) => ready.held.replace(image),
            Self::Idle | Self::Decoding | Self::Failed => Some(image),
        }
    }
}

impl Ready {
    fn step(&mut self, wanted: Option<(u32, u32)>) -> Step {
        self.wanted = wanted;
        let Some(size) = wanted else {
            return Step::Nothing;
        };
        if let Some(image) = self.done.take()
            && (image.width(), image.height()) == size
        {
            return Step::Upload(image);
        }
        let held = self.held.map(ImageId::size);
        if self.stuck || held == Some(size) || self.resizing.is_some() {
            return Step::Nothing;
        }
        self.resizing = Some(size);
        Step::Resize(Arc::clone(&self.source), size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> Image {
        Image::new(1, 1, vec![1, 2, 3, 4]).unwrap_or_else(|| panic!("bad image"))
    }

    fn sized((width, height): (u32, u32)) -> Image {
        let len = usize::try_from(width * height * 4).unwrap_or(0);
        Image::new(width, height, vec![9; len]).unwrap_or_else(|| panic!("bad image"))
    }

    /// An id the renderer hands out for an image of `size`, when a GPU
    /// adapter is there.
    fn held(size: (u32, u32)) -> Option<ImageId> {
        let gpu = querion_render::Gpu::offscreen().ok()?;
        let mut renderer = querion_render::Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
        Some(renderer.add_image(&gpu, &sized(size)))
    }

    fn ready() -> Logo {
        let mut logo = Logo::default();
        assert_eq!(logo.step(true, None), Step::Decode);
        logo.decoded(Ok(tiny()));
        logo
    }

    fn resize_to(logo: &mut Logo, size: (u32, u32)) {
        let Step::Resize(source, asked) = logo.step(true, Some(size)) else {
            panic!("no resize to {size:?}");
        };
        assert_eq!((*source).clone(), tiny());
        assert_eq!(asked, size);
    }

    #[test]
    fn the_builtin_logo_is_the_full_art() {
        let image = builtin().unwrap_or_else(|err| panic!("{err}"));
        assert_eq!((image.width(), image.height()), (1402, 1122));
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
    fn decoding_starts_once_shown_and_the_wanted_size_is_resized_to() {
        let mut logo = Logo::default();
        assert_eq!(logo.step(false, None), Step::Nothing);
        assert_eq!(logo.step(true, None), Step::Decode);
        assert_eq!(logo.step(true, None), Step::Nothing);
        assert_eq!(logo.source_size(), None);
        logo.decoded(Ok(tiny()));
        assert_eq!(logo.source_size(), Some((1, 1)));
        assert_eq!(logo.step(true, None), Step::Nothing);
        resize_to(&mut logo, (4, 5));
        assert_eq!(logo.step(true, Some((4, 5))), Step::Nothing);
        logo.resized((4, 5), Ok(sized((4, 5))));
        assert_eq!(logo.step(true, Some((4, 5))), Step::Upload(sized((4, 5))));
    }

    #[test]
    fn a_size_wanted_while_resizing_is_resized_to_after_it() {
        let mut logo = ready();
        resize_to(&mut logo, (4, 5));
        assert_eq!(logo.step(true, Some((6, 7))), Step::Nothing);
        assert_eq!(logo.step(true, Some((8, 9))), Step::Nothing);
        logo.resized((4, 5), Ok(sized((4, 5))));
        resize_to(&mut logo, (8, 9));
        logo.resized((8, 9), Ok(sized((8, 9))));
        assert_eq!(logo.step(true, Some((8, 9))), Step::Upload(sized((8, 9))));
    }

    #[test]
    fn a_copy_no_longer_wanted_is_not_uploaded() {
        let mut logo = ready();
        resize_to(&mut logo, (4, 5));
        logo.resized((4, 5), Ok(sized((4, 5))));
        resize_to(&mut logo, (6, 7));
        logo.resized((4, 5), Ok(sized((4, 5))));
        assert_eq!(logo.step(true, Some((6, 7))), Step::Nothing);
        logo.resized((6, 7), Ok(sized((6, 7))));
        assert_eq!(logo.step(true, Some((6, 7))), Step::Upload(sized((6, 7))));
    }

    #[test]
    fn the_held_size_is_not_resized_to_again() {
        let Some(id) = held((4, 5)) else {
            return;
        };
        let mut logo = ready();
        resize_to(&mut logo, (4, 5));
        logo.resized((4, 5), Ok(sized((4, 5))));
        let Step::Upload(_) = logo.step(true, Some((4, 5))) else {
            panic!("no upload");
        };
        assert_eq!(logo.uploaded(id), None);
        assert_eq!(logo.step(true, Some((4, 5))), Step::Nothing);
        resize_to(&mut logo, (6, 7));
        let Some(next) = held((6, 7)) else {
            return;
        };
        logo.resized((6, 7), Ok(sized((6, 7))));
        let Step::Upload(_) = logo.step(true, Some((6, 7))) else {
            panic!("no upload");
        };
        assert_eq!(logo.uploaded(next), Some(id));
    }

    #[test]
    fn closing_removes_the_copy_and_drops_the_art() {
        let Some(id) = held((4, 5)) else {
            return;
        };
        let mut logo = ready();
        resize_to(&mut logo, (4, 5));
        logo.resized((4, 5), Ok(sized((4, 5))));
        let Step::Upload(_) = logo.step(true, Some((4, 5))) else {
            panic!("no upload");
        };
        logo.uploaded(id);
        assert_eq!(logo.step(false, None), Step::Remove(id));
        assert!(matches!(logo, Logo::Idle));
        assert_eq!(logo.source_size(), None);
        assert_eq!(logo.step(true, None), Step::Decode);
    }

    #[test]
    fn results_landing_after_the_dashboard_closed_are_dropped() {
        let mut logo = Logo::default();
        logo.step(true, None);
        assert_eq!(logo.step(false, None), Step::Nothing);
        logo.decoded(Ok(tiny()));
        assert_eq!(logo.step(false, None), Step::Nothing);
        assert!(matches!(logo, Logo::Idle));
        let mut logo = ready();
        resize_to(&mut logo, (4, 5));
        assert_eq!(logo.step(false, None), Step::Nothing);
        logo.resized((4, 5), Ok(sized((4, 5))));
        assert!(matches!(logo, Logo::Idle));
    }

    #[test]
    fn a_failed_decode_is_not_tried_again() {
        let mut logo = Logo::default();
        logo.step(true, None);
        logo.decoded(Err("broken".to_owned()));
        assert_eq!(logo.step(true, Some((4, 5))), Step::Nothing);
        assert_eq!(logo.step(false, None), Step::Nothing);
        assert!(matches!(logo, Logo::Failed));
    }

    #[test]
    fn a_failed_resize_is_not_tried_again() {
        let mut logo = ready();
        resize_to(&mut logo, (4, 5));
        logo.resized((4, 5), Err("broken".to_owned()));
        assert_eq!(logo.step(true, Some((4, 5))), Step::Nothing);
        assert_eq!(logo.step(true, Some((6, 7))), Step::Nothing);
    }
}

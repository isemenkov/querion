use std::fmt;

use serde::Deserialize;

/// An sRGB color with straight alpha, written `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Color(pub [u8; 4]);

impl Color {
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 0xff])
    }

    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self([r, g, b, a])
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        parse(&text)
            .map(|(color, _)| color)
            .ok_or_else(|| not_a_color(&text))
    }
}

pub(crate) fn not_a_color(text: &str) -> String {
    format!("{text:?} is not a color, use #rrggbb or #rrggbbaa")
}

/// The color of `#rrggbb` or `#rrggbbaa`, and whether the alpha was
/// written.
pub(crate) fn parse(text: &str) -> Option<(Color, bool)> {
    let digits = text.strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut channels = [0xff; 4];
    for (channel, pair) in channels.iter_mut().zip(digits.as_bytes().chunks(2)) {
        *channel = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some((Color(channels), digits.len() == 8))
}

/// A connection's color: its text drawn in `rgb`, its rows and grids
/// laid over with `tint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnectionColor {
    /// Opaque.
    pub rgb: Color,
    /// `rgb` with the written alpha, or `TINT_ALPHA` without one.
    pub tint: Color,
}

impl ConnectionColor {
    /// The tint's alpha of a `#rrggbb` color, 20 %.
    pub const TINT_ALPHA: u8 = 0x33;

    /// The color of `#rrggbb` or `#rrggbbaa`, in either case.
    ///
    /// # Errors
    ///
    /// Why `text` is not one, as `databases.toml` says it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (color, alpha) = parse(text).ok_or_else(|| not_a_color(text))?;
        let [red, green, blue, written] = color.0;
        Ok(Self {
            rgb: Color::rgb(red, green, blue),
            tint: Color::rgba(
                red,
                green,
                blue,
                if alpha { written } else { Self::TINT_ALPHA },
            ),
        })
    }
}

/// `#rrggbb` when the tint is the default, else `#rrggbbaa`.
impl fmt::Display for ConnectionColor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [red, green, blue, alpha] = self.tint.0;
        write!(formatter, "#{red:02x}{green:02x}{blue:02x}")?;
        if alpha != Self::TINT_ALPHA {
            write!(formatter, "{alpha:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Color {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [red, green, blue, alpha] = self.0;
        write!(formatter, "#{red:02x}{green:02x}{blue:02x}{alpha:02x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn color(text: &str) -> Result<Color, String> {
        Color::try_from(text.to_owned())
    }

    #[test]
    fn six_digits_are_opaque() {
        assert_eq!(color("#1e1e2e"), Ok(Color([0x1e, 0x1e, 0x2e, 0xff])));
        assert_eq!(Color::rgb(1, 2, 3), Color([1, 2, 3, 0xff]));
    }

    #[test]
    fn eight_digits_carry_alpha() {
        assert_eq!(color("#9399b240"), Ok(Color([0x93, 0x99, 0xb2, 0x40])));
        assert_eq!(Color::rgba(1, 2, 3, 4), Color([1, 2, 3, 4]));
    }

    #[test]
    fn either_case_is_accepted() {
        assert_eq!(color("#ABCDEF"), color("#abcdef"));
        assert_eq!(color("#aBcDeF0a"), Ok(Color([0xab, 0xcd, 0xef, 0x0a])));
    }

    #[test]
    fn other_spellings_are_rejected() {
        for text in [
            "",
            "#",
            "1e1e2e",
            "#123",
            "#12345",
            "#1234567",
            "#123456789",
            "#12345g",
            "#1e1e2é",
            "#ééé",
            " #123456",
            "#123456 ",
            "red",
        ] {
            assert_eq!(
                color(text),
                Err(format!("{text:?} is not a color, use #rrggbb or #rrggbbaa")),
                "{text}"
            );
        }
    }

    #[test]
    fn display_is_lower_case_with_alpha() {
        assert_eq!(Color([0xAB, 0x01, 0xff, 0x40]).to_string(), "#ab01ff40");
    }

    #[test]
    fn a_connection_color_tints_at_a_fifth_without_alpha() {
        let red = ConnectionColor::parse("#FF0000").unwrap();
        assert_eq!(red.rgb, Color::rgb(0xff, 0, 0));
        assert_eq!(red.tint, Color::rgba(0xff, 0, 0, 0x33));
        assert_eq!(red.to_string(), "#ff0000");
        let faint = ConnectionColor::parse("#00ff0010").unwrap();
        assert_eq!(faint.rgb, Color::rgb(0, 0xff, 0));
        assert_eq!(faint.tint, Color::rgba(0, 0xff, 0, 0x10));
        assert_eq!(faint.to_string(), "#00ff0010");
        assert_eq!(
            ConnectionColor::parse("#aBcDeF80").unwrap().to_string(),
            "#abcdef80"
        );
        for text in ["", "red", "ff0000", "#12345", "#1234567"] {
            assert_eq!(
                ConnectionColor::parse(text),
                Err(format!("{text:?} is not a color, use #rrggbb or #rrggbbaa"))
            );
        }
    }

    proptest! {
        #[test]
        fn display_parses_back(channels in any::<[u8; 4]>()) {
            let color = Color(channels);
            prop_assert_eq!(Color::try_from(color.to_string()), Ok(color));
        }

        #[test]
        fn a_connection_color_parses_back(channels in any::<[u8; 4]>()) {
            let [red, green, blue, alpha] = channels;
            let color = ConnectionColor {
                rgb: Color::rgb(red, green, blue),
                tint: Color::rgba(red, green, blue, alpha),
            };
            prop_assert_eq!(ConnectionColor::parse(&color.to_string()), Ok(color));
        }
    }
}

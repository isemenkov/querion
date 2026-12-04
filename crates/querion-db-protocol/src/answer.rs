use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

const DIGITS: &[u8; 16] = b"0123456789abcdef";

/// A password typed in Querion: its `Debug` says nothing of it and its
/// bytes are wiped when dropped.
///
/// In a frame it is hexadecimal, since the JSON parser unescapes a string
/// with escapes into a buffer of its own, which nothing wipes.
#[derive(Clone, PartialEq, Eq)]
pub struct Answer(Zeroizing<Vec<u8>>);

impl Answer {
    #[must_use]
    pub const fn new(bytes: Zeroizing<Vec<u8>>) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn into_bytes(self) -> Zeroizing<Vec<u8>> {
        self.0
    }
}

impl fmt::Debug for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Answer(..)")
    }
}

impl Serialize for Answer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut hex = Zeroizing::new(String::with_capacity(self.0.len() * 2));
        for byte in self.0.iter() {
            for digit in [byte >> 4, byte & 0xf] {
                hex.push(char::from(DIGITS[usize::from(digit)]));
            }
        }
        serializer.serialize_str(&hex)
    }
}

impl<'de> Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Hex;

        impl Visitor<'_> for Hex {
            type Value = Answer;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an answer")
            }

            fn visit_str<E: de::Error>(self, hex: &str) -> Result<Answer, E> {
                let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
                let mut bytes = Zeroizing::new(Vec::with_capacity(pairs.len()));
                for &[high, low] in pairs {
                    match (digit(high), digit(low)) {
                        (Some(high), Some(low)) => bytes.push(high << 4 | low),
                        _ => return Err(E::custom("not an answer")),
                    }
                }
                if rest.is_empty() {
                    Ok(Answer(bytes))
                } else {
                    Err(E::custom("not an answer"))
                }
            }
        }

        deserializer.deserialize_str(Hex)
    }
}

const fn digit(hex: u8) -> Option<u8> {
    match hex {
        b'0'..=b'9' => Some(hex - b'0'),
        b'a'..=b'f' => Some(hex - b'a' + 10),
        _ => None,
    }
}

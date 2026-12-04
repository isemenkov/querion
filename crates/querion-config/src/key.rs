use std::borrow::Borrow;
use std::error::Error;
use std::fmt;
use std::ops::BitOr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyCode {
    /// The character the key produces with the layout and Shift applied;
    /// `' '` is spelled `space`.
    Char(char),
    Esc,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// 1 to 24.
    F(u8),
}

const NAMED: [(&str, KeyCode); 15] = [
    ("esc", KeyCode::Esc),
    ("ret", KeyCode::Enter),
    ("tab", KeyCode::Tab),
    ("backspace", KeyCode::Backspace),
    ("del", KeyCode::Delete),
    ("ins", KeyCode::Insert),
    ("space", KeyCode::Char(' ')),
    ("left", KeyCode::Left),
    ("right", KeyCode::Right),
    ("up", KeyCode::Up),
    ("down", KeyCode::Down),
    ("home", KeyCode::Home),
    ("end", KeyCode::End),
    ("pageup", KeyCode::PageUp),
    ("pagedown", KeyCode::PageDown),
];

pub const MAX_F: u8 = 24;

impl KeyCode {
    /// Every key but a character, `space` included, has a name.
    #[must_use]
    pub const fn is_named(self) -> bool {
        !matches!(self, Self::Char(c) if c != ' ')
    }

    fn parse(text: &str) -> Option<Self> {
        if let Some((_, code)) = NAMED.iter().find(|(name, _)| *name == text) {
            return Some(*code);
        }
        if let Some(number) = text.strip_prefix('f')
            && let Ok(n) = number.parse::<u8>()
            && (1..=MAX_F).contains(&n)
            && number == n.to_string()
        {
            return Some(Self::F(n));
        }
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_whitespace() && !c.is_control() => Some(Self::Char(c)),
            _ => None,
        }
    }
}

impl fmt::Display for KeyCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Char(' ') => f.write_str("space"),
            Self::Char(c) => write!(f, "{c}"),
            Self::F(n) => write!(f, "f{n}"),
            code => {
                let name = NAMED
                    .iter()
                    .find(|(_, named)| named == code)
                    .map_or("?", |(name, _)| *name);
                f.write_str(name)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const CTRL: Self = Self(1);
    pub const ALT: Self = Self(2);
    pub const SHIFT: Self = Self(4);

    const ORDER: [(Self, char); 3] = [(Self::CTRL, 'C'), (Self::ALT, 'A'), (Self::SHIFT, 'S')];

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for Modifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// One key press: a logical key and the modifiers held. Shift goes only
/// with named keys; for characters it is part of the character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub code: KeyCode,
    pub mods: Modifiers,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyError {
    Empty,
    UnknownKey(String),
    MissingKey(String),
    RepeatedModifier(String),
    ShiftWithChar { key: String, shifted: Option<char> },
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty key"),
            Self::UnknownKey(text) => write!(f, "{text} is not a key"),
            Self::MissingKey(text) => write!(f, "{text} has no key after the modifiers"),
            Self::RepeatedModifier(text) => write!(f, "{text} repeats a modifier"),
            Self::ShiftWithChar {
                key,
                shifted: Some(shifted),
            } => write!(
                f,
                "{key}: S- goes only with named keys, write the character it types ({shifted})"
            ),
            Self::ShiftWithChar { key, shifted: None } => write!(
                f,
                "{key}: S- goes only with named keys, write the character it types"
            ),
        }
    }
}

impl Error for KeyError {}

impl Key {
    #[must_use]
    pub const fn new(code: KeyCode, mods: Modifiers) -> Self {
        Self { code, mods }
    }

    /// Modifiers `C-`, `A-`, `S-` in any order, then the key.
    ///
    /// # Errors
    ///
    /// When the text is not one key in that notation.
    pub fn parse(text: &str) -> Result<Self, KeyError> {
        if text.is_empty() {
            return Err(KeyError::Empty);
        }
        let mut mods = Modifiers::NONE;
        let mut rest = text;
        while let Some((modifier, tail)) = split_modifier(rest) {
            if tail.is_empty() {
                return Err(KeyError::MissingKey(text.to_owned()));
            }
            if mods.contains(modifier) {
                return Err(KeyError::RepeatedModifier(text.to_owned()));
            }
            mods = mods | modifier;
            rest = tail;
        }
        let code = KeyCode::parse(rest).ok_or_else(|| KeyError::UnknownKey(text.to_owned()))?;
        if mods.contains(Modifiers::SHIFT) && !code.is_named() {
            let shifted = match code {
                KeyCode::Char(c) => {
                    let mut upper = c.to_uppercase();
                    match (upper.next(), upper.next()) {
                        (Some(u), None) if u != c => Some(u),
                        _ => None,
                    }
                }
                _ => None,
            };
            return Err(KeyError::ShiftWithChar {
                key: text.to_owned(),
                shifted,
            });
        }
        Ok(Self { code, mods })
    }
}

fn split_modifier(text: &str) -> Option<(Modifiers, &str)> {
    let mut chars = text.chars();
    let letter = chars.next()?;
    if chars.next() != Some('-') {
        return None;
    }
    Modifiers::ORDER
        .iter()
        .find(|(_, name)| *name == letter)
        .map(|(modifier, _)| (*modifier, &text[2..]))
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (modifier, name) in Modifiers::ORDER {
            if self.mods.contains(modifier) {
                write!(f, "{name}-")?;
            }
        }
        write!(f, "{}", self.code)
    }
}

/// Keys pressed one after another, spelled separated by single spaces.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeySequence(Vec<Key>);

impl KeySequence {
    /// # Errors
    ///
    /// The first key that does not parse; an empty text or a doubled,
    /// leading or trailing space is `KeyError::Empty`.
    pub fn parse(text: &str) -> Result<Self, KeyError> {
        text.split(' ')
            .map(Key::parse)
            .collect::<Result<_, _>>()
            .map(Self)
    }

    #[must_use]
    pub fn keys(&self) -> &[Key] {
        &self.0
    }

    #[must_use]
    pub fn starts_with(&self, prefix: &[Key]) -> bool {
        self.0.starts_with(prefix)
    }
}

impl From<Vec<Key>> for KeySequence {
    fn from(keys: Vec<Key>) -> Self {
        Self(keys)
    }
}

impl Borrow<[Key]> for KeySequence {
    fn borrow(&self) -> &[Key] {
        &self.0
    }
}

impl fmt::Display for KeySequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, key) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{key}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn key(code: KeyCode, mods: Modifiers) -> Key {
        Key::new(code, mods)
    }

    fn plain(c: char) -> Key {
        key(KeyCode::Char(c), Modifiers::NONE)
    }

    #[test]
    fn every_named_key_parses_and_prints() {
        for (name, code) in NAMED {
            assert_eq!(Key::parse(name), Ok(key(code, Modifiers::NONE)), "{name}");
            assert_eq!(key(code, Modifiers::NONE).to_string(), name);
        }
        for n in 1..=MAX_F {
            let name = format!("f{n}");
            assert_eq!(Key::parse(&name), Ok(key(KeyCode::F(n), Modifiers::NONE)));
            assert_eq!(key(KeyCode::F(n), Modifiers::NONE).to_string(), name);
        }
    }

    #[test]
    fn modifier_sets_combine() {
        assert!(Modifiers::NONE.is_empty());
        assert!(!Modifiers::CTRL.is_empty());
        assert!(!(Modifiers::ALT | Modifiers::SHIFT).is_empty());
        assert_eq!(Modifiers::SHIFT | Modifiers::SHIFT, Modifiers::SHIFT);
        let all = Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(all | Modifiers::ALT, all);
        assert_eq!(Modifiers::NONE | Modifiers::NONE, Modifiers::NONE);
    }

    #[test]
    fn chars_are_keys() {
        for c in ['a', 'A', '$', 'é', '-', 'f', 'C', 'S', '0'] {
            assert_eq!(Key::parse(&c.to_string()), Ok(plain(c)), "{c}");
            assert_eq!(plain(c).to_string(), c.to_string());
        }
    }

    #[test]
    fn modifiers_parse_in_any_order_and_print_in_one() {
        let ctrl_alt_x = key(KeyCode::Char('x'), Modifiers::CTRL | Modifiers::ALT);
        assert_eq!(Key::parse("C-A-x"), Ok(ctrl_alt_x));
        assert_eq!(Key::parse("A-C-x"), Ok(ctrl_alt_x));
        assert_eq!(ctrl_alt_x.to_string(), "C-A-x");
        assert_eq!(
            Key::parse("C-x"),
            Ok(key(KeyCode::Char('x'), Modifiers::CTRL))
        );
        assert_eq!(
            Key::parse("C--"),
            Ok(key(KeyCode::Char('-'), Modifiers::CTRL))
        );
        assert_eq!(
            Key::parse("C-A"),
            Ok(key(KeyCode::Char('A'), Modifiers::CTRL))
        );
        let shift_tab = key(KeyCode::Tab, Modifiers::SHIFT);
        assert_eq!(Key::parse("S-tab"), Ok(shift_tab));
        assert_eq!(shift_tab.to_string(), "S-tab");
        let all = key(
            KeyCode::Left,
            Modifiers::SHIFT | Modifiers::ALT | Modifiers::CTRL,
        );
        assert_eq!(Key::parse("S-A-C-left"), Ok(all));
        assert_eq!(all.to_string(), "C-A-S-left");
        assert_eq!(
            Key::parse("S-space"),
            Ok(key(KeyCode::Char(' '), Modifiers::SHIFT))
        );
    }

    #[test]
    fn bad_keys_are_errors() {
        assert_eq!(Key::parse(""), Err(KeyError::Empty));
        assert_eq!(Key::parse("C-"), Err(KeyError::MissingKey("C-".into())));
        assert_eq!(Key::parse("C-A-"), Err(KeyError::MissingKey("C-A-".into())));
        assert_eq!(Key::parse("X-a"), Err(KeyError::UnknownKey("X-a".into())));
        assert_eq!(Key::parse("foo"), Err(KeyError::UnknownKey("foo".into())));
        assert_eq!(Key::parse("Esc"), Err(KeyError::UnknownKey("Esc".into())));
        assert_eq!(Key::parse(" "), Err(KeyError::UnknownKey(" ".into())));
        assert_eq!(Key::parse("\t"), Err(KeyError::UnknownKey("\t".into())));
        for bad in ["f0", "f25", "f01", "f-1"] {
            assert_eq!(Key::parse(bad), Err(KeyError::UnknownKey(bad.into())));
        }
        assert_eq!(
            Key::parse("C-C-a"),
            Err(KeyError::RepeatedModifier("C-C-a".into()))
        );
        assert_eq!(
            Key::parse("S-a"),
            Err(KeyError::ShiftWithChar {
                key: "S-a".into(),
                shifted: Some('A')
            })
        );
        assert_eq!(
            Key::parse("C-S-1"),
            Err(KeyError::ShiftWithChar {
                key: "C-S-1".into(),
                shifted: None
            })
        );
    }

    #[test]
    fn errors_say_what_is_wrong() {
        let cases = [
            ("", "empty key"),
            ("foo", "foo is not a key"),
            ("C-", "C- has no key after the modifiers"),
            ("C-C-a", "C-C-a repeats a modifier"),
            (
                "S-a",
                "S-a: S- goes only with named keys, write the character it types (A)",
            ),
            (
                "S-1",
                "S-1: S- goes only with named keys, write the character it types",
            ),
        ];
        for (text, message) in cases {
            assert_eq!(
                Key::parse(text).map_err(|e| e.to_string()),
                Err(message.to_owned())
            );
        }
    }

    #[test]
    fn sequences_split_on_single_spaces() {
        let gh = KeySequence::parse("g h");
        assert_eq!(gh, Ok(KeySequence::from(vec![plain('g'), plain('h')])));
        assert_eq!(gh.map(|s| s.to_string()), Ok("g h".to_owned()));
        assert_eq!(
            KeySequence::parse("space C-w"),
            Ok(KeySequence::from(vec![
                plain(' '),
                key(KeyCode::Char('w'), Modifiers::CTRL)
            ]))
        );
        for bad in ["", "g  h", " g", "g "] {
            assert_eq!(KeySequence::parse(bad), Err(KeyError::Empty), "{bad:?}");
        }
        assert_eq!(
            KeySequence::parse("g S-h"),
            Err(KeyError::ShiftWithChar {
                key: "S-h".into(),
                shifted: Some('H')
            })
        );
    }

    #[test]
    fn prefix_and_borrow() {
        let seq = KeySequence::from(vec![plain('g'), plain('h')]);
        assert!(seq.starts_with(&[plain('g')]));
        assert!(seq.starts_with(&[]));
        assert!(!seq.starts_with(&[plain('h')]));
        let slice: &[Key] = seq.borrow();
        assert_eq!(slice, seq.keys());
    }

    fn any_code() -> impl Strategy<Value = KeyCode> {
        prop_oneof![
            proptest::sample::select(NAMED.map(|(_, code)| code).to_vec()),
            (1..=MAX_F).prop_map(KeyCode::F),
            any::<char>()
                .prop_filter("printable", |c| !c.is_whitespace() && !c.is_control())
                .prop_map(KeyCode::Char),
        ]
    }

    fn any_key() -> impl Strategy<Value = Key> {
        (any_code(), 0u8..8).prop_map(|(code, bits)| {
            let mut mods = Modifiers(bits);
            if !code.is_named() {
                mods = Modifiers(bits & !Modifiers::SHIFT.0);
            }
            Key::new(code, mods)
        })
    }

    proptest! {
        #[test]
        fn print_then_parse_is_identity(keys in proptest::collection::vec(any_key(), 1..5)) {
            let seq = KeySequence::from(keys);
            prop_assert_eq!(KeySequence::parse(&seq.to_string()), Ok(seq));
        }
    }
}

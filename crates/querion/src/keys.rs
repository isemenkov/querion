use querion_config::{Key, KeyCode, Modifiers};
use querion_editor::KeyPress;
use winit::keyboard::{self as wk, ModifiersState, NamedKey, PhysicalKey};

/// A key event from the window as the keymap sees it: characters with
/// Shift folded in, named keys with `S-`; `None` for keys the notation
/// has no name for, dead keys and anything with Super held.
pub(crate) fn press(
    logical: &wk::Key,
    physical: PhysicalKey,
    text: Option<&str>,
    state: ModifiersState,
) -> Option<KeyPress> {
    if state.super_key() {
        return None;
    }
    let mut mods = Modifiers::NONE;
    if state.control_key() {
        mods = mods | Modifiers::CTRL;
    }
    if state.alt_key() {
        mods = mods | Modifiers::ALT;
    }
    let shift = state.shift_key();
    let code = match logical {
        wk::Key::Character(chars) => {
            let mut chars = chars.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => KeyCode::Char(c),
                _ => return None,
            }
        }
        wk::Key::Named(named) => named_code(*named)?,
        wk::Key::Dead(_) | wk::Key::Unidentified(_) => return None,
    };
    let key = if code.is_named() && shift {
        Key::new(code, mods | Modifiers::SHIFT)
    } else {
        Key::new(code, mods)
    };
    let fallback = match code {
        KeyCode::Char(c) if !c.is_ascii() => {
            us_char(physical, shift).map(|us| Key::new(KeyCode::Char(us), mods))
        }
        _ => None,
    };
    Some(KeyPress {
        key,
        fallback,
        text: text.map(str::to_owned),
    })
}

fn named_code(named: NamedKey) -> Option<KeyCode> {
    let code = match named {
        NamedKey::Space => KeyCode::Char(' '),
        NamedKey::Escape => KeyCode::Esc,
        NamedKey::Enter => KeyCode::Enter,
        NamedKey::Tab => KeyCode::Tab,
        NamedKey::Backspace => KeyCode::Backspace,
        NamedKey::Delete => KeyCode::Delete,
        NamedKey::Insert => KeyCode::Insert,
        NamedKey::ArrowLeft => KeyCode::Left,
        NamedKey::ArrowRight => KeyCode::Right,
        NamedKey::ArrowUp => KeyCode::Up,
        NamedKey::ArrowDown => KeyCode::Down,
        NamedKey::Home => KeyCode::Home,
        NamedKey::End => KeyCode::End,
        NamedKey::PageUp => KeyCode::PageUp,
        NamedKey::PageDown => KeyCode::PageDown,
        NamedKey::F1 => KeyCode::F(1),
        NamedKey::F2 => KeyCode::F(2),
        NamedKey::F3 => KeyCode::F(3),
        NamedKey::F4 => KeyCode::F(4),
        NamedKey::F5 => KeyCode::F(5),
        NamedKey::F6 => KeyCode::F(6),
        NamedKey::F7 => KeyCode::F(7),
        NamedKey::F8 => KeyCode::F(8),
        NamedKey::F9 => KeyCode::F(9),
        NamedKey::F10 => KeyCode::F(10),
        NamedKey::F11 => KeyCode::F(11),
        NamedKey::F12 => KeyCode::F(12),
        NamedKey::F13 => KeyCode::F(13),
        NamedKey::F14 => KeyCode::F(14),
        NamedKey::F15 => KeyCode::F(15),
        NamedKey::F16 => KeyCode::F(16),
        NamedKey::F17 => KeyCode::F(17),
        NamedKey::F18 => KeyCode::F(18),
        NamedKey::F19 => KeyCode::F(19),
        NamedKey::F20 => KeyCode::F(20),
        NamedKey::F21 => KeyCode::F(21),
        NamedKey::F22 => KeyCode::F(22),
        NamedKey::F23 => KeyCode::F(23),
        NamedKey::F24 => KeyCode::F(24),
        _ => return None,
    };
    Some(code)
}

/// What the key at `physical` types on a US-QWERTY layout.
fn us_char(physical: PhysicalKey, shift: bool) -> Option<char> {
    let PhysicalKey::Code(code) = physical else {
        return None;
    };
    let (plain, shifted) = US
        .iter()
        .find(|(c, _, _)| *c == code)
        .map(|(_, p, s)| (*p, *s))?;
    Some(if shift { shifted } else { plain })
}

const US: [(wk::KeyCode, char, char); 47] = {
    use wk::KeyCode as K;
    [
        (K::KeyA, 'a', 'A'),
        (K::KeyB, 'b', 'B'),
        (K::KeyC, 'c', 'C'),
        (K::KeyD, 'd', 'D'),
        (K::KeyE, 'e', 'E'),
        (K::KeyF, 'f', 'F'),
        (K::KeyG, 'g', 'G'),
        (K::KeyH, 'h', 'H'),
        (K::KeyI, 'i', 'I'),
        (K::KeyJ, 'j', 'J'),
        (K::KeyK, 'k', 'K'),
        (K::KeyL, 'l', 'L'),
        (K::KeyM, 'm', 'M'),
        (K::KeyN, 'n', 'N'),
        (K::KeyO, 'o', 'O'),
        (K::KeyP, 'p', 'P'),
        (K::KeyQ, 'q', 'Q'),
        (K::KeyR, 'r', 'R'),
        (K::KeyS, 's', 'S'),
        (K::KeyT, 't', 'T'),
        (K::KeyU, 'u', 'U'),
        (K::KeyV, 'v', 'V'),
        (K::KeyW, 'w', 'W'),
        (K::KeyX, 'x', 'X'),
        (K::KeyY, 'y', 'Y'),
        (K::KeyZ, 'z', 'Z'),
        (K::Digit1, '1', '!'),
        (K::Digit2, '2', '@'),
        (K::Digit3, '3', '#'),
        (K::Digit4, '4', '$'),
        (K::Digit5, '5', '%'),
        (K::Digit6, '6', '^'),
        (K::Digit7, '7', '&'),
        (K::Digit8, '8', '*'),
        (K::Digit9, '9', '('),
        (K::Digit0, '0', ')'),
        (K::Minus, '-', '_'),
        (K::Equal, '=', '+'),
        (K::BracketLeft, '[', '{'),
        (K::BracketRight, ']', '}'),
        (K::Backslash, '\\', '|'),
        (K::Semicolon, ';', ':'),
        (K::Quote, '\'', '"'),
        (K::Backquote, '`', '~'),
        (K::Comma, ',', '<'),
        (K::Period, '.', '>'),
        (K::Slash, '/', '?'),
    ]
};

#[cfg(test)]
mod tests {
    use winit::keyboard::{KeyCode as Code, NativeKey, NativeKeyCode};

    use super::*;

    fn ch(c: &str) -> wk::Key {
        wk::Key::Character(c.into())
    }

    fn at(code: Code) -> PhysicalKey {
        PhysicalKey::Code(code)
    }

    fn key(text: &str) -> Option<Key> {
        Key::parse(text).ok()
    }

    fn mapped(logical: &wk::Key, physical: PhysicalKey, state: ModifiersState) -> Option<Key> {
        press(logical, physical, None, state).map(|press| press.key)
    }

    const NONE: ModifiersState = ModifiersState::empty();
    const SHIFT: ModifiersState = ModifiersState::SHIFT;
    const CTRL: ModifiersState = ModifiersState::CONTROL;

    #[test]
    fn characters_map_with_shift_folded_in() {
        assert_eq!(mapped(&ch("a"), at(Code::KeyA), NONE), key("a"));
        assert_eq!(mapped(&ch("A"), at(Code::KeyA), SHIFT), key("A"));
        assert_eq!(mapped(&ch(":"), at(Code::Semicolon), SHIFT), key(":"));
        assert_eq!(mapped(&ch("A"), at(Code::KeyA), SHIFT | CTRL), key("C-A"));
        assert_eq!(
            mapped(&ch("x"), at(Code::KeyX), ModifiersState::ALT),
            key("A-x")
        );
    }

    #[test]
    fn named_keys_keep_shift() {
        let tab = wk::Key::Named(NamedKey::Tab);
        assert_eq!(mapped(&tab, at(Code::Tab), SHIFT), key("S-tab"));
        assert_eq!(mapped(&tab, at(Code::Tab), NONE), key("tab"));
        let left = wk::Key::Named(NamedKey::ArrowLeft);
        assert_eq!(
            mapped(&left, at(Code::ArrowLeft), CTRL | SHIFT),
            key("C-S-left")
        );
        let f12 = wk::Key::Named(NamedKey::F12);
        assert_eq!(mapped(&f12, at(Code::F12), NONE), key("f12"));
        let esc = wk::Key::Named(NamedKey::Escape);
        assert_eq!(mapped(&esc, at(Code::Escape), NONE), key("esc"));
    }

    #[test]
    fn space_is_a_character_with_its_text() {
        let space = press(
            &wk::Key::Named(NamedKey::Space),
            at(Code::Space),
            Some(" "),
            NONE,
        );
        assert_eq!(space.as_ref().map(|p| p.key), key("space"));
        assert_eq!(space.and_then(|p| p.text), Some(" ".to_owned()));
    }

    #[test]
    fn ctrl_space_is_a_ctrl_character() {
        let named = press(
            &wk::Key::Named(NamedKey::Space),
            at(Code::Space),
            Some("\0"),
            CTRL,
        );
        assert_eq!(named.map(|p| p.key), key("C-space"));
        assert_eq!(mapped(&ch(" "), at(Code::Space), CTRL), key("C-space"));
    }

    #[test]
    fn ctrl_keeps_the_key_and_the_text() {
        let pressed = press(&ch("a"), at(Code::KeyA), Some("a"), CTRL);
        assert_eq!(pressed.as_ref().map(|p| p.key), key("C-a"));
        assert_eq!(pressed.as_ref().and_then(|p| p.fallback), None);
        assert_eq!(pressed.and_then(|p| p.text), Some("a".to_owned()));
    }

    #[test]
    fn super_dead_and_unknown_keys_are_ignored() {
        assert_eq!(
            mapped(&ch("a"), at(Code::KeyA), ModifiersState::SUPER),
            None
        );
        assert_eq!(
            mapped(&wk::Key::Dead(Some('´')), at(Code::Quote), NONE),
            None
        );
        assert_eq!(
            mapped(
                &wk::Key::Named(NamedKey::CapsLock),
                at(Code::CapsLock),
                NONE
            ),
            None
        );
        let unidentified = wk::Key::Unidentified(NativeKey::Xkb(0));
        assert_eq!(mapped(&unidentified, at(Code::KeyA), NONE), None);
        assert_eq!(mapped(&ch("ab"), at(Code::KeyA), NONE), None);
    }

    fn fallback(logical: &str, code: Code, state: ModifiersState) -> Option<Key> {
        press(&ch(logical), at(code), Some(logical), state).and_then(|press| press.fallback)
    }

    #[test]
    fn non_latin_characters_fall_back_to_the_us_key() {
        assert_eq!(fallback("о", Code::KeyJ, NONE), key("j"));
        assert_eq!(fallback("ж", Code::Semicolon, NONE), key(";"));
        assert_eq!(fallback("Ж", Code::Semicolon, SHIFT), key(":"));
        assert_eq!(fallback("ч", Code::KeyX, CTRL), key("C-x"));
        assert_eq!(fallback("j", Code::KeyJ, NONE), None);
        assert_eq!(fallback("é", Code::Digit2, NONE), key("2"));
        assert_eq!(fallback("ф", Code::F1, NONE), None);
        let native = press(
            &ch("о"),
            PhysicalKey::Unidentified(NativeKeyCode::Xkb(0)),
            None,
            NONE,
        );
        assert_eq!(native.and_then(|p| p.fallback), None);
    }

    #[test]
    fn non_latin_keys_keep_their_own_key() {
        let pressed = press(&ch("о"), at(Code::KeyJ), Some("о"), NONE);
        assert_eq!(pressed.as_ref().map(|p| p.key), key("о"));
        assert_eq!(pressed.and_then(|p| p.text), Some("о".to_owned()));
    }
}

//! win32-input-mode (DECSET 9001): keys as Windows console input records.
//!
//! ConPTY asks for it at startup, because VT sequences can't express every key a console
//! program may read. Format, from Microsoft's spec #4999: `ESC [ Vk ; Sc ; Uc ; Kd ; Cs ; Rc _`
//! (virtual key, scan code, UTF-16 unit, key down, control key state, repeat count).

use crate::input::{Key, KeyAction, KeyEvent, KeypadKey, Mods};

// dwControlKeyState bits.
const RIGHT_ALT: u16 = 0x01;
const LEFT_ALT: u16 = 0x02;
const LEFT_CTRL: u16 = 0x08;
const SHIFT: u16 = 0x10;
/// The key is a duplicate of a numeric-keypad one (arrows, Home…), or the reverse.
const ENHANCED: u16 = 0x100;

struct Record {
    vk: u16,
    scan: u16,
    enhanced: bool,
    /// What the key types with no modifiers and with Ctrl, as in the US keyboard layout.
    text: u16,
    ctrl_text: u16,
}

pub(crate) fn encode(ev: &KeyEvent) -> Option<Vec<u8>> {
    let m = ev.mods;
    let down = (ev.action != KeyAction::Release) as u8;
    let bit = |on: bool, bit: u16| if on { bit } else { 0 };
    let mut state = bit(m.shift, SHIFT) | bit(m.ctrl, LEFT_CTRL) | bit(m.alt, LEFT_ALT);
    let mut out = String::new();
    let mut record = |vk: u16, scan: u16, unit: u16, state: u16| {
        out.push_str(&format!("\x1b[{vk};{scan};{unit};{down};{state};1_"));
    };
    if let Key::Char(c) = ev.key {
        if m.super_ {
            return None;
        }
        let us = us_key(c);
        let (vk, scan) = us.map_or((0, 0), |k| (k.vk, k.scan));
        let text = ev.text.filter(|t| !t.is_empty());
        // Ctrl+Alt with a character of its own is how AltGr looks.
        let alt_gr = m.ctrl && m.alt && text.is_some_and(|t| !t.chars().any(|t| same_key(t, c) || t.is_control()));
        if alt_gr {
            state = state & !LEFT_ALT | RIGHT_ALT;
        } else if m.ctrl && us.is_some() {
            record(vk, scan, if m.alt { 0 } else { ctrl_char(c, m) }, state);
            return Some(out.into_bytes());
        }
        let mut plain = [0; 4];
        let shifted = us.filter(|_| m.shift).map_or(c, |k| k.shifted);
        let mut units = [0; 2];
        for t in text.unwrap_or(shifted.encode_utf8(&mut plain)).chars() {
            for &unit in t.encode_utf16(&mut units).iter() {
                record(vk, scan, unit, state);
            }
        }
        return Some(out.into_bytes());
    }
    let r = named_key(ev.key)?;
    if r.enhanced {
        state |= ENHANCED;
    }
    record(r.vk, r.scan, if m.ctrl { r.ctrl_text } else { r.text }, state);
    Some(out.into_bytes())
}

fn same_key(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase())
}

#[derive(Clone, Copy)]
struct UsKey {
    vk: u16,
    scan: u16,
    base: char,
    shifted: char,
}

/// The key that types `c` (shifted or not) on a US keyboard.
fn us_key(c: char) -> Option<UsKey> {
    // Consecutive scan codes, starting at the given one.
    const ROWS: [(u16, &str, &str); 5] = [
        (0x02, "1234567890-=", "!@#$%^&*()_+"),
        (0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
        (0x1e, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (0x2b, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
        (0x39, " ", " "),
    ];
    ROWS.iter().find_map(|(first, base, shifted)| {
        let i = base.find(c).or_else(|| shifted.find(c))?;
        let (base, shifted) = (base.as_bytes()[i] as char, shifted.as_bytes()[i] as char);
        let vk = match base {
            ';' => 0xba,
            '=' => 0xbb,
            ',' => 0xbc,
            '-' => 0xbd,
            '.' => 0xbe,
            '/' => 0xbf,
            '`' => 0xc0,
            '[' => 0xdb,
            '\\' => 0xdc,
            ']' => 0xdd,
            '\'' => 0xde,
            c => c.to_ascii_uppercase() as u16,
        };
        Some(UsKey { vk, scan: first + i as u16, base, shifted })
    })
}

/// The control character of Ctrl+`c`, 0 if it has none.
fn ctrl_char(c: char, m: Mods) -> u16 {
    match us_key(c).map(|k| k.base) {
        Some(c @ 'a'..='z') => c as u16 - 'a' as u16 + 1,
        Some(' ') => ' ' as u16,
        Some('[') => 0x1b,
        Some('\\') => 0x1c,
        Some(']') => 0x1d,
        Some('6') if m.shift || c == '^' => 0x1e,
        Some('-') if m.shift || c == '_' => 0x1f,
        _ => 0,
    }
}

fn named_key(key: Key) -> Option<Record> {
    let typed = |vk, scan, text, ctrl_text| Record { vk, scan, enhanced: false, text, ctrl_text };
    let plain = |vk, scan| typed(vk, scan, 0, 0);
    let extended = |vk, scan| Record { enhanced: true, ..plain(vk, scan) };
    let symbol = |vk, scan, c: char| typed(vk, scan, c as u16, 0);
    Some(match key {
        Key::Char(_) => return None,
        Key::Enter => typed(0x0d, 0x1c, 0x0d, 0x0a),
        Key::Tab => typed(0x09, 0x0f, 0x09, 0),
        Key::Backspace => typed(0x08, 0x0e, 0x08, 0x7f),
        Key::Escape => typed(0x1b, 0x01, 0x1b, 0x1b),
        Key::PageUp => extended(0x21, 0x49),
        Key::PageDown => extended(0x22, 0x51),
        Key::End => extended(0x23, 0x4f),
        Key::Home => extended(0x24, 0x47),
        Key::Left => extended(0x25, 0x4b),
        Key::Up => extended(0x26, 0x48),
        Key::Right => extended(0x27, 0x4d),
        Key::Down => extended(0x28, 0x50),
        Key::Insert => extended(0x2d, 0x52),
        Key::Delete => extended(0x2e, 0x53),
        Key::F(n @ 1..=10) => plain(0x6f + n as u16, 0x3a + n as u16),
        Key::F(n @ 11..=12) => plain(0x6f + n as u16, 0x4c + n as u16),
        Key::F(n @ 13..=23) => plain(0x6f + n as u16, 0x57 + n as u16),
        Key::F(24) => plain(0x87, 0x76),
        Key::F(_) => return None,
        Key::Keypad(k) => match k {
            KeypadKey::Digit(d) => {
                let d = d % 10;
                let scan = [0x52, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49][d as usize];
                symbol(0x60 + d as u16, scan, (b'0' + d) as char)
            }
            KeypadKey::Multiply => symbol(0x6a, 0x37, '*'),
            KeypadKey::Add => symbol(0x6b, 0x4e, '+'),
            KeypadKey::Separator => symbol(0x6c, 0x7e, ','),
            KeypadKey::Subtract => symbol(0x6d, 0x4a, '-'),
            KeypadKey::Decimal => symbol(0x6e, 0x53, '.'),
            KeypadKey::Divide => Record { enhanced: true, ..symbol(0x6f, 0x35, '/') },
            KeypadKey::Begin => plain(0x0c, 0x4c),
            KeypadKey::Enter => Record { enhanced: true, ..typed(0x0d, 0x1c, 0x0d, 0x0a) },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{InputModes, encode_key, encode_text};

    const SHIFT_M: Mods = Mods { shift: true, ..Mods::NONE };
    const CTRL: Mods = Mods { ctrl: true, ..Mods::NONE };
    const ALT: Mods = Mods { alt: true, ..Mods::NONE };
    const CTRL_ALT: Mods = Mods { ctrl: true, alt: true, ..Mods::NONE };
    const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, ..Mods::NONE };

    fn modes() -> InputModes {
        // It wins over every other keyboard mode.
        InputModes {
            win32_input: true,
            kitty_flags: 31,
            modify_other_keys: 2,
            app_cursor: true,
            app_keypad: true,
            newline: true,
        }
    }

    fn enc(key: Key, mods: Mods, text: Option<&str>, action: KeyAction) -> String {
        let bytes = encode_key(&KeyEvent { key, mods, text, action }, &modes()).unwrap_or_default();
        String::from_utf8(bytes).unwrap().replace('\x1b', "^[")
    }

    fn down(key: Key, mods: Mods, text: Option<&str>) -> String {
        enc(key, mods, text, KeyAction::Press)
    }

    fn up(key: Key, mods: Mods, text: Option<&str>) -> String {
        enc(key, mods, text, KeyAction::Release)
    }

    #[test]
    fn examples_from_the_spec() {
        assert_eq!(down(Key::F(1), CTRL, None), "^[[112;59;0;1;8;1_");
        assert_eq!(up(Key::F(1), CTRL, None), "^[[112;59;0;0;8;1_");
        assert_eq!(down(Key::Char('a'), CTRL_ALT, None), "^[[65;30;0;1;10;1_");
        assert_eq!(up(Key::Char('a'), CTRL_ALT, None), "^[[65;30;0;0;10;1_");
        assert_eq!(down(Key::Char('a'), SHIFT_M, Some("A")), "^[[65;30;65;1;16;1_");
        assert_eq!(down(Key::Char('a'), Mods::NONE, Some("a")), "^[[65;30;97;1;0;1_");
        assert_eq!(up(Key::Char('a'), Mods::NONE, Some("a")), "^[[65;30;97;0;0;1_");
    }

    #[test]
    fn control_characters() {
        assert_eq!(down(Key::Char('a'), CTRL, None), "^[[65;30;1;1;8;1_");
        assert_eq!(down(Key::Char('c'), CTRL, Some("c")), "^[[67;46;3;1;8;1_");
        assert_eq!(down(Key::Char('z'), CTRL_SHIFT, None), "^[[90;44;26;1;24;1_");
        assert_eq!(down(Key::Char('['), CTRL, None), "^[[219;26;27;1;8;1_");
        assert_eq!(down(Key::Char(' '), CTRL, None), "^[[32;57;32;1;8;1_");
        assert_eq!(down(Key::Char('6'), CTRL_SHIFT, None), "^[[54;7;30;1;24;1_");
        assert_eq!(down(Key::Char('_'), CTRL_SHIFT, None), "^[[189;12;31;1;24;1_");
        // No control character: the program reads the virtual key.
        assert_eq!(down(Key::Char('1'), CTRL, None), "^[[49;2;0;1;8;1_");
        assert_eq!(down(Key::Char('/'), CTRL, None), "^[[191;53;0;1;8;1_");
        assert_eq!(down(Key::Enter, CTRL, None), "^[[13;28;10;1;8;1_");
        assert_eq!(down(Key::Backspace, CTRL, None), "^[[8;14;127;1;8;1_");
    }

    #[test]
    fn alt_and_shift_type_the_character() {
        assert_eq!(down(Key::Char('b'), ALT, Some("b")), "^[[66;48;98;1;2;1_");
        assert_eq!(down(Key::Char('b'), ALT, None), "^[[66;48;98;1;2;1_");
        // The GUI may not know the text: assume a US keyboard.
        assert_eq!(down(Key::Char('/'), SHIFT_M, None), "^[[191;53;63;1;16;1_");
        assert_eq!(down(Key::Char('?'), SHIFT_M, Some("?")), "^[[191;53;63;1;16;1_");
    }

    #[test]
    fn named_keys() {
        let k = |key| down(key, Mods::NONE, None);
        assert_eq!(k(Key::Enter), "^[[13;28;13;1;0;1_");
        assert_eq!(down(Key::Enter, SHIFT_M, None), "^[[13;28;13;1;16;1_");
        assert_eq!(k(Key::Tab), "^[[9;15;9;1;0;1_");
        assert_eq!(k(Key::Backspace), "^[[8;14;8;1;0;1_");
        assert_eq!(k(Key::Escape), "^[[27;1;27;1;0;1_");
        assert_eq!(k(Key::Up), "^[[38;72;0;1;256;1_");
        assert_eq!(down(Key::Left, CTRL, None), "^[[37;75;0;1;264;1_");
        assert_eq!(k(Key::Delete), "^[[46;83;0;1;256;1_");
        assert_eq!(k(Key::PageDown), "^[[34;81;0;1;256;1_");
        assert_eq!(k(Key::F(10)), "^[[121;68;0;1;0;1_");
        assert_eq!(k(Key::F(11)), "^[[122;87;0;1;0;1_");
        assert_eq!(k(Key::F(12)), "^[[123;88;0;1;0;1_");
        assert_eq!(k(Key::F(13)), "^[[124;100;0;1;0;1_");
        assert_eq!(k(Key::F(23)), "^[[134;110;0;1;0;1_");
        assert_eq!(k(Key::F(24)), "^[[135;118;0;1;0;1_");
        assert_eq!(k(Key::F(25)), "");
        assert_eq!(k(Key::Keypad(KeypadKey::Enter)), "^[[13;28;13;1;256;1_");
        assert_eq!(k(Key::Keypad(KeypadKey::Divide)), "^[[111;53;47;1;256;1_");
        assert_eq!(k(Key::Keypad(KeypadKey::Add)), "^[[107;78;43;1;0;1_");
        assert_eq!(k(Key::Keypad(KeypadKey::Digit(7))), "^[[103;71;55;1;0;1_");
        assert_eq!(k(Key::Keypad(KeypadKey::Begin)), "^[[12;76;0;1;0;1_");
    }

    #[test]
    fn every_us_character_has_a_distinct_key() {
        let mut seen = std::collections::HashMap::new();
        for c in ' '..='~' {
            let k = us_key(c).unwrap_or_else(|| panic!("{c:?}"));
            assert!(c == k.base || c == k.shifted);
            assert_eq!(*seen.entry(k.scan).or_insert(k.vk), k.vk, "{c:?}");
        }
        assert_eq!(seen.len(), 48);
    }

    #[test]
    fn other_layouts_and_astral_characters() {
        assert_eq!(down(Key::Char('ç'), Mods::NONE, Some("ç")), "^[[0;0;231;1;0;1_");
        assert_eq!(up(Key::Char('ç'), Mods::NONE, Some("ç")), "^[[0;0;231;0;0;1_");
        // One record per UTF-16 unit.
        assert_eq!(down(Key::Char('😀'), Mods::NONE, Some("😀")), "^[[0;0;55357;1;0;1_^[[0;0;56832;1;0;1_");
        // A dead key that didn't combine.
        assert_eq!(down(Key::Char('x'), Mods::NONE, Some("´x")), "^[[88;45;180;1;0;1_^[[88;45;120;1;0;1_");
        // AltGr+Q on a German keyboard: right Alt plus the Ctrl that Windows makes up.
        assert_eq!(down(Key::Char('q'), CTRL_ALT, Some("@")), "^[[81;16;64;1;9;1_");
        // Ctrl+Alt+Q isn't AltGr just because the GUI also reports the letter.
        assert_eq!(down(Key::Char('q'), CTRL_ALT, Some("q")), "^[[81;16;0;1;10;1_");
    }

    #[test]
    fn super_belongs_to_the_desktop_and_text_stays_text() {
        let sup = Mods { super_: true, ..Mods::NONE };
        assert_eq!(down(Key::Char('v'), sup, Some("v")), "");
        assert_eq!(encode_text("日本 é", &modes()), "日本 é".as_bytes());
        assert!(modes().wants_release());
        assert!(!InputModes::default().wants_release());
        assert!(InputModes { kitty_flags: 2, ..Default::default() }.wants_release());
        assert!(!InputModes { kitty_flags: 1, ..Default::default() }.wants_release());
    }
}

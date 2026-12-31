//! Key names and the evdev codes they stand for on a US keyboard. handOs types chords on a
//! virtual keyboard that carries this layout, so a chord means the same whatever layout the
//! user has.

/// Every name a script may use, with its code. The first name of a code is the canonical one.
const KEYS: &[(&str, u32)] = &[
    ("esc", 1),
    ("escape", 1),
    ("1", 2),
    ("2", 3),
    ("3", 4),
    ("4", 5),
    ("5", 6),
    ("6", 7),
    ("7", 8),
    ("8", 9),
    ("9", 10),
    ("0", 11),
    ("-", 12),
    ("minus", 12),
    ("=", 13),
    ("equal", 13),
    ("backspace", 14),
    ("tab", 15),
    ("q", 16),
    ("w", 17),
    ("e", 18),
    ("r", 19),
    ("t", 20),
    ("y", 21),
    ("u", 22),
    ("i", 23),
    ("o", 24),
    ("p", 25),
    ("[", 26),
    ("]", 27),
    ("enter", 28),
    ("return", 28),
    ("ctrl", 29),
    ("control", 29),
    ("a", 30),
    ("s", 31),
    ("d", 32),
    ("f", 33),
    ("g", 34),
    ("h", 35),
    ("j", 36),
    ("k", 37),
    ("l", 38),
    (";", 39),
    ("semicolon", 39),
    ("'", 40),
    ("apostrophe", 40),
    ("`", 41),
    ("grave", 41),
    ("shift", 42),
    ("\\", 43),
    ("backslash", 43),
    ("z", 44),
    ("x", 45),
    ("c", 46),
    ("v", 47),
    ("b", 48),
    ("n", 49),
    ("m", 50),
    (",", 51),
    ("comma", 51),
    (".", 52),
    ("period", 52),
    ("/", 53),
    ("slash", 53),
    ("alt", 56),
    ("space", 57),
    ("capslock", 58),
    ("f1", 59),
    ("f2", 60),
    ("f3", 61),
    ("f4", 62),
    ("f5", 63),
    ("f6", 64),
    ("f7", 65),
    ("f8", 66),
    ("f9", 67),
    ("f10", 68),
    ("f11", 87),
    ("f12", 88),
    ("print", 99),
    ("altgr", 100),
    ("home", 102),
    ("up", 103),
    ("pageup", 104),
    ("left", 105),
    ("right", 106),
    ("end", 107),
    ("down", 108),
    ("pagedown", 109),
    ("insert", 110),
    ("delete", 111),
    ("mute", 113),
    ("volumedown", 114),
    ("volumeup", 115),
    ("super", 125),
    ("meta", 125),
    ("menu", 127),
    ("next", 163),
    ("playpause", 164),
    ("previous", 165),
    ("brightnessdown", 224),
    ("brightnessup", 225),
];

/// The evdev code of a key name, whatever its case.
pub fn code(name: &str) -> Option<u32> {
    let name = name.trim().to_ascii_lowercase();
    KEYS.iter()
        .find(|(key, _)| *key == name)
        .map(|(_, code)| *code)
}

/// The canonical name of a code.
pub fn name(code: u32) -> Option<&'static str> {
    KEYS.iter().find(|(_, c)| *c == code).map(|(key, _)| *key)
}

/// Codes of a chord such as `ctrl+shift+t`, modifiers in the order given. On failure, the part
/// that names no key.
pub fn chord(text: &str) -> Result<Vec<u32>, String> {
    let mut codes = Vec::new();
    for part in text.split('+') {
        let code = code(part).ok_or_else(|| part.trim().to_owned())?;
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    Ok(codes)
}

/// The XKB modifier bit a key sets while held, in a keymap with the standard modifier map.
pub const fn modifier(code: u32) -> Option<u32> {
    Some(match code {
        42 => 1,       // Shift
        29 => 1 << 2,  // Control
        56 => 1 << 3,  // Mod1: Alt
        125 => 1 << 6, // Mod4: Super
        100 => 1 << 7, // Mod5: AltGr
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_parse_in_order_and_name_what_they_do_not_know() {
        assert_eq!(chord("ctrl+shift+t"), Ok(vec![29, 42, 20]));
        assert_eq!(chord("Super + Enter"), Ok(vec![125, 28]));
        assert_eq!(chord("f5"), Ok(vec![63]));
        assert_eq!(chord("ctrl+hyper"), Err("hyper".into()));
        assert_eq!(chord(""), Err(String::new()));
    }

    #[test]
    fn every_code_has_one_canonical_name_that_parses_back() {
        for (_, c) in KEYS {
            assert_eq!(code(name(*c).unwrap()), Some(*c));
        }
        assert_eq!(name(28), Some("enter"));
        assert_eq!(modifier(29), Some(4));
        assert_eq!(modifier(30), None);
    }
}

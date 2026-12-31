//! Timed key sequences for a virtual keyboard. The host plays these from its event loop.

use std::{fmt::Write, time::Duration};

use handos_model::keys;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Keymap(Keymap),
    Key { code: u32, pressed: bool },
    Modifiers(u32),
    Pause(Duration),
}

/// Equivalent keyboard maps for Wayland virtual keyboards and X11 keysym lookup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    pub xkb: String,
    /// Evdev keycode and its keysym names in level order.
    pub keys: Vec<(u32, Vec<String>)>,
    /// Text maps have one symbol per key and should ignore the physical keyboard layout.
    pub text: bool,
}

// Some clients interpret Backspace and other special keys by code regardless of the keysym.
const ORDINARY: [u32; 47] = [
    2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 30, 31,
    32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53,
];
const FIXED: &[(u32, &str)] = &[
    (15, "Tab"),
    (28, "Return"),
    (29, "Control_L"),
    (42, "Shift_L"),
    (57, "space"),
];
const SPECIAL: &[(u32, &str)] = &[
    (1, "Escape"),
    (14, "BackSpace"),
    (56, "Alt_L"),
    (58, "Caps_Lock"),
    (59, "F1"),
    (60, "F2"),
    (61, "F3"),
    (62, "F4"),
    (63, "F5"),
    (64, "F6"),
    (65, "F7"),
    (66, "F8"),
    (67, "F9"),
    (68, "F10"),
    (87, "F11"),
    (88, "F12"),
    (99, "Print"),
    (100, "ISO_Level3_Shift"),
    (102, "Home"),
    (103, "Up"),
    (104, "Prior"),
    (105, "Left"),
    (106, "Right"),
    (107, "End"),
    (108, "Down"),
    (109, "Next"),
    (110, "Insert"),
    (111, "Delete"),
    (113, "XF86AudioMute"),
    (114, "XF86AudioLowerVolume"),
    (115, "XF86AudioRaiseVolume"),
    (125, "Super_L"),
    (127, "Menu"),
    (163, "XF86AudioNext"),
    (164, "XF86AudioPlay"),
    (165, "XF86AudioPrev"),
    (224, "XF86MonBrightnessDown"),
    (225, "XF86MonBrightnessUp"),
];

/// The map and held keys after the last scheduled step. Reset this on cancellation if the
/// host discards pending steps, after releasing any keys it actually sent.
#[derive(Default)]
pub struct Keyboard {
    layout: Option<Layout>,
    held: Vec<u32>,
}

enum Layout {
    Us,
    Text(Vec<char>),
}

impl Layout {
    fn code(&self, c: char) -> Option<u32> {
        match c {
            ' ' => Some(57),
            '\n' => Some(28),
            '\t' => Some(15),
            _ => match self {
                Self::Text(chars) => chars.iter().position(|&x| x == c).map(|i| ORDINARY[i]),
                Self::Us => ORDINARY
                    .into_iter()
                    .find(|&code| keys::name(code).is_some_and(|s| s.starts_with(c))),
            },
        }
    }

    fn render(&self) -> Keymap {
        let mut codes = String::from("xkb_keymap {\nxkb_keycodes { minimum = 8; maximum = 233;\n");
        // Desktops show the name in their list of keyboards.
        let mut symbols = String::from("xkb_symbols {\nname[1] = \"handOs\";\n");
        let mut keys = Vec::new();
        let mut key = |code: u32, names: &str| {
            keys.push((code, names.split(", ").map(str::to_owned).collect()));
            let _ = writeln!(codes, "<K{code}> = {};", code + 8);
            let _ = writeln!(symbols, "key <K{code}> {{ [ {names} ] }};");
        };
        for &(code, name) in FIXED {
            key(code, name);
        }
        match self {
            Self::Text(chars) => {
                // One scalar per key, including combining marks, joiners and non-BMP scalars.
                for (code, &c) in ORDINARY.into_iter().zip(chars) {
                    key(code, &format!("U{:04X}", c as u32));
                }
            }
            Self::Us => {
                let shifted = r#"!@#$%^&*()_+QWERTYUIOP{}ASDFGHJKL:"~|ZXCVBNM<>?"#;
                for (code, upper) in ORDINARY.into_iter().zip(shifted.bytes()) {
                    if let Some(lower) = keys::name(code).and_then(|s| s.bytes().next()) {
                        key(code, &format!("U{lower:04X}, U{upper:04X}"));
                    }
                }
                for &(code, name) in SPECIAL {
                    key(code, name);
                }
                symbols.push_str("modifier_map Lock { <K58> };\nmodifier_map Mod1 { <K56> };\nmodifier_map Mod4 { <K125> };\nmodifier_map Mod5 { <K100> };\n");
            }
        }
        codes.push_str("};\nxkb_types { include \"complete\" };\nxkb_compatibility { include \"complete\" };\n");
        codes.push_str(&symbols);
        codes.push_str("modifier_map Shift { <K42> };\nmodifier_map Control { <K29> };\n};\n};\n");
        Keymap {
            xkb: codes,
            keys,
            text: matches!(self, Self::Text(_)),
        }
    }
}

/// How long programs need for another keymap. X11 programs, on Wayland as well, look up even
/// earlier keys in the newest map if they have not got to them yet.
const SETTLE: Duration = Duration::from_millis(30);
const BETWEEN_KEYS: Duration = Duration::from_millis(2);

fn send(steps: &mut Vec<Step>, step: Step) {
    steps.push(step);
    steps.push(Step::Pause(BETWEEN_KEYS));
}

impl Keyboard {
    fn switch(&mut self, steps: &mut Vec<Step>, layout: Layout) {
        if self.layout.is_some() {
            steps.push(Step::Pause(SETTLE));
        }
        steps.push(Step::Keymap(layout.render()));
        steps.push(Step::Pause(SETTLE));
        self.layout = Some(layout);
    }

    /// Releases held keys before typing, so a held modifier cannot turn text into shortcuts.
    /// They stay released. A subsequent key-up for one of them does nothing.
    pub fn text(&mut self, text: &str) -> Vec<Step> {
        self.text_in_maps(text, ORDINARY.len())
    }

    /// Starts a fresh text map for a display with a bounded number of temporary keycodes.
    pub fn text_batched(&mut self, text: &str, capacity: usize) -> Vec<Step> {
        if matches!(self.layout, Some(Layout::Text(_))) {
            self.layout = None;
        }
        self.text_in_maps(text, capacity.clamp(1, ORDINARY.len()))
    }

    fn text_in_maps(&mut self, text: &str, capacity: usize) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut chars = text
            .chars()
            .filter(move |&c| matches!(c, '\t' | '\n') || !c.is_control());
        while let Some(c) = chars.next() {
            while let Some(&code) = self.held.last() {
                self.change(&mut steps, code, false);
            }
            let code = self
                .layout
                .as_ref()
                .and_then(|map| map.code(c))
                .unwrap_or_else(|| {
                    let mut alphabet = Vec::new();
                    for ch in std::iter::once(c).chain(chars.clone()) {
                        if !matches!(ch, ' ' | '\n' | '\t') && !alphabet.contains(&ch) {
                            alphabet.push(ch);
                            if alphabet.len() == capacity {
                                break;
                            }
                        }
                    }
                    let layout = Layout::Text(alphabet);
                    let code = layout.code(c).unwrap_or(ORDINARY[0]);
                    self.switch(&mut steps, layout);
                    code
                });
            for pressed in [true, false] {
                send(&mut steps, Step::Key { code, pressed });
            }
        }
        steps
    }

    /// What has to happen before a shortcut. Without it, the shortcut begins with that.
    pub fn ready(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        if !matches!(self.layout, Some(Layout::Us)) {
            self.switch(&mut steps, Layout::Us);
        }
        steps
    }

    /// Presses evdev codes in order, then releases only the newly pressed keys in reverse.
    pub fn chord(&mut self, codes: &[u32]) -> Vec<Step> {
        let mut steps = Vec::new();
        let held = self.held.len();
        if codes.iter().any(|&code| keys::name(code).is_none()) {
            return steps;
        }
        for &code in codes {
            self.change(&mut steps, code, true);
        }
        while self.held.len() > held {
            self.change(&mut steps, self.held[self.held.len() - 1], false);
        }
        steps
    }

    /// Presses or releases one evdev key. Duplicate transitions are harmless.
    pub fn hold(&mut self, code: u32, pressed: bool) -> Vec<Step> {
        let mut steps = Vec::new();
        if keys::name(code).is_some() {
            self.change(&mut steps, code, pressed);
        }
        steps
    }

    fn change(&mut self, steps: &mut Vec<Step>, code: u32, pressed: bool) {
        if self.held.contains(&code) == pressed {
            return;
        }
        steps.extend(self.ready());
        if pressed {
            self.held.push(code);
        } else {
            self.held.retain(|&c| c != code);
        }
        send(steps, Step::Key { code, pressed });
        if keys::modifier(code).is_some() {
            let mask = self
                .held
                .iter()
                .filter_map(|&c| keys::modifier(c))
                .fold(0, |a, b| a | b);
            send(steps, Step::Modifiers(mask));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xkbcommon::xkb;

    fn compile(map: Keymap) -> xkb::State {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_string(
            &context,
            map.xkb,
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        xkb::State::new(&map)
    }

    #[test]
    fn unicode_round_trips_across_maps_and_uses_only_character_keys() {
        let text = "سلام, world می\u{200c}خواهم e\u{301}👩‍💻\r\n\t\0\u{85}ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz1234567890";
        let mut state = None;
        let mut decoded = String::new();
        let mut maps = 0;
        let steps = Keyboard::default().text(text);
        for (i, step) in steps.iter().enumerate() {
            match step {
                Step::Keymap(map) => {
                    // Whoever is slow would see the last letters in this map.
                    assert!(i == 0 || steps[i - 1] == Step::Pause(SETTLE));
                    assert_eq!(steps[i + 1], Step::Pause(SETTLE));
                    state = Some(compile(map.clone()));
                    maps += 1;
                }
                Step::Key {
                    code,
                    pressed: true,
                } => {
                    assert!(ORDINARY.contains(code) || matches!(code, 15 | 28 | 57));
                    decoded.push_str(&state.as_ref().unwrap().key_get_utf8((code + 8).into()));
                }
                Step::Key { pressed: false, .. } | Step::Pause(_) => (),
                Step::Modifiers(_) => panic!(),
            }
        }
        assert_eq!(maps, 2);
        assert_eq!(decoded, text.replace(['\n', '\0', '\u{85}'], ""));
    }

    #[test]
    fn the_us_map_covers_all_named_keys_and_real_modifiers() {
        let mut state = compile(Layout::Us.render());
        assert_eq!(state.get_keymap().layout_get_name(0), "handOs");
        for code in (1..=767).filter(|&c| keys::name(c).is_some()) {
            let key = (code + 8).into();
            assert_ne!(state.key_get_one_sym(key).raw(), 0, "{code}");
            if ORDINARY.contains(&code) {
                assert_eq!(state.key_get_utf8(key), keys::name(code).unwrap());
            }
            if let Some(mask) = keys::modifier(code) {
                state.update_key(key, xkb::KeyDirection::Down);
                assert_eq!(
                    state.serialize_mods(xkb::STATE_MODS_DEPRESSED),
                    mask,
                    "{code}"
                );
                state.update_key(key, xkb::KeyDirection::Up);
            }
        }
    }

    #[test]
    fn control_shift_t_works_from_either_keys_or_masks() {
        let mut keyboard = Keyboard::default();
        let steps = keyboard.chord(&[29, 42, 20]);
        let Step::Keymap(map) = &steps[0] else {
            panic!()
        };
        let mut physical = compile(map.clone());
        let mut masked = compile(map.clone());
        let mut events = Vec::new();
        for step in steps {
            match step {
                Step::Key { code, pressed } => {
                    let key = (code + 8).into();
                    events.push((code, pressed));
                    physical.update_key(
                        key,
                        if pressed {
                            xkb::KeyDirection::Down
                        } else {
                            xkb::KeyDirection::Up
                        },
                    );
                    if code == 20 {
                        for state in [&physical, &masked] {
                            assert_eq!(state.serialize_mods(xkb::STATE_MODS_DEPRESSED), 5);
                            assert_eq!(state.key_get_one_sym(key).raw(), u32::from('T'));
                        }
                    }
                }
                Step::Modifiers(mask) => {
                    masked.update_mask(mask, 0, 0, 0, 0, 0);
                }
                _ => (),
            }
        }
        assert_eq!(
            events,
            [
                (29, true),
                (42, true),
                (20, true),
                (20, false),
                (42, false),
                (29, false)
            ]
        );
        assert_eq!(masked.serialize_mods(xkb::STATE_MODS_DEPRESSED), 0);
        assert!(
            !keyboard
                .chord(&[29, 47])
                .iter()
                .any(|s| matches!(s, Step::Keymap(_)))
        );
    }

    #[test]
    fn text_releases_held_keys_and_reuses_the_map() {
        let mut keyboard = Keyboard::default();
        keyboard.hold(29, true);
        assert!(keyboard.chord(&[29]).is_empty());
        assert!(keyboard.text("\0").is_empty());
        let steps = keyboard.text("آa");
        assert_eq!(
            steps[0],
            Step::Key {
                code: 29,
                pressed: false
            }
        );
        assert_eq!(steps[2], Step::Modifiers(0));
        assert!(keyboard.hold(29, false).is_empty());
        assert!(
            !keyboard
                .text("aآ")
                .iter()
                .any(|s| matches!(s, Step::Keymap(_)))
        );
        assert!(keyboard.chord(&[29, u32::MAX]).is_empty());
    }
}

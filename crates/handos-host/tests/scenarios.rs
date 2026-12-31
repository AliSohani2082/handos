//! The choreographies in `scenarios/`, performed with the scripts they are for.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::Stage;
use handos_host::Heard;
use handos_model::{service::Sound, snapshot::ItemView};
use handos_platform::{Button, fake::InputCall};

/// As written, and as slowly as the recorder shows it at most; with a camera at 30 pictures a second,
/// and at the 15 that a laptop from 2018 keeps up with.
const WAYS: [(f32, u32); 4] = [(1.0, 30), (0.4, 30), (1.0, 15), (0.4, 15)];

/// The notes that were played, in order.
fn notes(stage: &Stage) -> Vec<String> {
    const NAMES: [&str; 12] = [
        "C", "D♭", "D", "E♭", "E", "F", "G♭", "G", "A♭", "A", "B♭", "B",
    ];
    let note = |(_, heard): (u64, Heard)| match heard {
        Heard::Sound(Sound::Note(note), _) => {
            let number = (69.0 + 12.0 * (note.pitch / 440.0).log2()).round() as usize;
            Some(format!("{}{}", NAMES[number % 12], number / 12 - 1))
        }
        Heard::Silence(_) => None,
        other => panic!("{other:?}"),
    };
    let heard = stage.inline.services.heard();
    heard.into_iter().filter_map(note).collect()
}

#[test]
fn tips_are_where_a_choreography_puts_them() {
    const INDEX: &str = "h.hand.right:pinch('index').point";
    for (before, pose, point) in [
        ("open", "ready", INDEX),
        ("ready", "pinch", INDEX),
        ("open", "point", "h.hand.right.index.tip"),
        ("point", "flick", "h.hand.right.index.tip"),
        (
            "ready_middle",
            "pinch_middle",
            "h.hand.right:pinch('middle').point",
        ),
        (
            "ready_ring",
            "pinch_ring",
            "h.hand.right:pinch('ring').point",
        ),
    ] {
        for (size, tip) in [(0.12, [0.25, 0.3]), (0.18, [0.7, 0.8])] {
            let mut stage = Stage::new(&format!(
                "local h = handos h.after(1.9, function() local at = {point}:get() print(at.x, at.y) end)"
            ));
            stage.play(&format!(
                r#"{{"right": [{{"t": 0, "size": {size}}}, {{"t": 0.6, "tip": {tip:?}, "pose": "{before}"}},
                    {{"t": 0.8, "tip": {tip:?}, "pose": "{pose}"}}, {{"t": 2}}]}}"#
            ));
            let line = stage.log().remove(0);
            let at: Vec<f32> = line.split(' ').map(|n| n.parse().unwrap()).collect();
            let off = (at[0] - tip[0] * 1920.0).hypot(at[1] - tip[1] * 1080.0);
            assert!(off < 2.0, "{pose} at size {size}: {off} px away");
        }
    }
}

/// The bounds of the strings in the air from top to bottom. Nothing else is as wide.
fn strings(stage: &Stage) -> Vec<[f32; 4]> {
    let items = stage.inline.host.items().map(|(_, item)| item.bounds);
    let mut strings: Vec<[f32; 4]> = items.filter(|[_, _, width, _]| *width > 320.0).collect();
    strings.sort_by(|a, b| a[1].total_cmp(&b[1]));
    strings
}

#[test]
fn air_strings() {
    for way in WAYS {
        let stage = Stage::scenario("air_strings", way);
        let notes = notes(&stage);
        // Each of the first two strings sounds when it is hung up and when it is flicked. In slow
        // motion a finger that bends before the flick brushes it as well.
        let early = notes.iter().take_while(|note| *note != "E♭4").count();
        let count = |name| notes[..early].iter().filter(|note| *note == name).count();
        let (first, second) = (count("C4"), count("E♭5"));
        assert!(first >= 2 && second >= 2, "{notes:?}");
        assert!(
            early == 4 || (way.0 < 1.0 && early == first + second),
            "{way:?}: {notes:?}"
        );
        // In the end every string has been flicked again.
        for note in ["C4", "E♭5", "E♭4", "F4"] {
            assert!(notes[early + 2..].iter().any(|n| n == note), "{notes:?}");
        }
        let strings = strings(&stage);
        let [first, second, third, fourth] = strings[..] else {
            panic!("{strings:?}");
        };
        let bottom = |[_, y, _, height]: [f32; 4]| y + height;
        assert!(bottom(first) < second[1] && bottom(second) < third[1]);
        assert!(bottom(third) > fourth[1], "the lower two do not cross");
    }
}

#[test]
fn a_string_does_not_break_when_the_camera_is_mistaken_for_a_moment() {
    let mut stage = Stage::scenario("air_strings", WAYS[0]);
    let before = notes(&stage).len();
    let fists = r#"[{"t": 0, "at": [X, 0.6], "pose": "fist"}, {"t": 1.5}]"#;
    let fists = |x| fists.replace('X', x);
    stage.play(&format!(
        r#"{{"left": {}, "right": {}}}"#,
        fists("0.3"),
        fists("0.7")
    ));
    assert_eq!(strings(&stage).len(), 0);
    // The left fingers seem to open for two pictures, and later the right ones for ten.
    stage.play(
        r#"{"left": [
            {"t": 0, "tip": [0.47, 0.4], "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"},
            {"t": 1.0, "tip": [0.4, 0.4]}, {"t": 1.01, "pose": "ready"}, {"t": 1.07}, {"t": 1.08, "pose": "pinch"},
            {"t": 1.8, "tip": [0.25, 0.4]}, {"t": 2.0}, {"t": 2.1, "pose": "ready"}, {"t": 2.6}
        ], "right": [
            {"t": 0, "tip": [0.53, 0.4], "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"},
            {"t": 1.2, "tip": [0.6, 0.4]}, {"t": 1.21, "pose": "ready"}, {"t": 1.54}, {"t": 1.55, "pose": "pinch"},
            {"t": 1.8, "tip": [0.75, 0.4]}, {"t": 2.0}, {"t": 2.1, "pose": "ready"}, {"t": 2.6}
        ]}"#,
    );
    let strings = strings(&stage);
    let [[left, _, width, _]] = strings[..] else {
        panic!("{strings:?}");
    };
    assert!((left - 0.25 * 1920.0).abs() < 60.0 && (width - 960.0).abs() < 100.0);
    assert_eq!(notes(&stage).len(), before + 1);
}

#[test]
fn air_strings_are_tuned_and_taken_down() {
    let mut stage = Stage::scenario("air_strings", WAYS[0]);
    let before = notes(&stage).len();
    // The left end of the first string, moved closer to the other one.
    stage.play(
        r#"{"left": [
            {"t": 0, "tip": [0.3, 0.22], "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"}, {"t": 0.9},
            {"t": 1.6, "tip": [0.5, 0.22]}, {"t": 1.8}, {"t": 1.9, "pose": "ready"}, {"t": 2.2}
        ]}"#,
    );
    assert_eq!(notes(&stage)[before..], ["E♭5"]);
    assert_eq!(strings(&stage).len(), 4);
    // And onto the other one.
    stage.play(
        r#"{"left": [
            {"t": 0, "tip": [0.5, 0.22], "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"}, {"t": 0.9},
            {"t": 1.6, "tip": [0.68, 0.2]}, {"t": 1.8}, {"t": 1.9, "pose": "ready"}, {"t": 2.2}
        ]}"#,
    );
    assert_eq!(strings(&stage).len(), 3);
    stage.play(
        r#"{"left": [{"t": 0, "at": [0.3, 0.6], "pose": "fist"}, {"t": 1.5}],
            "right": [{"t": 0, "at": [0.7, 0.6], "pose": "fist"}, {"t": 1.5}]}"#,
    );
    assert_eq!(strings(&stage).len(), 0);
    assert_eq!(
        stage.mode(),
        "default",
        "two fists do not send handOs to sleep here"
    );
}

#[test]
fn five_words() {
    for way in WAYS {
        let mut stage = Stage::scenario("five_words", way);
        // The two plucked words are where they were let go, and nothing else is left.
        let mut words: Vec<[f32; 2]> = stage.inline.host.items().map(|(_, item)| item.at).collect();
        words.sort_by(|a, b| a[1].total_cmp(&b[1]));
        let [light, make] = words[..] else {
            panic!("{words:?}");
        };
        let near =
            |[x, y]: [f32; 2], to: [f32; 2]| (x - to[0] * 1920.0).hypot(y - to[1] * 1080.0) < 40.0;
        assert!(
            near(light, [0.22, 0.27]) && near(make, [0.22, 0.47]),
            "{words:?}"
        );
        // One was typed into the window under it.
        let input = stage.input();
        let keymap = input.iter().find_map(|call| match call {
            InputCall::Keymap(keymap) => Some(keymap),
            _ => None,
        });
        for letter in "make".chars() {
            let key = format!("U{:04X}", letter as u32);
            assert!(keymap.is_some_and(|keys| keys.contains(&key)), "{input:?}");
        }
        let pressed = |call: &&InputCall| matches!(call, InputCall::Key(_, true));
        assert_eq!(input.iter().filter(pressed).count(), 4, "{input:?}");
        let clicks = [
            InputCall::Button(Button::Left, true),
            InputCall::Button(Button::Left, false),
        ];
        assert_eq!(input[..2], clicks, "the window takes the focus first");
    }
}

#[test]
fn lasso_screenshot() {
    for way in WAYS {
        let mut stage = Stage::scenario("lasso_screenshot", way);
        assert_eq!(stage.mode(), "default", "drawing is over");
        let items: Vec<ItemView> = stage
            .inline
            .host
            .items()
            .map(|(_, item)| item.clone())
            .collect();
        let [picture] = &items[..] else {
            panic!("{items:?}");
        };
        // As big as the loop was, where it was let go.
        let [_, _, width, _] = picture.bounds;
        assert!((width - 0.2 * 1920.0).abs() < 25.0, "{picture:?}");
        let off = (picture.at[0] - 0.25 * 1920.0).hypot(picture.at[1] - 0.5 * 1080.0);
        assert!(off < 40.0, "{picture:?}");
        assert!(stage.input().is_empty(), "nothing was clicked");
    }
}

/// Whether something happened within 60 px of a place on the screen, given in parts of it. The
/// pointer lies between three fingertips and so a little above where two of them meet.
fn near([x, y]: [f64; 2], to: [f64; 2]) -> bool {
    (x - to[0] * 1920.0).hypot(y - to[1] * 1080.0) < 60.0
}

#[test]
fn pointer() {
    for way in WAYS {
        let mut stage = Stage::scenario("pointer", way);
        let calls = stage.inline.desktop.input.calls.iter();
        let scrolled: f64 = calls
            .filter_map(|call| match call {
                InputCall::Axis(_, dy) => Some(*dy),
                _ => None,
            })
            .sum();
        assert!(
            scrolled < -100.0,
            "the page goes down with the hand: {scrolled}"
        );
        let expected = [
            (Button::Left, [0.30, 0.30], [0.30, 0.30]),
            (Button::Left, [0.55, 0.35], [0.55, 0.35]),
            (Button::Left, [0.55, 0.35], [0.55, 0.35]),
            (Button::Left, [0.35, 0.60], [0.65, 0.60]),
            (Button::Right, [0.50, 0.40], [0.50, 0.40]),
        ];
        let buttons = stage.buttons();
        assert_eq!(buttons.len(), 2 * expected.len(), "{buttons:?}");
        for (pair, (button, from, to)) in buttons.chunks(2).zip(expected) {
            let as_expected = matches!(pair, [(down, true, start), (up, false, end)]
                if *down == button && *up == button && near(*start, from) && near(*end, to));
            assert!(
                as_expected,
                "{pair:?}, not {button:?} from {from:?} to {to:?}"
            );
        }
        assert_eq!(stage.mode(), "sleep");
    }
}

#[test]
fn gestures() {
    for way in WAYS {
        assert_eq!(
            Stage::scenario("gestures", way).log(),
            [
                "right fist",
                "right point",
                "right peace",
                "right thumb_up",
                "right index tap",
                "right middle tap",
                "right ring tap",
                "right swipe left",
                "right swipe right",
                "right shake",
                "left point",
                "right point",
                "fingertips together",
            ]
        );
    }
}

#[test]
fn things() {
    for way in WAYS {
        let mut stage = Stage::scenario("things", way);
        assert_eq!(
            stage.log(),
            [
                "put down carry me",
                "throw me away is gone",
                "binned bin me",
                "bin me is gone"
            ]
        );
        // The bin, its name and the note that was carried.
        assert_eq!(stage.items(), 3);
        let carried = stage.inline.host.items().any(|(_, item)| {
            let [x, y] = item.at;
            near([x.into(), y.into()], [0.22, 0.70])
        });
        assert!(carried, "the first note is not where it was put");
        assert!(stage.input().is_empty(), "a note was clicked through");
    }
}

#[test]
fn leaving() {
    for way in WAYS {
        let buttons = Stage::scenario("leaving", way).buttons();
        let [
            (Button::Left, true, start),
            (Button::Left, false, lost),
            (Button::Left, true, down),
            (Button::Left, false, up),
        ] = buttons[..]
        else {
            panic!("{buttons:?}");
        };
        assert!(
            near(start, [0.50, 0.50]) && lost[0] > 0.9 * 1920.0,
            "{buttons:?}"
        );
        assert!(
            near(down, [0.60, 0.50]) && near(up, [0.60, 0.50]),
            "{buttons:?}"
        );
    }
}

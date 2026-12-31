//! When scripts reach the desktop, and what becomes of the keys and buttons they hold down.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use common::Stage;
use handos_platform::{Button, fake::InputCall};

const SHIFT: u32 = 42;
const FIST: &str =
    r#"{"right": [{"t": 0, "pose": "open"}, {"t": 0.5}, {"t": 0.6, "pose": "fist"}, {"t": 1}]}"#;

/// Whether shift and the left button are down after these calls.
fn held(calls: &[InputCall], mut down: [bool; 2]) -> [bool; 2] {
    for call in calls {
        match call {
            InputCall::Key(SHIFT, pressed) => down[0] = *pressed,
            InputCall::Button(Button::Left, pressed) => down[1] = *pressed,
            _ => {}
        }
    }
    down
}

fn turn(stage: &mut Stage, state: &str, off: bool) {
    let now_us = stage.inline.now_us();
    let (host, desktop) = (&mut stage.inline.host, &mut stage.inline.desktop);
    match (state, off) {
        ("asleep", true) => host.sleep(now_us, desktop),
        ("asleep", false) => host.wake(now_us, desktop),
        ("paused", _) => host.set_paused(off, now_us, desktop),
        _ => host.set_gestures(!off, now_us, desktop),
    }
}

#[test]
fn scripts_reach_the_desktop_only_while_handos_is_awake() {
    let mut stage = Stage::new(
        r#"
local h = handos
h.every(0.5, function()
  h.desktop.click()
  h.desktop.scroll(0, 10)
  h.desktop.key("ctrl+z")
  h.desktop.key_down("shift")
  h.desktop.pointer.down("right")
  local ok, err = pcall(h.desktop.type, "a")
  print(ok or err.code)
end)
"#,
    );
    for state in ["asleep", "paused", "calibrating"] {
        stage.wait(1.1);
        assert!(stage.input().len() > 10, "before {state}");
        assert_eq!(stage.log().last().unwrap(), "true", "before {state}");

        turn(&mut stage, state, true);
        // Whatever was down is let go of at once, and then nothing happens.
        stage.input();
        let said = stage.log().len();
        stage.wait(1.6);
        assert_eq!(stage.input(), [], "{state}");
        let log = stage.log().split_off(said);
        assert!(log.len() >= 3, "scripts go on: {log:?}");
        assert!(log.iter().all(|line| line == "asleep"), "{state}: {log:?}");
        turn(&mut stage, state, false);
    }
}

#[test]
fn keys_wait_until_the_display_has_the_new_keymap() {
    let mut stage = Stage::new(r#"handos.after(0.1, function() handos.desktop.type("é") end)"#);
    stage.inline.desktop.input.keymap_takes = Duration::from_millis(400);
    stage.wait(0.4);
    let calls = stage.input();
    assert!(matches!(calls[..], [InputCall::Keymap(_)]), "{calls:?}");
    stage.wait(0.4);
    let calls = stage.input();
    let [InputCall::Key(a, true), InputCall::Key(b, false)] = calls[..] else {
        panic!("{calls:?}");
    };
    assert_eq!(a, b);
}

#[test]
fn a_key_is_let_go_of_with_the_flow_that_held_it() {
    let mut stage = Stage::new(
        r#"
local h = handos
local fist = h.gesture.pose({ hand = h.hand.right, is = "fist" })
h.flow("hold", { trigger = fist, timeout = 1 }, function(p)
  h.desktop.key_down("shift")
  h.desktop.pointer.down()
  p:sleep(100)
end)
"#,
    );
    stage.play(FIST);
    let down = held(&stage.input(), [false; 2]);
    assert_eq!(down, [true; 2]);
    stage.wait(1.0);
    assert_eq!(held(&stage.input(), down), [false; 2]);
}

#[test]
fn a_handler_that_fails_lets_go_and_the_others_keep_what_they_hold() {
    let mut stage = Stage::new(
        r#"
local h = handos
local g, right = h.gesture, h.hand.right
h.on(g.present({ hand = "right" }), { began = function() h.desktop.pointer.down() end })
h.on(g.pose({ hand = right, is = "fist" }), function()
  h.desktop.key_down("shift")
  error("oops")
end)
"#,
    );
    stage.failing = true;
    stage.play(FIST);
    let calls = stage.input();
    assert!(calls.contains(&InputCall::Key(SHIFT, true)), "{calls:?}");
    assert_eq!(held(&calls, [false; 2]), [false, true]);
}

//! The standard library, from the camera frame to the mouse button.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{Stage, hands};
use handos_host::Config;
use handos_model::command::Window;
use handos_platform::{
    Button, Prim,
    fake::{InputCall, OverlayCall, SystemCall},
};
use handos_proto::Hand;
use serde_json::json;

const STARTER: &str = handos_script::std_lib::STARTER;

const POINTER: &str = "handos.std.pointer.setup()";

fn close(a: [f64; 2], b: [f64; 2], by: f64) -> bool {
    (a[0] - b[0]).abs() < by && (a[1] - b[1]).abs() < by
}

#[test]
fn a_quick_pinch_clicks_where_the_hand_points() {
    let mut stage = Stage::new(POINTER);
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.5, 0.5], "pose": "ready"}, {"t": 1},
            {"t": 1.1, "pose": "pinch"}, {"t": 1.2}, {"t": 1.3, "pose": "ready"}, {"t": 2}
        ]}"#,
    );
    let buttons = stage.buttons();
    let [(Button::Left, true, down), (Button::Left, false, up)] = buttons[..] else {
        panic!("{buttons:?}");
    };
    assert!(close(down, up, 1.0), "{down:?} {up:?}");
    assert!((500.0..1400.0).contains(&down[0]), "{down:?}");
}

#[test]
fn a_held_pinch_drags_from_where_it_closed() {
    let mut stage = Stage::new(POINTER);
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.4, 0.5], "pose": "ready"}, {"t": 1},
            {"t": 1.1, "pose": "pinch"}, {"t": 1.6}, {"t": 2.4, "at": [0.6, 0.5]}, {"t": 2.6},
            {"t": 2.7, "pose": "ready"}, {"t": 3.2}
        ]}"#,
    );
    let buttons = stage.buttons();
    let [(Button::Left, true, down), (Button::Left, false, up)] = buttons[..] else {
        panic!("{buttons:?}");
    };
    // 0.2 of a picture 0.7 wide that spans the whole output.
    assert!(
        close(up, [down[0] + 0.2 / 0.7 * 1920.0, down[1]], 60.0),
        "{down:?} {up:?}"
    );
}

#[test]
fn a_slow_click_is_still_a_click() {
    let mut stage = Stage::new(POINTER);
    // Held for longer than a tap lasts, and the hand sinks a little with it.
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.5, 0.5], "pose": "ready"}, {"t": 1}, {"t": 1.1, "pose": "pinch"},
            {"t": 1.6, "at": [0.503, 0.505]}, {"t": 1.7, "pose": "ready"}, {"t": 2.2}
        ]}"#,
    );
    let buttons = stage.buttons();
    let [(Button::Left, true, down), (Button::Left, false, up)] = buttons[..] else {
        panic!("{buttons:?}");
    };
    assert_eq!(down, up);
    // Then the pointer goes on with the hand.
    stage.play(r#"{"right": [{"t": 0, "at": [0.7, 0.4], "pose": "ready"}, {"t": 0.5}]}"#);
    let moves = stage.inline.desktop.input.calls.iter();
    let last = moves.rev().find_map(|call| match call {
        InputCall::PointerAbs(_, x, _) => Some(*x),
        _ => None,
    });
    assert!(last.unwrap() > up[0] + 300.0, "{last:?} {up:?}");
}

#[test]
fn a_slow_click_works_at_the_edge_of_the_screen() {
    let mut stage = Stage::new(POINTER);
    // This hand points far beyond the edge, where the pointer stays.
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.05, 0.5], "pose": "ready"}, {"t": 1}, {"t": 1.1, "pose": "pinch"},
            {"t": 1.6, "at": [0.053, 0.505]}, {"t": 1.7, "pose": "ready"}, {"t": 2.2}
        ]}"#,
    );
    let buttons = stage.buttons();
    let [(Button::Left, true, down), (Button::Left, false, up)] = buttons[..] else {
        panic!("{buttons:?}");
    };
    assert_eq!((down, down[0]), (up, 0.0));
}

/// As when it types, lifts a cup or touches a face.
#[test]
fn a_hand_that_shows_its_back_is_no_mouse() {
    let away = r#"{"right": [
        {"t": 0, "at": [0.3, 0.5], "pose": "ready", "turn": 180}, {"t": 0.5, "at": [0.6, 0.5]},
        {"t": 0.6, "pose": "pinch"}, {"t": 0.8}, {"t": 0.9, "pose": "ready"}, {"t": 1.5},
        {"t": 1.6, "pose": "pinch"}, {"t": 2.2}, {"t": 2.6, "at": [0.4, 0.6]}, {"t": 2.7, "pose": "ready"}, {"t": 3},
        {"t": 3.1, "pose": "pinch_middle"}, {"t": 3.6}, {"t": 4, "at": [0.4, 0.3]}, {"t": 4.1, "pose": "ready"},
        {"t": 4.5}
    ]}"#;
    let mut stage = Stage::new(POINTER);
    stage.play(away);
    assert_eq!(stage.input(), []);

    // Then it turns round, and is one again.
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.4, 0.3], "pose": "ready", "turn": 180}, {"t": 0.4, "turn": 0},
            {"t": 0.8, "at": [0.5, 0.5]}, {"t": 0.9, "pose": "pinch"}, {"t": 1}, {"t": 1.1, "pose": "ready"}, {"t": 1.5}
        ]}"#,
    );
    assert_eq!(stage.buttons().len(), 2);

    let mut stage = Stage::new("handos.std.pointer.setup({ back = true })");
    stage.play(away);
    let buttons = stage.buttons();
    assert!(matches!(buttons[..], [_, _, _, _]), "{buttons:?}");
}

#[test]
fn turning_a_palm_edge_on_prevents_a_new_click() {
    let mut stage = Stage::new(POINTER);
    stage.play(
        r#"{"right": [
            {"t": 0, "pose": "ready"}, {"t": 0.4}, {"t": 0.8, "turn": 74}, {"t": 1.3},
            {"t": 1.4, "pose": "pinch"}, {"t": 1.5}, {"t": 1.6, "pose": "ready"}, {"t": 2}
        ]}"#,
    );
    assert!(stage.buttons().is_empty());
}

#[test]
fn a_drag_goes_on_while_the_hand_turns_round() {
    let mut stage = Stage::new(POINTER);
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.4, 0.5], "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"}, {"t": 1.1},
            {"t": 1.5, "at": [0.5, 0.5]}, {"t": 1.9, "at": [0.6, 0.5], "turn": 180}, {"t": 2.2},
            {"t": 2.3, "pose": "ready"}, {"t": 2.8}
        ]}"#,
    );
    let buttons = stage.buttons();
    let [(Button::Left, true, down), (Button::Left, false, up)] = buttons[..] else {
        panic!("{buttons:?}");
    };
    assert!(up[0] > down[0] + 400.0, "{down:?} {up:?}");
}

#[test]
fn a_scroll_goes_on_while_the_hand_turns_round() {
    let mut stage = Stage::new(POINTER);
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.5, 0.6], "pose": "ready_middle"}, {"t": 0.5},
            {"t": 0.6, "pose": "pinch_middle"}, {"t": 1.1},
            {"t": 1.4, "at": [0.5, 0.55]}, {"t": 1.8, "turn": 180},
            {"t": 2.3, "at": [0.5, 0.35]}, {"t": 2.6},
            {"t": 2.7, "pose": "ready_middle"}, {"t": 3.1}
        ]}"#,
    );
    let calls = stage.input();
    let scrolled: f64 = calls
        .iter()
        .map(|call| match call {
            InputCall::Axis(_, dy) => *dy,
            InputCall::Button(..) => panic!("{calls:?}"),
            _ => 0.0,
        })
        .sum();
    // Most of the movement comes after the turn.
    assert!(scrolled > 0.2 / 0.7 * 1080.0, "{scrolled}");
    assert!(calls.contains(&InputCall::AxisStop));
}

#[test]
fn a_finger_that_brushes_the_thumb_does_not_end_a_scroll_or_a_drag() {
    // Down the picture, with both fingers on the thumb for a while.
    let hand = |ready: &str, pinch: &str| {
        hands(&format!(
            r#"{{"right": [
                {{"t": 0, "at": [0.5, 0.3], "pose": "{ready}"}}, {{"t": 0.5}},
                {{"t": 0.6, "pose": "{pinch}"}}, {{"t": 1.2}}, {{"t": 2.4, "at": [0.5, 0.6]}},
                {{"t": 2.6}}, {{"t": 2.7, "pose": "{ready}"}}, {{"t": 3.2}}
            ]}}"#
        ))
    };
    let brush = |finger: usize, thumbed: usize| {
        move |t: f32, hands: &mut [Hand]| {
            for hand in hands.iter_mut().filter(|_| (1.5..2.1).contains(&t)) {
                hand.landmarks[finger] = hand.landmarks[thumbed];
                if let Some(world) = &mut hand.world {
                    world[finger] = world[thumbed];
                }
            }
        }
    };
    let (index, middle) = (8, 12);
    let way = 0.3 / 0.7 * 1080.0;

    let mut stage = Stage::new(POINTER);
    let scroll = hand("ready_middle", "pinch_middle");
    stage.retouch(&scroll, brush(index, middle));
    let calls = stage.input();
    let scrolled = calls.iter().map(|call| match call {
        InputCall::Axis(_, dy) => -*dy,
        InputCall::Button(..) => panic!("{calls:?}"),
        _ => 0.0,
    });
    let scrolled: f64 = scrolled.sum();
    assert!(
        (0.85 * way..way).contains(&scrolled),
        "{scrolled} for {way}"
    );

    let drag = hand("ready", "pinch");
    stage.retouch(&drag, brush(middle, index));
    let calls = &stage.inline.desktop.input.calls;
    let scrolls = |call: &InputCall| matches!(call, InputCall::Axis(..));
    assert!(!calls.iter().any(scrolls), "{calls:?}");
    let buttons = stage.buttons();
    let [(Button::Left, true, down), (Button::Left, false, up)] = buttons[..] else {
        panic!("{buttons:?}");
    };
    assert!(close(up, [down[0], down[1] + way], 60.0), "{down:?} {up:?}");
}

#[test]
fn a_hand_that_disappears_lets_go_of_the_button() {
    let mut stage = Stage::new(POINTER);
    stage.play(
        r#"{"right": [
            {"t": 0, "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"}, {"t": 1.5},
            {"t": 1.5, "gone": true}, {"t": 3}
        ]}"#,
    );
    let pressed: Vec<bool> = stage
        .buttons()
        .iter()
        .map(|(_, pressed, _)| *pressed)
        .collect();
    assert_eq!(pressed, [true, false]);
}

#[test]
fn the_middle_finger_clicks_right_and_scrolls() {
    let mut stage = Stage::new(POINTER);
    stage.play(
        r#"{"right": [
            {"t": 0, "pose": "ready_middle"}, {"t": 1}, {"t": 1.1, "pose": "pinch_middle"},
            {"t": 1.2}, {"t": 1.3, "pose": "ready_middle"}, {"t": 2}
        ]}"#,
    );
    let click = [(Button::Right, true), (Button::Right, false)];
    let buttons = |stage: &mut Stage| -> Vec<_> {
        stage.buttons().iter().map(|(b, p, _)| (*b, *p)).collect()
    };
    assert_eq!(buttons(&mut stage), click);

    // Held for longer than a tap lasts, and the hand sinks a little with it.
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.5, 0.5], "pose": "ready_middle"}, {"t": 1}, {"t": 1.1, "pose": "pinch_middle"},
            {"t": 1.6, "at": [0.503, 0.505]}, {"t": 1.7, "pose": "ready_middle"}, {"t": 2.2}
        ]}"#,
    );
    assert_eq!(buttons(&mut stage), click);

    // The hand waits before it moves, or it moves at once.
    for (wait, up) in [(0.6, 0.6), (0.05, 0.2)] {
        let moves = 0.6 + wait;
        let stays = moves + up;
        stage.play(&format!(
            r#"{{"right": [
                {{"t": 0, "at": [0.5, 0.6], "pose": "ready_middle"}}, {{"t": 0.5}},
                {{"t": 0.6, "pose": "pinch_middle"}}, {{"t": {moves}}},
                {{"t": {stays}, "at": [0.5, 0.45]}}, {{"t": {}}},
                {{"t": {}, "pose": "ready_middle"}}, {{"t": {}}}
            ]}}"#,
            stays + 0.05,
            stays + 0.15,
            stays + 0.5
        ));
        let calls = stage.input();
        let scrolled: f64 = calls
            .iter()
            .map(|call| match call {
                InputCall::Axis(_, dy) => *dy,
                InputCall::Button(..) => panic!("{calls:?}"),
                _ => 0.0,
            })
            .sum();
        // The page goes up with the hand, by 0.15 of a picture 0.7 high that spans the whole
        // output.
        let hand = 0.15 / 0.7 * 1080.0;
        assert!(
            (scrolled - hand).abs() < 0.1 * hand,
            "{scrolled} for {hand}"
        );
        assert!(calls.contains(&InputCall::AxisStop), "{calls:?}");
    }
}

#[test]
fn a_palm_wakes_and_a_fist_sends_to_sleep() {
    let mut stage = Stage::asleep(STARTER, Default::default(), Config::default());
    assert_eq!(stage.mode(), "sleep");
    stage.play(r#"{"right": [{"t": 0, "pose": "fist"}, {"t": 1}]}"#);
    stage.play(r#"{"right": [{"t": 0, "pose": "open", "turn": 180}, {"t": 1}]}"#);
    assert_eq!(
        stage.mode(),
        "sleep",
        "neither a fist nor the back of a hand"
    );
    stage.play(r#"{"right": [{"t": 0, "pose": "open", "roll": 100}, {"t": 1}]}"#);
    assert_eq!(stage.mode(), "sleep", "a hand on its side");
    stage.wait(1.0).play(
        r#"{"right": [
            {"t": 0, "at": [0.4, 0.5], "pose": "open"}, {"t": 0.3, "at": [0.55, 0.5]}, {"t": 0.6, "at": [0.4, 0.5]},
            {"t": 0.9, "at": [0.55, 0.5]}, {"t": 1.2, "at": [0.4, 0.5]}, {"t": 1.5, "at": [0.55, 0.5]}
        ]}"#,
    );
    assert_eq!(stage.mode(), "sleep", "a hand that waves");
    stage.play(
        r#"{"right": [{"t": 0, "pose": "open", "roll": 100}, {"t": 1}, {"t": 1.3, "roll": 0}, {"t": 1.5}]}"#,
    );
    assert_eq!(stage.mode(), "default", "that then stands up");
    stage.play(r#"{"right": [{"t": 0, "pose": "fist"}, {"t": 0.6}]}"#);
    assert_eq!(stage.mode(), "default", "a short fist");
    stage.play(r#"{"right": [{"t": 0, "pose": "open"}, {"t": 0.5}, {"t": 0.6, "pose": "fist"}, {"t": 2}]}"#);
    assert_eq!(stage.mode(), "sleep");
    assert!(stage.buttons().is_empty());
}

#[test]
fn it_falls_asleep_when_nobody_is_there() {
    let mut stage = Stage::new("handos.std.clutch.setup({ auto_sleep = 5 })");
    stage.wait(4.0);
    assert_eq!(stage.mode(), "default");
    stage.wait(2.0);
    assert_eq!(stage.mode(), "sleep");
    // The badge fades out, and with it everything on the screen.
    stage.wait(6.0);
    assert_eq!(stage.drawn(), 0);
}

const NOTE: &str = r##"
    handos.std.setup({ pointer = {}, items = true })
    handos.std.note({ at = handos.point.output(nil, 0.5, 0.5), text = "سلام دنیا" })
"##;

/// `HERE` is over the note, about to take it.
fn over_the_note(hands: &str) -> String {
    hands.replace("HERE", r#""tip": [0.5, 0.5], "pose": "ready""#)
}

/// The place of the only thing on the canvas.
fn place(stage: &Stage) -> Option<[f32; 2]> {
    stage.inline.host.items().next().map(|(_, item)| item.at)
}

#[test]
fn a_note_is_picked_up_and_put_down() {
    let mut stage = Stage::new(NOTE);
    stage.wait(0.2);
    let start = place(&stage).unwrap();
    assert!((start[0] - 960.0).abs() < 1.0 && (start[1] - 540.0).abs() < 1.0);
    stage.play(&over_the_note(
        r#"{"right": [
            {"t": 0, HERE}, {"t": 1}, {"t": 1.1, "pose": "pinch"},
            {"t": 1.4}, {"t": 2.4, "at": [0.7, 0.4]}, {"t": 2.6}, {"t": 2.7, "pose": "ready"},
            {"t": 3.5, "at": [0.3, 0.7]}, {"t": 4}
        ]}"#,
    ));
    let end = place(&stage).unwrap();
    let moved = [end[0] - start[0], end[1] - start[1]];
    assert!(
        moved[0] > 300.0 && moved[1] < -150.0,
        "{start:?} to {end:?}"
    );
    // The hand was busy with the note, so the mouse stayed out of it.
    assert!(stage.buttons().is_empty());
}

#[test]
fn a_double_pinch_types_the_note_into_the_window_under_it() {
    let mut stage = Stage::new(NOTE);
    stage.windows(vec![Window {
        id: "1".into(),
        app: "org.gnome.TextEditor".into(),
        rect: [0.0, 0.0, 1920.0, 1080.0],
        ..Window::default()
    }]);
    stage.play(&over_the_note(
        r#"{"right": [
            {"t": 0, HERE}, {"t": 1},
            {"t": 1.06, "pose": "pinch"}, {"t": 1.14}, {"t": 1.2, "pose": "ready"}, {"t": 1.26},
            {"t": 1.32, "pose": "pinch"}, {"t": 1.4}, {"t": 1.46, "pose": "ready"}, {"t": 2.5}
        ]}"#,
    ));
    let input = stage.input();
    let keymap = |call: &InputCall| matches!(call, InputCall::Keymap(xkb) if xkb.contains("U0633"));
    assert!(input.iter().any(keymap), "a keyboard that has the letters");
    let pressed = input
        .iter()
        .filter(|c| matches!(c, InputCall::Key(_, true)));
    assert_eq!(pressed.count(), "سلام دنیا".chars().count());
    let clicks = input.iter().filter(|c| matches!(c, InputCall::Button(..)));
    assert_eq!(clicks.count(), 2, "one click, for the focus");
}

#[test]
fn an_item_is_adopted_without_a_tag_and_need_not_be_typed() {
    let mut stage = Stage::new(
        r#"
        local h = handos
        local text = h.canvas.text({ text = "mine", at = h.point.output(0.5, 0.5) })
        h.std.items.adopt(text, { insert = false, on_drop = function() print("dropped") end })
        "#,
    );
    let twice = r#"{"right": [
        {"t": 0, HERE}, {"t": 1},
        {"t": 1.06, "pose": "pinch"}, {"t": 1.14}, {"t": 1.2, "pose": "ready"}, {"t": 1.26},
        {"t": 1.32, "pose": "pinch"}, {"t": 1.4}, {"t": 1.46, "pose": "ready"}, {"t": 2.5}
    ]}"#;
    stage.play(&over_the_note(twice));
    assert!(stage.input().is_empty(), "nothing is typed or clicked");
    assert_eq!(stage.log(), ["dropped", "dropped"]);
}

#[test]
fn a_shake_throws_the_note_away() {
    let mut stage = Stage::new(NOTE);
    stage.play(&over_the_note(
        r#"{"right": [
            {"t": 0, HERE}, {"t": 1}, {"t": 1.1, "pose": "pinch"},
            {"t": 1.5}, {"t": 1.6, "at": [0.6, 0.58]}, {"t": 1.72, "at": [0.4, 0.58]},
            {"t": 1.84, "at": [0.6, 0.58]}, {"t": 1.96, "at": [0.4, 0.58]},
            {"t": 2.08, "at": [0.6, 0.58]}, {"t": 2.2, "at": [0.4, 0.58]},
            {"t": 2.32, "at": [0.5, 0.58]}, {"t": 3}
        ]}"#,
    ));
    assert_eq!(place(&stage), None);
}

/// Some six centimetres to and fro for a second, as people do when nobody shows them how.
#[test]
fn a_shake_counts_once_at_every_natural_speed() {
    for fps in [15, 24, 30] {
        for hz in [3.0, 4.0, 5.0, 6.0_f32] {
            let mut stage = Stage::new(
                "handos.on(handos.gesture.motion({ kind = 'shake' }), function() print('shake') end)",
            );
            stage.fps = fps;
            let turns = (0..=(2.0 * hz) as u32).map(|i| {
                let x = if i % 2 == 0 { 0.445 } else { 0.555 };
                format!(
                    r#"{{"t": {}, "at": [{x}, 0.5]}}"#,
                    1.0 + i as f32 / (2.0 * hz)
                )
            });
            let turns: Vec<String> = turns.collect();
            stage.play(&format!(
                r#"{{"right": [{{"t": 0, "at": [0.445, 0.5]}}, {}, {{"t": 3}}]}}"#,
                turns.join(", ")
            ));
            assert_eq!(stage.log(), ["shake"], "{hz} Hz at {fps} pictures a second");
        }
    }
}

#[test]
fn drawing_starts_and_ends_with_a_peace_sign() {
    let mut stage = Stage::new(
        r#"
        handos.std.pointer.setup()
        handos.std.draw.setup({
            on_loop = function(stroke, region) print("loop") stroke:remove() end,
            on_stroke = function() print("stroke") end,
        })
        "#,
    );
    stage.play(r#"{"right": [{"t": 0, "at": [0.5, 0.3], "pose": "peace"}, {"t": 0.8}]}"#);
    assert_eq!(stage.mode(), "draw");
    // A circle, then a line.
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.5, 0.35], "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"},
            {"t": 0.8}, {"t": 1.0, "at": [0.6, 0.5]}, {"t": 1.2, "at": [0.5, 0.65]},
            {"t": 1.4, "at": [0.4, 0.5]}, {"t": 1.6, "at": [0.5, 0.35]}, {"t": 1.8},
            {"t": 1.9, "pose": "ready"}, {"t": 2.3, "at": [0.3, 0.6]}, {"t": 2.5},
            {"t": 2.6, "pose": "pinch"}, {"t": 2.8}, {"t": 3.4, "at": [0.7, 0.6]}, {"t": 3.6},
            {"t": 3.7, "pose": "ready"}, {"t": 4.2}
        ]}"#,
    );
    assert_eq!(stage.log(), ["loop", "stroke"]);
    assert_eq!(stage.items(), 1);
    assert!(stage.buttons().is_empty(), "the pen is no mouse");
    stage.play(
        r#"{"right": [
            {"t": 0, "at": [0.5, 0.5], "pose": "open"}, {"t": 0.4}, {"t": 0.5, "at": [0.6, 0.5]},
            {"t": 0.62, "at": [0.4, 0.5]}, {"t": 0.74, "at": [0.6, 0.5]},
            {"t": 0.86, "at": [0.4, 0.5]}, {"t": 0.98, "at": [0.6, 0.5]},
            {"t": 1.1, "at": [0.4, 0.5]}, {"t": 1.22, "at": [0.5, 0.5]}, {"t": 2}
        ]}"#,
    );
    assert_eq!(stage.items(), 0);
    stage.play(r#"{"right": [{"t": 0, "at": [0.5, 0.3], "pose": "open"}, {"t": 0.5}, {"t": 0.7, "pose": "peace"}, {"t": 1.6}]}"#);
    assert_eq!(stage.mode(), "default");
}

#[test]
fn speech_becomes_text() {
    let answers = [(
        "stt.transcribe".to_owned(),
        vec![json!({"text": "five words"})],
    )];
    let mut stage = Stage::with(
        r#"
        local h = handos
        local release = h.gesture.none({ h.gesture.pinch({ hand = "left" }) })
        h.flow("say", { trigger = h.gesture.pinch({ hand = "left" }) }, function(p, e)
            local text = h.std.voice.dictate(p, { stop = release, at = h.hand.left.index.tip, max = 10 })
            print(text)
        end)
        "#,
        answers.into(),
        Config::default(),
    );
    stage.play(
        r#"{"left": [
            {"t": 0, "at": [0.3, 0.5], "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"},
            {"t": 1.6}
        ]}"#,
    );
    assert!(stage.items() > 0, "a waveform");
    assert!(stage.log().is_empty());
    stage.play(r#"{"left": [{"t": 0, "at": [0.3, 0.5], "pose": "pinch"}, {"t": 0.1, "pose": "ready"}, {"t": 0.5}]}"#);
    assert!(stage.log().is_empty(), "the provider still thinks");
    assert!(stage.items() > 0, "a spinner");
    stage.play(r#"{"left": [{"t": 0, "at": [0.3, 0.5], "pose": "ready"}, {"t": 1}]}"#);
    assert_eq!(stage.log(), ["five words"]);
    assert_eq!(stage.items(), 0);
    let jobs = format!("{:?}", stage.inline.services.jobs());
    // Pressed for a little more than a second.
    assert!(jobs.contains("AudioClip(1."), "{jobs}");
}

#[test]
fn a_recording_ends_after_its_longest_time() {
    let mut stage = Stage::new(
        r#"
        handos.flow("listen", { trigger = handos.gesture.pinch({ hand = "left" }) }, function(p)
            local audio = handos.std.voice.record(p, { max = 1 })
            print(string.format("%.0f", audio.duration))
        end)
        "#,
    );
    let start = r#"{"left": [
        {"t": 0, "at": [0.3, 0.5], "pose": "ready"}, {"t": 0.5}, {"t": 0.6, "pose": "pinch"}, {"t": 1}
    ]}"#;
    stage.play(start);
    assert!(stage.log().is_empty());
    stage.wait(1.0);
    assert_eq!(stage.log(), ["1"]);
}

/// The shapes on the screen.
fn shapes(stage: &Stage) -> Vec<Prim> {
    match stage.inline.desktop.overlay.calls.last() {
        Some(OverlayCall::Draw(_, list)) => list.0.clone(),
        _ => Vec::new(),
    }
}

/// How much of each circle is drawn, and how far it is turned.
fn circles(stage: &Stage) -> Vec<(f32, f32)> {
    let circle = |prim: &Prim| match prim {
        Prim::Ellipse { panel, sweep } => Some((*sweep, panel.rotation)),
        _ => None,
    };
    shapes(stage).iter().filter_map(circle).collect()
}

#[test]
fn a_ring_shows_how_far_something_has_come() {
    let mut stage = Stage::new(
        r#"
        local h = handos
        local half = h.std.ring({ at = h.point.output(0.2, 0.5), value = 0.5 })
        h.std.ring({ at = h.point.output(0.8, 0.5), value = h.signal.timer(2) })
        h.after(1.5, function() half:remove() end)
        "#,
    );
    stage.wait(1.0);
    // Each has its whole track below.
    let [(1.0, _), (0.5, _), (1.0, _), (moving, _)] = circles(&stage)[..] else {
        panic!("{:?}", circles(&stage));
    };
    assert!((moving - 0.5).abs() < 0.05, "{moving}");
    stage.wait(2.0);
    let done: Vec<f32> = circles(&stage).iter().map(|(sweep, _)| *sweep).collect();
    assert_eq!(done, [1.0, 1.0], "the other one is gone as a whole");
}

#[test]
fn a_spinner_turns_once_a_second() {
    let mut stage = Stage::new(
        r#"
        local spinner = handos.std.spinner({ at = handos.point.output(0.5, 0.5) })
        handos.after(1, function() spinner:remove() end)
        "#,
    );
    stage.wait(0.2);
    let [track, (part, before)] = circles(&stage)[..] else {
        panic!("{:?}", circles(&stage));
    };
    assert_eq!(track.0, 1.0);
    assert!(part < 0.5);
    // Nine frames.
    stage.wait(0.26);
    let turned = circles(&stage)[1].1 - before;
    assert!(
        (turned - 0.3 * std::f32::consts::TAU).abs() < 0.1,
        "{turned}"
    );
    stage.wait(1.0);
    assert_eq!((stage.items(), circles(&stage).len()), (0, 0));
}

#[test]
fn a_waveform_rises_with_its_level() {
    let mut stage = Stage::new(
        r#"
        local h = handos
        -- Silence for a second, then somebody shouts.
        local level = h.signal.timer(2):remap(0.5, 0.51, 0, 1):clamp(0, 1)
        h.std.waveform({ at = h.point.output(0.5, 0.5), level = level, bars = 5, size = { 100, 60 } })
        "#,
    );
    let bars = |stage: &Stage| -> Vec<f32> {
        let bar = |prim: &Prim| match prim {
            Prim::Rect(panel) if panel.size[0] == 10.0 => Some(panel.size[1]),
            _ => None,
        };
        shapes(stage).iter().filter_map(bar).collect()
    };
    stage.wait(0.8);
    assert_eq!(bars(&stage), [10.0; 5]);
    stage.wait(1.0);
    let [a, b, c, d, e] = bars(&stage)[..] else {
        panic!("{:?}", bars(&stage));
    };
    assert!(
        (c - 60.0).abs() < 1.0 && b < c && a < b,
        "{a} {b} {c} {d} {e}"
    );
    assert!(
        (a - e).abs() < 0.1 && (b - d).abs() < 0.1,
        "{a} {b} {c} {d} {e}"
    );
}

#[test]
fn notes_have_names_and_scales() {
    let mut stage = Stage::new(
        r#"
        local m = handos.std.music
        print(m.name(60), m.name(75), m.number("E♭5"), m.number("C4"), m.number("F#3"))
        print(table.concat(m.scale("C", "minor_pentatonic", 60, 75), " "))
        print(table.concat(m.scale("A", "major", 57, 69), " "))
        "#,
    );
    stage.wait(0.1);
    assert_eq!(
        stage.log(),
        [
            "C4 E♭5 75 60 54",
            "60 63 65 67 70 72 75",
            "57 59 61 62 64 66 68 69"
        ]
    );
}

#[test]
fn nothing_is_asked_of_the_desktop_while_asleep() {
    // With its back to the camera: a palm would wake it.
    let script = "handos.std.setup({ pointer = { back = true } })";
    let click = r#"{"right": [
        {"t": 0, "at": [0.3, 0.5], "pose": "ready", "turn": 180}, {"t": 0.4, "at": [0.6, 0.5]},
        {"t": 0.5, "pose": "pinch"}, {"t": 0.6}, {"t": 0.7, "pose": "ready"}, {"t": 1.2}
    ]}"#;
    let mut awake = Stage::new(script);
    awake.play(click);
    assert_eq!(awake.buttons().len(), 2, "this is no click");

    let mut stage = Stage::asleep(script, Default::default(), Config::default());
    stage.play(click);
    assert!(stage.inline.desktop.input.calls.is_empty());
    let asked = |call: &&SystemCall| !matches!(call, SystemCall::Windows);
    assert_eq!(
        stage
            .inline
            .desktop
            .system
            .calls
            .iter()
            .filter(asked)
            .count(),
        0
    );
}

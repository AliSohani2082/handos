//! The starter script with recordings of a real person's hands.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::{collections::BTreeMap, fs::File, ops::RangeInclusive};

use common::{Stage, output, recording, repository};
use handos_hands::features::{PinchModel, PinchSpace};
use handos_host::{Config, Guarded};
use handos_platform::{
    Button, Input as _, OutputId,
    fake::{FakeDesktop, OverlayCall},
};
use handos_proto::HandFrame;
use handos_script::{Bundle, std_lib::STARTER};
use serde_json::json;

const POINTER: &str = "handos.std.pointer.setup()";

/// When the person was asked to do it, in a recording.
fn windows(name: &str) -> Vec<RangeInclusive<u64>> {
    let labels = File::open(repository(&format!("traces/{name}.reps.json"))).unwrap();
    let labels: serde_json::Value = serde_json::from_reader(labels).unwrap();
    let windows = labels["reps"].as_array().unwrap().iter();
    windows
        .map(|w| w["start_us"].as_u64().unwrap()..=w["end_us"].as_u64().unwrap())
        .collect()
}

/// The recordings are from before there was a hand box.
fn whole_picture() -> Config {
    Config {
        mapping_box: [[0.0; 2], [1.0; 2]],
        ..Config::default()
    }
}

/// 50 real clicks, of which the pointer of milestone 1 caught 49, with 2 presses elsewhere.
#[test]
fn the_pointer_clicks_when_a_person_does() {
    let windows = windows("click-good");
    let mut stage = Stage::with(POINTER, BTreeMap::new(), whole_picture());
    let mut hits = vec![false; windows.len()];
    let mut elsewhere = 0;
    for frame in recording("click-good") {
        let t = frame.t_capture_us;
        stage.inline.frame(&frame, t);
        for (button, pressed, _) in stage.buttons() {
            assert_eq!(button, Button::Left);
            if !pressed {
                continue;
            }
            match windows.iter().position(|w| w.contains(&t)) {
                Some(w) if !hits[w] => hits[w] = true,
                _ => elsewhere += 1,
            }
        }
    }
    stage.no_errors();
    let hits = hits.into_iter().filter(|hit| *hit).count();
    println!("{hits} of {} clicks, {elsewhere} elsewhere", windows.len());
    assert!(hits >= 49 && elsewhere <= 2, "{hits}, {elsewhere}");
}

/// 50 times somebody pinched the tip of their open left hand's index finger and pulled. The first
/// four times the pinch closed two finger widths away from it.
#[test]
fn a_word_comes_off_the_finger_when_a_person_plucks_it() {
    let windows = windows("pluck-good");
    let script = r#"
        local h, g = handos, handos.gesture
        local function put(finger)
            local word = h.canvas.text({ text = finger.name, at = finger.tip, offset = { 0, -20 } })
            h.interact.grab(word, {
                by = g.pinch({ hand = h.hand.right }),
                detach = true,
                on_detach = function()
                    print(finger.name)
                    put(finger)
                end,
                on_drop = function(item)
                    item:remove()
                end,
            })
        end
        for _, finger in h.hand.left.fingers do
            put(finger)
        end
    "#;
    let mut stage = Stage::with(script, BTreeMap::new(), whole_picture());
    let mut plucked = vec![false; windows.len()];
    for frame in recording("pluck-good") {
        let t = frame.t_capture_us;
        stage.inline.frame(&frame, t);
        stage.no_errors();
        for finger in stage.log() {
            assert_eq!(finger, "index");
            let window = windows.iter().position(|w| w.contains(&t));
            plucked[window.expect("nobody plucked anything")] = true;
        }
        stage.inline.notices.clear();
    }
    let plucked = plucked.into_iter().filter(|plucked| *plucked).count();
    println!("{plucked} of {} plucks", windows.len());
    assert!(plucked >= 45, "{plucked}");
}

/// Nobody pinches in these: a forefinger touches the other palm, and in the second one both hands
/// close loosely for a moment. The thumb comes to lie on the bent fingers each time.
#[test]
fn a_hand_that_points_or_closes_pinches_nothing() {
    let script = r#"
        local h = handos
        for _, hand in { h.hand.left, h.hand.right } do
            for _, finger in { "index", "middle", "ring", "pinky" } :: { FingerName } do
                h.on(h.gesture.pinch({ hand = hand, finger = finger }):tap(0.4), function()
                    print(hand.side, finger)
                end)
            end
        end
    "#;
    for name in ["palm-good", "live-check"] {
        let mut stage = Stage::with(script, BTreeMap::new(), whole_picture());
        for frame in recording(name) {
            stage.inline.frame(&frame, frame.t_capture_us);
        }
        stage.no_errors();
        assert_eq!(stage.log(), [""; 0], "{name}");
    }
}

/// The gesture that wakes handOs, for each hand on its own. The left one is held open to be plucked.
#[test]
fn a_hand_that_plucks_does_not_wake_it() {
    let windows = windows("pluck-good");
    let script = r#"
        local h, g = handos, handos.gesture
        for side, hand in { left = h.hand.left, right = h.hand.right } do
            local palm = g.all({
                g.pose({ hand = hand, is = "open" }),
                g.facing({ hand = hand, side = "palm" }),
            })
            h.on(palm:hold(0.5), function()
                print(side)
            end)
        end
    "#;
    let mut stage = Stage::with(script, BTreeMap::new(), whole_picture());
    let mut left = 0;
    for frame in recording("pluck-good") {
        let t = frame.t_capture_us;
        stage.inline.frame(&frame, t);
        for hand in stage.log() {
            left += usize::from(hand == "left");
            let plucking = windows.iter().any(|w| w.contains(&t));
            assert!(hand == "left" || !plucking, "the right hand at {t} µs");
        }
        stage.inline.notices.clear();
    }
    assert!(left > 0, "nobody held a palm up");
}

/// Two outputs, of which the right one has the focus.
fn two_outputs(wake: &str) -> Stage {
    let outputs = vec![
        output(1, "eDP-1", [0, 0, 1920, 1080]),
        output(2, "HDMI-A-1", [1920, 0, 1920, 1080]),
    ];
    let settings = json!({
        "pointer": { "hand": "right", "scroll_gain": 1.0 },
        "clutch": { "wake": wake },
    });
    let mut stage = Stage::on(
        outputs,
        STARTER,
        BTreeMap::new(),
        Config::default(),
        settings,
    );
    stage.inline.desktop.system.focused_output = Some("HDMI-A-1".into());
    stage
}

#[test]
fn palms_wake_it_on_the_focused_output_and_closing_clears_that() {
    let mut stage = two_outputs("open_palm");
    let mut woke = 0;
    let mut asleep = true;
    for frame in recording("palm-good") {
        stage.inline.frame(&frame, frame.t_capture_us);
        woke += usize::from(asleep && !stage.inline.host.asleep());
        asleep = stage.inline.host.asleep();
        if !asleep {
            assert_eq!(stage.inline.host.target(), Some("HDMI-A-1"));
        }
    }
    stage.no_errors();
    assert!(woke >= 1, "no palm woke it");
    let now_us = stage.inline.now_us();
    stage.inline.host.close(now_us, &mut stage.inline.desktop);

    let desktop = &stage.inline.desktop;
    let draws = desktop.overlay.calls.iter().filter_map(|call| match call {
        OverlayCall::Draw(id, _) => Some(*id),
        OverlayCall::Clear(_) => None,
    });
    let draws: Vec<_> = draws.collect();
    assert!(draws.len() > 100, "{} draws", draws.len());
    // The badge says "asleep" on the first output until the focus is known.
    let elsewhere = draws.iter().filter(|id| **id != OutputId(2)).count();
    assert!(elsewhere <= 1, "{elsewhere} draws on the other output");
    assert_eq!(
        desktop.overlay.calls.last(),
        Some(&OverlayCall::Clear(OutputId(2)))
    );
    assert!(desktop.input.held().is_empty());
}

#[test]
fn with_the_hotkey_alone_no_palm_wakes() {
    let mut stage = two_outputs("hotkey");
    for frame in recording("palm-good") {
        stage.inline.frame(&frame, frame.t_capture_us);
        assert!(stage.inline.host.asleep());
    }
    stage.no_errors();
    assert!(stage.input().is_empty());
}

/// The click recording up to a moment in a drag, and the frames after it.
fn dragging() -> (Stage, Vec<HandFrame>) {
    let mut frames = recording("click-good");
    let mut stage = Stage::new(POINTER);
    for i in 0..frames.len() {
        stage.inline.frame(&frames[i], frames[i].t_capture_us);
        if !stage.inline.desktop.input.held().is_empty() {
            return (stage, frames.split_off(i + 1));
        }
    }
    panic!("the recording never held a button for a frame");
}

#[test]
fn whatever_ends_a_drag_lifts_the_button() {
    type End = fn(&mut Stage);
    let ends: [(&str, End); 6] = [
        ("sleep", |stage| {
            let now_us = stage.inline.now_us();
            stage.inline.host.sleep(now_us, &mut stage.inline.desktop);
        }),
        ("the tracker is lost", |stage| {
            let now_us = stage.inline.now_us();
            let desktop = &mut stage.inline.desktop;
            stage.inline.host.lose_hands(now_us, desktop);
        }),
        ("another calibration", |stage| {
            let now_us = stage.inline.now_us();
            let config = Config {
                pinch: PinchModel {
                    space: PinchSpace::Image,
                    open_hu: 1.2,
                    closed_hu: 0.1,
                },
                ..stage.inline.host.config().clone()
            };
            let desktop = &mut stage.inline.desktop;
            stage.inline.host.configure(config, now_us, desktop);
        }),
        ("gestures are off", |stage| {
            let now_us = stage.inline.now_us();
            let desktop = &mut stage.inline.desktop;
            stage.inline.host.set_gestures(false, now_us, desktop);
        }),
        ("new scripts", |stage| {
            stage.inline.load(Bundle::from_source(POINTER)).unwrap();
        }),
        ("the end", |stage| {
            let now_us = stage.inline.now_us();
            stage.inline.host.close(now_us, &mut stage.inline.desktop);
        }),
    ];
    for (name, end) in ends {
        let (mut stage, _) = dragging();
        end(&mut stage);
        assert!(stage.inline.desktop.input.held().is_empty(), "{name}");
        stage.no_errors();
    }
}

#[test]
fn a_calibration_sees_hands_but_the_desktop_does_not() {
    let (mut stage, rest) = dragging();
    let now_us = stage.inline.now_us();
    let desktop = &mut stage.inline.desktop;
    stage.inline.host.set_gestures(false, now_us, desktop);
    stage.inline.desktop.input.calls.clear();
    stage.inline.desktop.overlay.calls.clear();
    for frame in &rest[..60] {
        stage.inline.frame(frame, frame.t_capture_us);
    }
    let FakeDesktop { overlay, input, .. } = &stage.inline.desktop;
    assert!(input.calls.is_empty(), "{:?}", input.calls);
    assert!(overlay.calls.is_empty(), "{:?}", overlay.calls);
    assert!(stage.inline.host.hands().right.is_some());
}

/// The daemon's last line of defence, should the host ever forget a button.
#[test]
fn the_guard_lifts_what_the_host_forgot() {
    let (stage, _) = dragging();
    let mut guard = Guarded::new(stage.inline.desktop);
    guard.button(Button::Left, true);
    guard.release_all();
    assert!(guard.inner().input.held().is_empty());
}

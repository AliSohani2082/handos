//! How often handOs wants to see the hands.
#![allow(clippy::unwrap_used, reason = "tests fail loudly on setup errors")]

mod common;

use common::Stage;
use handos_host::{Config, Rate};
use handos_script::std_lib::STARTER;

/// Two hands on a keyboard. One of them goes to the mouse and back.
const DESK_WORK: &str = r#"{
    "left": [{"t": 0, "at": [0.35, 0.8], "pose": "ready", "turn": 180}, {"t": 1, "at": [0.37, 0.8]}, {"t": 6}],
    "right": [{"t": 0, "at": [0.6, 0.8], "pose": "ready", "turn": 180}, {"t": 2}, {"t": 3, "at": [0.85, 0.75]},
        {"t": 4, "at": [0.83, 0.77]}, {"t": 5, "at": [0.6, 0.8]}, {"t": 6}]
}"#;
const PALM: &str = r#"{"right": [{"t": 0, "pose": "open"}, {"t": 0.75}]}"#;

fn asleep(script: &str) -> Stage {
    Stage::asleep(script, Default::default(), Config::default())
}

fn share(asked: &[Rate], rate: Rate) -> f32 {
    asked.iter().filter(|asked| **asked == rate).count() as f32 / asked.len() as f32
}

#[test]
fn hands_get_only_a_glance_while_it_sleeps() {
    let mut stage = asleep(STARTER);
    let asked = stage.watch(DESK_WORK);
    // At first it has to find out whose hands these are.
    assert_eq!(asked[..2], [Rate::Half; 2]);
    assert!(
        asked[2..].iter().all(|rate| *rate == Rate::Idle),
        "{asked:?}"
    );
    assert!(asked.len() < 35, "{} pictures in six seconds", asked.len());
    assert_eq!(stage.mode(), "sleep");

    let mut awake = Stage::new(STARTER);
    assert_eq!(share(&awake.watch(DESK_WORK), Rate::Idle), 0.0);
}

#[test]
fn a_palm_wakes_it_in_time() {
    for before in [DESK_WORK, r#"{"steps": [{"t": 6, "say": ""}]}"#] {
        let mut stage = asleep(STARTER);
        let asked = stage.watch(before);
        assert_eq!(asked.last(), Some(&Rate::Idle));
        // Half a second, and not much more.
        let asked = stage.watch(PALM);
        assert_eq!(stage.mode(), "default", "{asked:?}");
    }
}

#[test]
fn a_held_palm_stays_blocked_across_one_missing_idle_picture() {
    let mut stage = Stage::new(STARTER);
    stage.watch(PALM);
    let now = stage.inline.now_us();
    stage.inline.host.sleep(now, &mut stage.inline.desktop);
    stage.inline.settle();
    assert_eq!(stage.watch(PALM).last(), Some(&Rate::Idle));
    let empty = r#"{"steps": [{"t": 0.01, "say": ""}]}"#;
    assert_eq!(stage.watch(empty), [Rate::Idle]);
    stage.watch(PALM);
    assert_eq!(stage.mode(), "sleep");

    // Taking the hand away long enough and showing it again really should wake.
    stage.watch(r#"{"steps": [{"t": 1, "say": ""}]}"#);
    stage.watch(PALM);
    assert_eq!(stage.mode(), "default");
}

#[test]
fn a_quick_way_to_wake_it_is_not_missed() {
    let mut stage = asleep(
        "local h, g = handos, handos.gesture
        h.on(g.motion({ kind = 'swipe', hand = h.hand.any }), h.mode.wake, { mode = 'sleep' })",
    );
    let asked = stage.watch(DESK_WORK);
    assert_eq!(share(&asked, Rate::Idle), 0.0, "{asked:?}");
    stage.watch(r#"{"right": [{"t": 0, "at": [0.3, 0.5], "pose": "open"}, {"t": 1}, {"t": 1.2, "at": [0.7, 0.5]}, {"t": 1.5}]}"#);
    assert_eq!(stage.mode(), "default");
}

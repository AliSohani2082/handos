//! Badge, toasts, rings, dots, the recording sign and the HUD.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::Chars;
use handos_model::{
    command::{Feedback as Change, Level},
    snapshot::OutputView,
};
use handos_render::{DisplayList, Prim};
use handos_scene::{Badge, Feedback, Tone};

const S: u64 = 1_000_000;

fn draw(feedback: &mut Feedback, now_us: u64) -> Vec<Prim> {
    let outputs = [("a", 0.0, false), ("b", 1000.0, true)].map(|(name, x, primary)| OutputView {
        name: name.into(),
        rect: [x, 0.0, 1000.0, 600.0],
        primary,
    });
    let mut out = DisplayList::default();
    feedback.render(&outputs, now_us, &mut Chars, &mut out);
    out.0
}

fn texts(prims: &[Prim]) -> Vec<(String, [f32; 2], f32)> {
    prims
        .iter()
        .filter_map(|prim| match prim {
            Prim::Text {
                run, center, rgba, ..
            } => Some((run.text.clone(), *center, rgba[3])),
            _ => None,
        })
        .collect()
}

#[test]
fn the_badge_sits_top_right_on_the_primary_output_and_grows_faint() {
    let mut feedback = Feedback::default();
    assert!(!feedback.animating());
    let badge = Badge {
        text: "draw".into(),
        tone: Tone::Normal,
    };
    feedback.badge(badge.clone());
    assert!(feedback.animating());
    let (text, at, bright) = texts(&draw(&mut feedback, 10 * S))[0].clone();
    assert_eq!(text, "draw");
    assert!(at[0] > 1900.0 && at[0] < 2000.0 && at[1] < 50.0, "{at:?}");
    let faint = texts(&draw(&mut feedback, 16 * S))[0].2;
    assert!(faint < bright * 0.5 && faint > 0.1);
    assert!(!feedback.animating());
    // The same badge again is no change; another one is.
    feedback.badge(badge);
    assert_eq!(texts(&draw(&mut feedback, 17 * S))[0].2, faint);
    feedback.badge(Badge {
        text: "no camera".into(),
        tone: Tone::Warning,
    });
    assert!(texts(&draw(&mut feedback, 18 * S))[0].2 > 0.9);
}

#[test]
fn toasts_stack_count_up_and_expire() {
    let mut feedback = Feedback::default();
    feedback.toast("saved", Level::Info, 0);
    feedback.toast("broken", Level::Error, 0);
    feedback.toast("saved", Level::Info, S);
    feedback.toast("saved", Level::Warn, S);
    let shown = texts(&draw(&mut feedback, 2 * S));
    let words: Vec<&str> = shown.iter().map(|(text, ..)| text.as_str()).collect();
    assert_eq!(words, ["saved  ×2", "broken", "saved"]);
    assert!(shown.windows(2).all(|pair| pair[0].1[1] < pair[1].1[1]));
    assert!(shown.iter().all(|(_, at, _)| (at[0] - 1508.0).abs() < 1.0));
    assert!(feedback.animating());
    assert_eq!(
        texts(&draw(&mut feedback, 6 * S)).len(),
        1,
        "errors stay longer"
    );
    assert!(draw(&mut feedback, 9 * S).is_empty());
    assert!(!feedback.animating());
    for i in 0..10 {
        feedback.toast(&i.to_string(), Level::Info, 10 * S);
    }
    assert_eq!(texts(&draw(&mut feedback, 11 * S)).len(), 4);
}

#[test]
fn switches_hide_the_dot_and_the_ring_but_never_the_recording_sign() {
    let mut feedback = Feedback::default();
    feedback.recording(true);
    let sign = draw(&mut feedback, S).len();
    assert_eq!(texts(&draw(&mut feedback, S))[0].0, "mic");
    assert!(feedback.animating());
    let gestures = |feedback: &mut Feedback| {
        feedback.pinch([100.0, 100.0], S);
        feedback.rings([([200.0, 200.0], 0.4)].into_iter());
        draw(feedback, S + 50_000)
    };
    let prims = gestures(&mut feedback);
    let sweep = |prim: &Prim| matches!(prim, Prim::Ellipse { sweep, .. } if *sweep == 0.4);
    assert!(prims.iter().any(sweep));
    assert_eq!(prims.len(), sign + 4);
    // The dot is gone soon; the ring stays until the next frame says otherwise.
    assert_eq!(draw(&mut feedback, 2 * S).len(), sign + 2);
    feedback.rings(std::iter::empty());
    assert_eq!(draw(&mut feedback, 2 * S).len(), sign);
    feedback.switch(&Change {
        pinch_dot: Some(false),
        hold_ring: Some(false),
        ..Change::default()
    });
    assert!(feedback.on().hands && !feedback.on().pinch_dot);
    assert_eq!(gestures(&mut feedback).len(), sign);
    feedback.reset();
    assert!(feedback.on().pinch_dot);
    feedback.recording(false);
    feedback.rings(std::iter::empty());
    assert!(draw(&mut feedback, 3 * S).is_empty());
    assert!(!feedback.animating());
}

#[test]
fn the_hud_is_one_monospaced_block_at_the_left() {
    let mut feedback = Feedback::default();
    feedback.hud(Some(vec!["fps 30".into(), "claims -".into()]));
    let prims = draw(&mut feedback, 0);
    let Some(Prim::Text { run, center, .. }) = prims.last() else {
        panic!("no text")
    };
    assert_eq!(run.text, "fps 30\nclaims -");
    assert_eq!(run.font.as_deref(), Some("monospace"));
    assert!(center[0] < 1200.0);
    assert!(!feedback.animating());
    feedback.hud(None);
    assert!(feedback.animating());
    assert!(draw(&mut feedback, 0).is_empty());
}

#[test]
fn odd_input_and_no_output_do_no_harm() {
    let mut feedback = Feedback::default();
    feedback.pinch([f32::NAN, 0.0], 5 * S);
    feedback.rings([([1.0, 1.0], f32::NAN), ([f32::INFINITY, 1.0], 0.5)].into_iter());
    feedback.toast(&"é".repeat(10_000), Level::Info, 5 * S);
    feedback.badge(Badge::default());
    let mut out = DisplayList::default();
    feedback.render(&[], 5 * S, &mut Chars, &mut out);
    assert!(common::finite(&draw(&mut feedback, 0)));
    assert!(common::finite(&out.0));
}

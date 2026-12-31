//! Shakes, swipes and crossings by hands that wobble, stop and come back.

use super::*;

/// Shows an open right hand with its palm `x`, `y` hand units from the middle of the picture.
fn show(r: &mut Rig, [x, y]: [f32; 2]) -> Vec<(u64, Phase)> {
    let hand = |at| synth_view(&SynthHand::open(RIGHT, at), 1, 0);
    let unit = hand([0.5; 2]).camera_hu;
    r.world.hands[1] = Some(hand([0.5 + x * unit / (4.0 / 3.0), 0.5 + y * unit]));
    r.tick()
}

/// Moves the palm in a straight line within `us` and returns what fired on the way.
fn glide(r: &mut Rig, from: [f32; 2], to: [f32; 2], us: u64) -> Vec<TriggerEvent> {
    let steps = (us / r.dt).max(1);
    let mut fired = vec![];
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        show(r, [0, 1].map(|k| from[k] + (to[k] - from[k]) * t));
        fired.append(&mut r.events);
    }
    fired
}

fn swipe(direction: Option<Direction>) -> Trigger {
    Trigger::primitive(Primitive::Swipe {
        hand: HandSel::Any,
        direction,
    })
}

fn shake(axis: Option<usize>) -> Trigger {
    Trigger::primitive(Primitive::Shake {
        hand: HandSel::Right,
        axis,
    })
}

#[test]
fn a_swipe_fires_once_and_its_way_back_never_does() {
    let home = [0.0; 2];
    for dt in STEPS {
        for (away, direction) in [
            ([2.6, 0.3], Direction::Right),
            ([-2.6, 0.3], Direction::Left),
            ([0.3, 2.6], Direction::Down),
            ([0.3, -2.6], Direction::Up),
        ] {
            let mut r = Rig::new(dt);
            r.wait(1, swipe(None));
            r.wait(2, swipe(Some(direction)));
            for _ in 0..2 {
                assert!(glide(&mut r, home, home, 500_000).is_empty());
                let fired = glide(&mut r, home, away, 200_002);
                assert_eq!(fired.len(), 2, "{direction:?} at {dt}");
                for e in &fired {
                    assert_eq!(e.phase, Fired);
                    assert_eq!(e.hand, Some(RIGHT));
                    assert_eq!(e.detail, Some(Detail::Swipe(direction)));
                }
                // A blurred frame at the turn must not make it forget what it is coming back from.
                assert!(glide(&mut r, away, away, 130_000).is_empty());
                r.right().quality = Quality::Coasting;
                assert!(r.tick().is_empty());
                assert!(
                    glide(&mut r, away, home, 200_000).is_empty(),
                    "{direction:?} at {dt}"
                );
            }
        }
    }
}

#[test]
fn slow_short_and_diagonal_movements_are_not_swipes() {
    for dt in STEPS {
        for (to, us) in [
            ([2.6, 0.0], 1_000_000),
            ([1.7, 0.0], 200_000),
            ([2.4, 2.4], 200_000),
        ] {
            let mut r = Rig::new(dt);
            r.wait(1, swipe(None));
            assert!(glide(&mut r, [0.0; 2], [0.0; 2], 400_000).is_empty());
            assert!(glide(&mut r, [0.0; 2], to, us).is_empty(), "{to:?}");
        }
    }
}

#[test]
fn a_shake_takes_three_turns_along_its_axis_and_is_one_however_long_it_lasts() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.wait(1, shake(None));
        r.wait(2, shake(Some(0)));
        r.wait(3, shake(Some(1)));
        let ends = [[0.0, 0.0], [0.6, 0.05]];
        show(&mut r, ends[0]);
        for _ in 0..2 {
            let mut fired = vec![];
            for leg in 0..12 {
                fired.push(glide(&mut r, ends[leg % 2], ends[(leg + 1) % 2], 133_340).len());
            }
            assert_eq!(fired, [0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
            // The next one begins when the hand has come to rest.
            assert!(glide(&mut r, ends[0], ends[0], 800_000).is_empty());
        }
        for (reach, us) in [(0.3, 133_340), (0.6, 400_000)] {
            let mut r = Rig::new(dt);
            r.wait(1, shake(None));
            for _ in 0..5 {
                assert!(glide(&mut r, [0.0; 2], [reach, 0.0], us).is_empty());
                assert!(glide(&mut r, [reach, 0.0], [0.0; 2], us).is_empty());
            }
        }
    }
}

const FROM: [f32; 2] = [400.0, 600.0];
const TO: [f32; 2] = [1200.0, 600.0];

fn cross(a: Point, b: Point) -> Trigger {
    Trigger::primitive(Primitive::Cross {
        hand: HandSel::Right,
        fingers: [false, true, true, false, false],
        a,
        b,
        min_speed: 1.5,
    })
}

fn string() -> Trigger {
    cross(Point::fixed(FROM), Point::fixed(TO))
}

/// Puts a fingertip `along` pixels from the start of the string and `y` hand units below it.
fn tip(r: &mut Rig, joint: usize, along: f32, y: f32) {
    let hand = r.right();
    hand.joints[joint] = [FROM[0] + along, FROM[1] + y * hand.hu];
}

/// One frame with the index fingertip there and the middle one far from the string.
fn pluck(r: &mut Rig, along: f32, y: f32) -> usize {
    tip(r, 12, 200.0, -3.0);
    tip(r, 8, along, y);
    r.tick().len()
}

#[test]
fn a_flick_across_the_string_tells_where_how_fast_and_from_which_side() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.wait(1, string());
        r.put(RIGHT, false);
        assert_eq!(pluck(&mut r, 100.0, -0.3), 0);
        assert_eq!(pluck(&mut r, 300.0, 0.1), 1);
        let e = r.events[0].clone();
        assert_eq!((e.phase, e.hand), (Fired, Some(RIGHT)));
        assert!(
            (e.point[0] - 650.0).abs() < 0.1 && (e.point[1] - 600.0).abs() < 0.1,
            "{e:?}"
        );
        let Some(Detail::Cross {
            finger,
            along,
            speed,
            side,
        }) = e.detail
        else {
            panic!("{e:?}")
        };
        assert_eq!((finger, side), (Finger::Index, 1.0));
        assert!((along - 250.0 / 800.0).abs() < 1e-3);
        assert!((speed - 0.4e6 / dt as f32).abs() < 0.01, "{speed}");
        // The way back is a pluck of its own, from the other side.
        assert_eq!(pluck(&mut r, 300.0, -0.3), 1);
        assert!(matches!(r.events[0].detail, Some(Detail::Cross { side, .. }) if side == -1.0));
        // Both fingers at once: the faster one counts.
        tip(&mut r, 8, 100.0, -0.2);
        tip(&mut r, 12, 200.0, -0.8);
        r.tick();
        tip(&mut r, 8, 100.0, 0.2);
        tip(&mut r, 12, 200.0, 0.8);
        assert_eq!(r.tick(), [(1, Fired)]);
        assert!(matches!(
            r.events[0].detail,
            Some(Detail::Cross {
                finger: Finger::Middle,
                ..
            })
        ));
    }
}

#[test]
fn jitter_slow_touches_and_misses_do_not_pluck() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.wait(1, string());
        r.put(RIGHT, false);
        pluck(&mut r, 400.0, -0.5);
        assert_eq!(pluck(&mut r, 400.0, 0.03), 1);
        for i in 0..10 {
            let y = if i % 2 == 0 { -0.05 } else { 0.05 };
            assert_eq!(pluck(&mut r, 400.0, y), 0, "resting on the string");
        }
        // Armed again at 0.06.
        assert_eq!(pluck(&mut r, 400.0, 0.07), 0);
        assert_eq!(pluck(&mut r, 400.0, -0.3), 1);

        // 0.5 hu/s, right through.
        for i in -10..10 {
            assert_eq!(pluck(&mut r, 400.0, i as f32 * 0.5e-6 * dt as f32), 0);
        }
        // Past either end, also when only one of the two samples is outside.
        for (from, to) in [
            (-60.0, -60.0),
            (860.0, 860.0),
            (-300.0, 200.0),
            (1100.0, 600.0),
        ] {
            pluck(&mut r, from, 0.5);
            pluck(&mut r, from, -0.5);
            assert_eq!(pluck(&mut r, to, 0.5), 0, "{from}");
        }
        assert_eq!(pluck(&mut r, 700.0, -0.5), 1);

        // A gap in tracking: nobody knows how it got there.
        r.right().quality = Quality::Coasting;
        assert_eq!(pluck(&mut r, 700.0, -0.5), 0);
        r.right().quality = Quality::Tracked;
        assert_eq!(pluck(&mut r, 700.0, 0.5), 0);
        assert_eq!(pluck(&mut r, 700.0, -0.5), 1);
    }
}

#[test]
fn a_string_between_two_fingers_can_be_swung_onto_a_resting_fingertip() {
    let end = |joint| Point::new(PointNode::Joint(LEFT, joint));
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.wait(1, cross(end(8), end(20)));
        r.put(LEFT, false);
        r.put(RIGHT, false);
        let mut frame = |finger: f32, line: f32| {
            tip(&mut r, 12, 200.0, -3.0);
            tip(&mut r, 8, 400.0, finger);
            let y = FROM[1] + line * r.right().hu;
            let left = r.world.hands[0].as_mut().unwrap();
            left.joints[8] = [FROM[0], y];
            left.joints[20] = [TO[0], y];
            r.tick().len()
        };
        assert_eq!(frame(0.0, 0.5), 0);
        assert_eq!(frame(0.0, -0.5), 1, "the string moved");
        // Both hands moving together stay on their own sides.
        for y in [1.0, -1.0, 2.0] {
            assert_eq!(frame(y, y - 0.5), 0);
        }
        assert_eq!(frame(1.0, 1.5), 1);
        r.world.hands[0] = None;
        assert!(r.tick().is_empty());
        r.put(LEFT, false);
        assert!(
            r.tick().is_empty(),
            "a string that comes back is not plucked"
        );
    }
}

//! Triggers inside triggers, and what a hand that goes away means for each of them.

use super::*;

fn present(hand: HandSel) -> Trigger {
    Trigger::primitive(Primitive::Present { hand })
}

/// Fires in the frame it is told to: the string is crossed by the right index finger.
fn shot() -> Trigger {
    Trigger::primitive(Primitive::Cross {
        hand: HandSel::Right,
        fingers: [false, true, false, false, false],
        a: Point::fixed([0.0, 0.0]),
        b: Point::fixed([10.0, 0.0]),
        min_speed: 0.0,
    })
}

fn shoot(r: &mut Rig) -> Vec<(u64, Phase)> {
    // Back around the end of the string first, which is not a crossing.
    for x in [900.0, 5.0] {
        r.right().joints[8] = [x, -900.0];
        let before = r.tick();
        assert!(before.iter().all(|e| e.1 == Changed), "{before:?}");
    }
    r.right().joints[8] = [5.0, 900.0];
    r.tick()
}

#[test]
fn a_one_shot_counts_for_its_frame_in_all_and_any() {
    let cell = Cell::default();
    let mut r = Rig::new(33_333);
    r.wait(1, Trigger::new(Node::All(vec![shot(), custom(&cell)])));
    r.wait(
        2,
        Trigger::new(Node::Any(vec![shot(), pinch().with_tap(0.3)])),
    );
    r.wait(3, Trigger::new(Node::Any(vec![shot(), custom(&cell)])));
    r.put(RIGHT, false);
    assert_eq!(shoot(&mut r), [(2, Fired), (3, Fired)]);
    assert!(matches!(r.events[0].detail, Some(Detail::Cross { .. })));
    cell.set(1.0);
    r.tick();
    assert_eq!(r.tick(), [(3, Began)]);
    assert_eq!(shoot(&mut r), [(1, Fired), (2, Fired), (3, Changed)]);
    assert_eq!(r.tick(), [(3, Changed)]);
    cell.set(0.0);
    assert_eq!(r.close(true), [(3, Ended)]);
    r.tick();
    assert_eq!(r.close(false), [(2, Fired)], "a tap is a one-shot too");
}

#[test]
fn a_quick_drag_next_to_something_that_stays_does_not_end_it() {
    let cell = Cell::default();
    let mut r = Rig::new(66_667);
    // The drag may stand before or after its neighbour.
    r.wait(
        1,
        Trigger::new(Node::Any(vec![drag(&pinch()), custom(&cell)])),
    );
    r.wait(
        2,
        Trigger::new(Node::Any(vec![custom(&cell), drag(&pinch())])),
    );
    r.close(true);
    r.tick();
    cell.set(1.0);
    r.now += 100_000;
    r.tick();
    r.now += 140_000;
    let events = r.close(false);
    assert_eq!(events, [(1, Began)], "the first one takes the pinch");
    assert_eq!(r.tick(), [(1, Changed)]);
}

#[test]
fn a_hold_inside_all_waits_for_its_own_clock_and_ends_with_its_own_trigger() {
    for dt in STEPS {
        let (a, b) = (Cell::new(1.0), Cell::new(1.0));
        let mut r = Rig::new(dt);
        r.wait(
            1,
            Trigger::new(Node::All(vec![custom(&a).with_hold(0.3), custom(&b)])),
        );
        r.wait(
            2,
            Trigger::new(Node::All(vec![custom(&a).with_hold(0.3), custom(&b)])).with_hold(0.2),
        );
        r.tick();
        r.tick();
        r.now += 300_000 - dt;
        assert_eq!(r.tick(), [(1, Began)]);
        assert_eq!(r.events[0].duration, 0.0, "`all` itself begins now");
        b.set(0.0);
        assert_eq!(r.tick(), [(1, Ended)]);
        b.set(1.0);
        r.tick();
        assert_eq!(r.tick(), [(1, Began)], "the hold inside went on");
        r.now += 200_000 - dt;
        assert_eq!(r.tick(), [(2, Began), (1, Changed)]);
        a.set(0.0);
        assert_eq!(r.tick(), [(1, Ended), (2, Ended)]);
        a.set(1.0);
        r.tick();
        assert!(r.tick().is_empty(), "and starts over");
    }
}

#[test]
fn a_cooldown_inside_a_combination_mutes_the_whole_next_gesture() {
    let (a, b) = (Cell::default(), Cell::new(1.0));
    let mut r = Rig::new(50_000);
    let cooled = Trigger {
        cooldown: Some(0.5),
        ..custom(&a)
    };
    r.wait(1, Trigger::new(Node::All(vec![cooled, custom(&b)])));
    let on = |r: &mut Rig, frames: usize| {
        a.set(1.0);
        let began = (0..frames)
            .flat_map(|_| r.tick())
            .filter(|e| e.1 == Began)
            .count();
        a.set(0.0);
        r.tick();
        began
    };
    assert_eq!(on(&mut r, 3), 1);
    assert_eq!(
        on(&mut r, 20),
        0,
        "it began too early, however long it lasts"
    );
    assert_eq!(on(&mut r, 3), 1);
}

#[test]
fn a_sequence_runs_only_in_order_and_once_per_first() {
    let (a, b) = (Cell::default(), Cell::default());
    let mut r = Rig::new(33_333);
    r.wait(
        1,
        Trigger::new(Node::Seq {
            first: Box::new(custom(&a)),
            then: Box::new(shot()),
            within: 0.2,
        }),
    );
    r.wait(
        2,
        Trigger::new(Node::Seq {
            first: Box::new(custom(&a)),
            then: Box::new(custom(&b)),
            within: 0.2,
        }),
    );
    r.put(RIGHT, false);
    b.set(1.0);
    r.tick();
    r.tick();
    a.set(1.0);
    for _ in 0..3 {
        assert!(r.tick().is_empty(), "`then` was there first");
    }
    assert_eq!(shoot(&mut r), [(1, Fired)]);
    assert!(shoot(&mut r).is_empty(), "used up");
}

#[test]
fn none_ignores_a_lost_hand_and_named_hands_do_not_disturb_each_other() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let none = |t| Trigger::new(Node::None(vec![t]));
        r.wait(1, none(present(HandSel::Left)));
        r.wait(
            2,
            Trigger::new(Node::All(vec![
                none(Trigger::pinch(LEFT, Finger::Index)),
                pinch(),
            ])),
        );
        r.put(LEFT, false);
        assert_eq!(r.close(false), [(1, Began)]);
        assert_eq!(r.close(true), [(1, Ended), (2, Began)]);
        r.world.hands[0].as_mut().unwrap().quality = Quality::Coasting;
        assert_eq!(r.tick(), [(2, Changed)], "a coasting hand is still there");
        r.world.hands[0] = None;
        assert_eq!(r.tick(), [(1, Began), (2, Changed)]);
        r.put(LEFT, true);
        r.tick();
        assert_eq!(r.tick(), [(1, Ended), (2, Ended)]);
        // Its left pinch was closed when the hand went; the right one is still closed.
        r.world.hands[0] = None;
        assert_eq!(r.tick(), [(2, Began), (1, Began)]);
    }
}

#[test]
fn losing_one_of_two_hands_is_not_a_new_gesture_of_the_other() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let either = |a, b| Trigger::new(Node::Any(vec![a, b]));
        r.wait(1, either(Trigger::pinch(LEFT, Finger::Index), pinch()));
        r.wait(2, either(present(HandSel::Left), present(HandSel::Right)));
        r.put(LEFT, false);
        r.close(false);
        r.tick();
        r.close(true);
        r.tick();
        r.world.hands[0] = None;
        assert_eq!(r.tick(), [(1, Cancelled), (2, Changed)]);
        assert_eq!(r.tick(), [(2, Changed)]);
        r.close(false);
        r.close(true);
        r.tick();
        assert_eq!(r.tick(), [(1, Changed), (2, Changed)]);
        r.put(LEFT, false);
        r.tick();
        r.tick();
        // The other one is only being guessed when this one goes.
        r.right().quality = Quality::Coasting;
        r.world.hands[0] = None;
        assert_eq!(r.tick(), [(1, Cancelled)]);
        r.right().quality = Quality::Tracked;
        for _ in 0..3 {
            assert_eq!(r.tick(), [(2, Changed)]);
        }
    }
}

#[test]
fn a_hold_does_not_begin_on_a_guessed_hand_while_the_other_is_missing() {
    let mut r = Rig::new(66_667);
    let either = Trigger::new(Node::Any(vec![
        Trigger::pinch(LEFT, Finger::Index),
        pinch(),
    ]));
    r.wait(1, either.with_hold(0.2));
    r.close(true);
    r.tick();
    r.right().quality = Quality::Coasting;
    for _ in 0..5 {
        assert!(r.tick().is_empty());
    }
    r.right().quality = Quality::Tracked;
    assert_eq!(r.tick(), [(1, Began)]);
}

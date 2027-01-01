//! Resource ownership, blocking and grab lifetimes.

use super::*;

const PROCESS: Owner = Owner::Process {
    generation: 1,
    process: 2,
};
const INDEX: Resource = Resource::Pinch(RIGHT, Finger::Index);
const GRAB: Scope = Scope::Grab {
    item: Id(5),
    grace: 0.3,
};

fn base(r: &mut Rig) {
    r.engine.set_modes(
        &[LiveMode {
            name: "default".into(),
            pushed: false,
        }],
        0,
        &mut r.events,
    );
}

#[test]
fn a_grab_steals_the_pinch_and_never_clicks_on_release() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let t = pinch();
        base(&mut r);
        let mode = Scope::Mode("default".into());
        r.listen(1, t.clone().with_tap(0.3), mode.clone(), Owner::Host);
        r.listen(2, drag(&t), mode, Owner::Host);
        r.listen(3, pinch(), GRAB, PROCESS);
        r.close(false);
        assert_eq!(r.close(true), [(3, Began)]);
        assert_eq!(r.asks[0].point, r.events[0].point);
        assert_eq!(r.asks[0].item, Id(5));
        assert_eq!(r.asks[0].grab, Id(3));
        assert_eq!(r.engine.holds().count(), 0);
        assert_eq!(r.engine.holder(INDEX, None).unwrap().level, 5);
        assert_eq!(r.close(false), [(3, Ended)]);
        r.allow = false;
        assert!(r.close(true).is_empty());
        r.allow = true;
        assert!(r.tick().is_empty());
        assert_eq!(r.asks.len(), 2);
        assert_eq!(r.close(false), [(1, Fired)]);
        assert!(r.engine.holder(INDEX, None).is_none());
        r.close(true);
        r.engine.unlisten(Id(3));
        r.now += 400_000;
        assert!(r.tick().is_empty());
        assert!(r.close(false).is_empty());
    }
}

#[test]
fn a_standing_claim_cancels_the_base_allows_its_owner_and_yields_to_grabs() {
    let mut r = Rig::new(33_333);
    base(&mut r);
    r.listen(1, pinch(), Scope::Mode("default".into()), Owner::Host);
    r.close(false);
    assert_eq!(r.close(true), [(1, Began)]);
    r.events.clear();
    let whole = Resource::Hand(RIGHT);
    r.engine.claim(PROCESS, &[whole], r.now, &mut r.events);
    assert_eq!(r.events[0].phase, Cancelled);
    r.engine
        .claim(Owner::Generation(3), &[INDEX], r.now, &mut r.events);
    assert_eq!(r.engine.holder(INDEX, None).unwrap().owner, PROCESS);
    r.listen(2, pinch(), Scope::Wait, PROCESS);
    assert_eq!(r.tick(), [(2, Began)]);
    assert_eq!(r.engine.holder(INDEX, None).unwrap().level, 3);
    r.listen(3, pinch(), GRAB, Owner::Host);
    assert_eq!(r.tick(), [(2, Cancelled), (3, Began)]);
    assert_eq!(r.engine.holder(whole, None).unwrap().level, 5);
    assert_eq!(
        r.engine.holder(INDEX, Some(Owner::Host)).unwrap().owner,
        PROCESS
    );
    r.engine.own(Id(3), Owner::Generation(4));
    r.engine.release(Owner::Host);
    assert_eq!(r.tick(), [(3, Changed)]);
    assert_eq!(r.close(false), [(3, Ended)]);
    assert_eq!(r.engine.holder(INDEX, None).unwrap().owner, PROCESS);
    r.engine.release(PROCESS);
    assert_eq!(
        r.engine.holder(INDEX, None).unwrap().owner,
        Owner::Generation(3)
    );
}

#[test]
fn a_claimed_hand_is_off_limits_even_for_gestures_that_claim_nothing() {
    let mut r = Rig::new(33_333);
    base(&mut r);
    let score = Cell::default();
    let on_right = Trigger::new(Node::All(vec![
        custom(&score),
        Trigger::primitive(Primitive::Present {
            hand: HandSel::Right,
        }),
    ]));
    let mode = || Scope::Mode("default".into());
    r.listen(1, on_right.clone(), mode(), Owner::Generation(1));
    r.listen(
        2,
        on_right.clone().with_hold(0.2),
        mode(),
        Owner::Generation(1),
    );
    r.put(RIGHT, false);
    r.tick();
    score.set(1.0);
    r.tick();
    assert_eq!(r.tick(), [(1, Began)]);
    assert_eq!(r.engine.holds().count(), 1);

    r.events.clear();
    let whole = Resource::Hand(RIGHT);
    r.engine.claim(PROCESS, &[whole], r.now, &mut r.events);
    assert_eq!(r.events[0].phase, Cancelled);
    assert_eq!(r.engine.holds().count(), 0, "no ring for what cannot come");
    r.listen(3, on_right.clone(), Scope::Wait, PROCESS);
    for _ in 0..12 {
        assert!(r.tick().iter().all(|(id, _)| *id == 3));
    }
    // The left hand is free, and so is the right one once the process is gone and the gesture is
    // made anew.
    r.engine.release(PROCESS);
    assert!(r.tick().is_empty());
    score.set(0.0);
    r.tick();
    score.set(1.0);
    r.tick();
    assert_eq!(r.tick(), [(1, Began)]);
}

#[test]
fn grabs_resume_above_exit_end_open_and_cancel_after_grace() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.listen(1, pinch(), GRAB, PROCESS);
        r.close(false);
        r.close(true);
        let origin = r.events[0].origin;
        r.engine.set_modes(&[], r.now, &mut r.events);
        r.world.hands[1] = None;
        assert!(r.tick().is_empty());
        assert_eq!(r.engine.report()[0].state, "suspended");
        assert_eq!(r.engine.holder(INDEX, None).unwrap().level, 5);
        r.put(RIGHT, true);
        r.right().track_id = 42;
        r.right().pinch[1] = 0.51;
        assert_eq!(r.tick(), [(1, Changed)]);
        assert_eq!(r.events[0].origin, origin);
        assert_eq!(r.tick(), [(1, Changed)]);
        r.right().track_id += 1;
        assert_eq!(r.tick(), [(1, Changed)]);
        r.world.hands[1] = None;
        assert!(r.tick().is_empty());
        assert_eq!(r.close(false), [(1, Ended)]);
        assert_eq!(r.close(true), [(1, Began)]);
        r.world.hands[1] = None;
        r.tick();
        r.now += 300_000;
        assert_eq!(r.tick(), [(1, Cancelled)]);
        assert!(r.engine.holder(INDEX, None).is_none());
        assert!(r.close(true).is_empty());
        assert!(r.tick().is_empty());
    }
}

#[test]
fn a_hand_that_comes_back_as_a_fist_cancels_its_grab() {
    for strength in [0.1, 0.95] {
        let mut r = Rig::new(33_333);
        r.listen(1, pinch(), GRAB, PROCESS);
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
        r.world.hands[1] = None;
        assert!(r.tick().is_empty());
        r.put(RIGHT, true);
        r.right().track_id = 42;
        r.right().pinch[1] = strength;
        r.right().folded[1] = true;
        assert_eq!(r.tick(), [(1, Cancelled)], "a drop at strength {strength}");
    }
}

/// Each hand turns out to be the other one. The right one is closed now if `closed`.
fn change_sides(r: &mut Rig, closed: bool) {
    r.put(LEFT, false);
    r.put(RIGHT, closed);
    for (hand, track) in r.world.hands.iter_mut().zip([2, 1]) {
        hand.as_mut().unwrap().track_id = track;
    }
}

#[test]
fn a_pinch_does_not_begin_because_its_hand_gets_its_side_back() {
    let own_thresholds = Trigger::new(Node::Prim {
        primitive: Primitive::Pinch {
            hand: RIGHT.into(),
            finger: Finger::Index,
        },
        enter: 0.7,
        exit: 0.4,
    });
    for trigger in [pinch(), own_thresholds] {
        let mut r = Rig::new(33_333);
        r.wait(1, trigger);
        r.put(LEFT, true);
        for _ in 0..3 {
            assert!(r.close(false).is_empty());
        }
        change_sides(&mut r, true);
        for _ in 0..5 {
            assert!(r.tick().is_empty());
        }
        r.right().pinch[1] = 0.0;
        assert!(r.tick().is_empty());
        r.right().pinch[1] = 1.0;
        let events: Vec<_> = (0..3).flat_map(|_| r.tick()).collect();
        assert_eq!(events[0], (1, Began));
    }
}

#[test]
fn what_a_mistaken_hand_holds_is_not_handed_to_the_other_one() {
    for closed in [false, true] {
        for scope in [GRAB, Scope::Wait] {
            let mut r = Rig::new(33_333);
            r.listen(1, pinch(), scope, PROCESS);
            r.put(LEFT, false);
            r.close(false);
            assert_eq!(r.close(true), [(1, Began)]);
            change_sides(&mut r, closed);
            assert_eq!(
                r.tick(),
                [(1, Cancelled)],
                "the other hand closed: {closed}"
            );
            for _ in 0..5 {
                assert!(r.tick().is_empty());
            }
        }
    }
}

#[test]
fn rank_compares_priority_then_size_then_registration_order_and_claims_are_atomic() {
    let mut r = Rig::new(33_333);
    let cell = Cell::new(1.0);
    let make = |n, priority, claims| Trigger {
        claims: Some(claims),
        priority,
        ..Trigger::new(Node::All((0..n).map(|_| custom(&cell)).collect()))
    };
    let p = ResourceSel::Pointer;
    let k = ResourceSel::Keyboard;
    r.wait(11, make(1, 0, vec![p]));
    r.wait(10, make(2, 0, vec![p]));
    r.wait(9, make(2, 0, vec![p]));
    r.wait(8, make(1, 2, vec![k]));
    r.tick();
    assert_eq!(r.tick(), [(8, Began), (10, Began)]);
    r.wait(7, make(3, 1, vec![p, k]));
    r.tick();
    assert_eq!(r.tick(), [(10, Changed), (8, Changed)]);
    r.engine.unlisten(Id(8));
    assert_eq!(r.tick(), [(10, Changed)]);
    r.wait(6, make(1, 1, vec![p, k]));
    r.tick();
    assert_eq!(r.tick(), [(10, Cancelled), (6, Began)]);
    r.engine.unlisten(Id(6));
    assert!(r.tick().is_empty());
    cell.set(0.0);
    r.tick();
    cell.set(1.0);
    r.tick();
    assert_eq!(r.tick(), [(7, Began)]);
}

#[test]
fn a_family_shares_claims_but_its_hold_suppresses_even_a_longer_tap() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let t = pinch();
        r.wait(1, t.clone());
        r.wait(2, t.clone().with_tap(1.0));
        r.wait(3, drag(&t));
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
        r.now += 310_000;
        assert_eq!(r.tick(), [(3, Began), (1, Changed)]);
        assert_eq!(r.close(false), [(1, Ended), (3, Ended)]);
        r.close(true);
        r.now += 310_000;
        assert_eq!(r.close(false), [(1, Ended), (3, Began), (3, Ended)]);
        r.close(true);
        assert_eq!(r.close(false), [(1, Ended), (2, Fired)]);
    }
}

const OTHER: Owner = Owner::Process {
    generation: 1,
    process: 3,
};

#[test]
fn a_grab_silences_every_other_use_of_the_pinch_even_inside_a_combination() {
    for dt in STEPS {
        let cell = Cell::default();
        let mut r = Rig::new(dt);
        r.wait(1, pinch());
        r.wait(
            2,
            Trigger::new(Node::Any(vec![pinch().with_tap(0.3), custom(&cell)])),
        );
        r.wait(
            3,
            Trigger {
                double_tap: Some(0.4),
                ..pinch()
            },
        );
        r.wait(
            4,
            Trigger::new(Node::Any(vec![drag(&pinch()), custom(&cell)])),
        );
        r.listen(5, pinch(), GRAB, PROCESS);
        r.close(false);
        assert_eq!(r.close(true), [(5, Began)]);
        assert_eq!(r.close(false), [(5, Ended)]);
        // Nor does the grab count as the first of two taps.
        r.allow = false;
        r.engine.unlisten(Id(1));
        r.close(true);
        assert_eq!(r.close(false), [(2, Fired)]);
    }
}

#[test]
fn a_begun_grab_keeps_its_pinch_against_a_claim_which_counts_once_it_lets_go() {
    let mut r = Rig::new(33_333);
    base(&mut r);
    r.listen(1, pinch(), Scope::Mode("default".into()), Owner::Host);
    r.listen(2, pinch(), GRAB, OTHER);
    r.close(false);
    r.close(true);
    r.events.clear();
    r.engine.claim(PROCESS, &[INDEX], r.now, &mut r.events);
    assert!(r.events.is_empty());
    assert_eq!(r.engine.holder(INDEX, None).unwrap().owner, OTHER);
    assert_eq!(r.tick(), [(2, Changed)]);
    assert_eq!(r.close(false), [(2, Ended)]);
    assert_eq!(r.engine.holder(INDEX, None).unwrap().owner, PROCESS);
    r.engine.unlisten(Id(2));
    assert!(r.close(true).is_empty(), "the base mode has to wait");
    r.engine.release(PROCESS);
    for _ in 0..3 {
        assert!(r.tick().is_empty(), "and not in the middle of a pinch");
    }
    r.close(false);
    assert_eq!(r.close(true), [(1, Began)]);
}

#[test]
fn of_two_processes_the_earlier_claim_wins_until_it_is_released() {
    let mut r = Rig::new(33_333);
    r.engine.claim(PROCESS, &[INDEX], 0, &mut r.events);
    r.engine
        .claim(OTHER, &[Resource::Hand(RIGHT)], 0, &mut r.events);
    // The priority only decides within a level.
    r.listen(
        1,
        Trigger {
            priority: 9,
            ..pinch()
        },
        Scope::Wait,
        OTHER,
    );
    r.listen(2, pinch(), Scope::Wait, PROCESS);
    r.close(false);
    assert_eq!(r.close(true), [(2, Began)]);
    r.engine.release(PROCESS);
    assert!(r.tick().is_empty());
    r.close(false);
    assert_eq!(r.close(true), [(1, Began)]);
    assert_eq!(r.engine.holder(INDEX, None).unwrap().level, 3);
}

#[test]
fn a_pushed_mode_takes_the_pinch_from_the_base_mode() {
    let mut r = Rig::new(33_333);
    let live = [("paint", true), ("default", false)].map(|(name, pushed)| LiveMode {
        name: name.into(),
        pushed,
    });
    r.engine.set_modes(&live, 0, &mut r.events);
    let high = Trigger {
        priority: 5,
        ..pinch()
    };
    r.listen(1, high, Scope::Mode("default".into()), Owner::Host);
    r.listen(2, pinch(), Scope::Mode("paint".into()), Owner::Host);
    r.close(false);
    assert_eq!(r.close(true), [(2, Began)]);
    r.close(false);
    r.engine.unlisten(Id(2));
    assert_eq!(r.close(true), [(1, Began)]);
    // A process that starts waiting now outranks it as well.
    r.listen(3, pinch(), Scope::Wait, PROCESS);
    assert_eq!(r.tick(), [(1, Cancelled), (3, Began)]);
}

#[test]
fn a_grab_that_came_back_ends_once_even_if_the_hand_reads_the_pinch_differently() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.listen(1, pinch(), GRAB, PROCESS);
        r.close(false);
        r.close(true);
        r.world.hands[1] = None;
        r.tick();
        r.put(RIGHT, true);
        let mut events = vec![];
        // The grab has seen 1.0, the shared phase begins at 0.8 and ends later.
        for strength in [1.0, 0.8, 0.8, 0.74, 0.69, 0.64, 0.62, 0.6, 0.4, 0.1] {
            r.right().pinch[1] = strength;
            events.extend(r.tick());
        }
        events.retain(|e| e.1 != Changed);
        assert_eq!(events, [(1, Ended)]);
        assert_eq!(r.close(true), [(1, Began)]);
    }
}

#[test]
fn ownership_moves_with_the_registration() {
    let mut r = Rig::new(33_333);
    r.listen(1, pinch(), GRAB, PROCESS);
    r.close(false);
    r.close(true);
    r.engine.own(Id(1), Owner::Generation(1));
    r.engine.own(Id(99), OTHER);
    assert_eq!(
        r.engine.holder(INDEX, None).unwrap().owner,
        Owner::Generation(1)
    );
    assert!(r.engine.holder(INDEX, Some(Owner::Generation(1))).is_none());
    r.engine.release(PROCESS);
    assert_eq!(r.tick(), [(1, Changed)]);
    assert_eq!(r.engine.report()[0].owner, Owner::Generation(1));
    r.engine.release(Owner::Generation(1));
    assert!(r.tick().is_empty());
    assert!(r.engine.report().is_empty());
    assert!(r.engine.holder(INDEX, None).is_none());
}

#[test]
fn simultaneous_grabs_reserve_one_item_and_one_hand_even_without_explicit_claims() {
    for claims in [None, Some(vec![])] {
        let mut r = Rig::new(33_333);
        let trigger = Trigger {
            claims,
            ..Trigger::pinch(HandSel::Any, Finger::Index)
        };
        r.listen(1, trigger.clone(), GRAB, PROCESS);
        r.listen(2, trigger, GRAB, OTHER);
        r.put(LEFT, false);
        r.close(false);
        r.put(LEFT, true);
        assert_eq!(r.close(true), [(1, Began)]);
        assert_eq!(r.events[0].hand, Some(LEFT));
        assert!(r.engine.holder(INDEX, None).is_none());
        assert_eq!(r.close(false), [(1, Changed)]);
        r.put(LEFT, false);
        assert_eq!(r.tick(), [(1, Ended)]);
    }
}

#[test]
fn one_hand_cannot_carry_two_items_on_different_fingers() {
    let mut r = Rig::new(33_333);
    r.listen(1, pinch(), GRAB, PROCESS);
    r.listen(
        2,
        Trigger::pinch(RIGHT, Finger::Middle),
        Scope::Grab {
            item: Id(6),
            grace: 0.3,
        },
        OTHER,
    );
    r.close(false);
    r.put(RIGHT, true);
    r.right().pinch[2] = 1.0;
    assert_eq!(r.tick(), [(1, Began)]);
    assert_eq!(r.tick(), [(1, Changed)]);
}

#[test]
fn non_finite_grace_cannot_keep_a_grab_suspended_forever() {
    for grace in [f32::NAN, f32::INFINITY] {
        let mut r = Rig::new(33_333);
        r.listen(1, pinch(), Scope::Grab { item: Id(5), grace }, PROCESS);
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
        r.world.hands[1] = None;
        assert_eq!(r.tick(), [(1, Cancelled)]);
        assert!(r.engine.holder(INDEX, None).is_none());
    }
}

#[test]
fn claiming_one_pinch_does_not_authorise_taking_someone_elses_finger() {
    let mut r = Rig::new(33_333);
    r.engine.claim(PROCESS, &[INDEX], 0, &mut r.events);
    r.engine.claim(
        OTHER,
        &[Resource::Pinch(RIGHT, Finger::Middle)],
        0,
        &mut r.events,
    );
    r.listen(
        1,
        Trigger {
            claims: Some(vec![ResourceSel::Hand(HandSel::Right)]),
            ..pinch()
        },
        Scope::Wait,
        PROCESS,
    );
    r.close(false);
    assert!(r.close(true).is_empty());
    r.engine.release(OTHER);
    assert!(r.tick().is_empty());
    r.close(false);
    assert_eq!(r.close(true), [(1, Began)]);
}

#[test]
fn a_bad_pinch_sample_cancels_instead_of_clicking_or_dropping() {
    for bad in [f32::NAN, f32::INFINITY] {
        let mut r = Rig::new(33_333);
        let t = pinch();
        r.wait(1, t.clone());
        r.wait(2, t.with_tap(0.3));
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
        r.right().pinch[1] = bad;
        assert_eq!(r.tick(), [(1, Cancelled)]);
        assert!(r.close(false).is_empty());
    }
}

#[test]
fn a_clock_step_back_cannot_release_an_active_drag() {
    let mut r = Rig::new(33_333);
    let t = pinch();
    r.wait(1, drag(&t));
    r.wait(2, t.with_tap(1.0));
    r.close(false);
    r.close(true);
    r.now += 400_000;
    assert_eq!(r.tick(), [(1, Began)]);
    r.now -= 300_000;
    assert_eq!(r.tick(), [(1, Changed)]);
    assert_eq!(r.close(false), [(1, Ended)]);
}

#[test]
fn a_late_drag_cannot_seed_a_double_click() {
    let mut r = Rig::new(33_333);
    let t = pinch();
    r.wait(
        1,
        Trigger {
            double_tap: Some(0.4),
            ..t.clone().with_tap(1.0)
        },
    );
    r.wait(2, drag(&t));
    r.close(false);
    r.close(true);
    r.now += 310_000;
    assert_eq!(r.close(false), [(2, Began), (2, Ended)]);
    r.close(true);
    assert!(r.close(false).is_empty());
}

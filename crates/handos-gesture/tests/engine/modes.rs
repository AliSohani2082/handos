//! Mode visibility and fresh edges.

use super::*;
use handos_model::command::ModeSpec;

fn spec(name: &str, exclusive: bool) -> ModeSpec {
    ModeSpec {
        name: name.into(),
        exclusive,
        owner: Owner::Host,
        badge: Some(name.to_uppercase()),
    }
}

#[test]
fn sleep_masks_the_stack_and_reload_keeps_only_a_defined_base() {
    let mut m = Modes::default();
    assert!(m.asleep());
    assert_eq!(m.top(), "sleep");
    assert!(m.set("missing").is_err());
    assert!(m.push(Id(4), Owner::Host, "unknown").is_err());
    m.define(spec("draw", false));
    m.define(spec("menu", true));
    m.push(Id(1), Owner::Host, "menu").unwrap();
    m.push(Id(2), Owner::Generation(1), "draw").unwrap();
    assert_eq!(m.live().len(), 1);
    assert_eq!(m.wake().unwrap().name, "draw");
    assert_eq!(m.badge(), "DRAW");
    assert_eq!(
        m.live().iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["draw", "menu"]
    );
    assert_eq!(m.pop(Id(1)), None);
    assert_eq!(m.live()[1].name, "default");
    assert!(!m.live()[1].pushed);
    assert_eq!(m.release(Owner::Generation(1)).unwrap().previous, "draw");
    m.set("draw").unwrap();
    m.sleep();
    m.push(Id(3), Owner::Host, "menu").unwrap();
    assert_eq!(m.reload(vec![spec("draw", false)]), None);
    assert_eq!(m.wake().unwrap().name, "draw");
    assert_eq!(m.reload(vec![]).unwrap().name, "default");
    assert_eq!(m.badge(), "default");
    assert!(m.set("draw").is_err());
}

#[test]
fn a_mode_needs_a_fresh_edge_but_a_wait_can_take_an_already_closed_pinch() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let live = [LiveMode {
            name: "paint".into(),
            pushed: true,
        }];
        r.listen(1, pinch(), Scope::Mode("paint".into()), Owner::Host);
        r.close(true);
        r.tick();
        r.engine.set_modes(&live, r.now, &mut r.events);
        assert!(r.tick().is_empty());
        assert_eq!(r.engine.report()[0].state, "blocked");
        r.wait(2, pinch());
        assert_eq!(r.tick(), [(2, Began)]);
        r.engine.unlisten(Id(2));
        assert!(r.tick().is_empty());
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
        r.events.clear();
        r.engine.set_modes(&[], r.now, &mut r.events);
        assert_eq!(r.events[0].phase, Cancelled);
        r.engine.set_modes(&live, r.now, &mut r.events);
        assert!(r.tick().is_empty());
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
        r.engine.cancel_all(r.now, &mut r.events);
        assert_eq!(r.events.last().unwrap().phase, Cancelled);
        assert!(r.tick().is_empty());
        assert!(r.tick().is_empty());
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
    }
}

/// Tells the engine what is live, as the host does after every change of mode.
fn switch(r: &mut Rig, modes: &Modes) {
    r.events.clear();
    r.engine.set_modes(&modes.live(), r.now, &mut r.events);
}

#[test]
fn a_missed_idle_picture_is_not_a_new_wake_gesture() {
    let mut r = Rig::new(200_000);
    let modes = Modes::default();
    switch(&mut r, &modes);
    let palm = Trigger::primitive(Primitive::Pose {
        hand: HandSel::Any,
        is: Pose::Open,
    });
    r.listen(1, palm, Scope::Mode("sleep".into()), Owner::Host);
    r.world.hands[1] = Some(synth_view(&SynthHand::open(RIGHT, [0.5; 2]), 1, 0));
    r.right().extension = Some([0.9; 5]);
    for _ in 0..3 {
        assert!(r.tick().is_empty());
    }
    let palm = r.world.hands[1].take();
    assert!(r.tick().is_empty());
    r.world.hands[1] = palm;
    for _ in 0..3 {
        assert!(r.tick().is_empty(), "the palm never closed");
    }
    r.right().extension = Some([0.4; 5]);
    r.tick();
    r.right().extension = Some([0.9; 5]);
    r.tick();
    assert_eq!(r.tick(), [(1, Began)]);
}

#[test]
fn an_open_palm_that_wavers_after_falling_asleep_does_not_wake() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let mut modes = Modes::default();
        modes.wake();
        switch(&mut r, &modes);
        let palm = Trigger::primitive(Primitive::Pose {
            hand: HandSel::Any,
            is: Pose::Open,
        });
        r.listen(1, palm, Scope::Mode("sleep".into()), Owner::Host);
        r.world.hands[1] = Some(synth_view(&SynthHand::open(RIGHT, [0.5; 2]), 1, 0));
        let show = |r: &mut Rig, straight: f32| {
            r.right().extension = Some([straight; 5]);
            r.tick()
        };
        show(&mut r, 0.9);
        show(&mut r, 0.9);
        modes.sleep();
        switch(&mut r, &modes);
        for straight in [0.65, 0.75, 0.9, 0.68, 0.72, 0.8] {
            assert!(show(&mut r, straight).is_empty(), "{straight}");
        }
        show(&mut r, 0.4);
        show(&mut r, 0.8);
        assert_eq!(show(&mut r, 0.8), [(1, Began)]);
    }
}

/// How long until handOs falls asleep when it was woken with the hotkey and no hand ever came.
#[test]
fn an_empty_picture_counts_from_the_moment_of_waking() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let mut modes = Modes::default();
        switch(&mut r, &modes);
        let hand = Trigger::primitive(Primitive::Present { hand: HandSel::Any });
        let nobody = Trigger {
            hold: Some(Hold {
                seconds: 1.0,
                or_move: None,
                ring: false,
            }),
            ..Trigger::new(Node::None(vec![hand]))
        };
        r.listen(1, nobody, Scope::Mode("default".into()), Owner::Host);
        while r.now < 3_000_000 {
            assert!(r.tick().is_empty(), "asleep");
        }
        modes.wake();
        switch(&mut r, &modes);
        let woke = r.now;
        while r.tick().is_empty() {
            assert!(r.now < woke + 2_000_000, "never");
        }
        assert_eq!(r.events[0].phase, Began);
        assert!(r.now >= woke + 1_000_000, "{} µs", r.now - woke);
    }
}

#[test]
fn only_live_modes_hear_a_gesture_and_a_binding_made_during_one_waits() {
    let mut r = Rig::new(33_333);
    let mut modes = Modes::default();
    modes.define(spec("draw", false));
    modes.define(spec("menu", true));
    modes.wake();
    let cell = Cell::default();
    for (id, mode) in [(1, "default"), (2, "draw"), (3, "menu"), (4, "sleep")] {
        r.listen(id, custom(&cell), Scope::Mode(mode.into()), Owner::Host);
    }
    let heard = |r: &mut Rig, modes: &Modes| -> Vec<u64> {
        switch(r, modes);
        cell.set(0.0);
        r.tick();
        cell.set(1.0);
        r.tick();
        r.tick()
            .into_iter()
            .filter(|e| e.1 == Began)
            .map(|e| e.0)
            .collect()
    };
    assert_eq!(heard(&mut r, &modes), [1]);
    modes.push(Id(20), Owner::Host, "draw").unwrap();
    assert_eq!(heard(&mut r, &modes), [2, 1]);
    modes.push(Id(21), Owner::Host, "menu").unwrap();
    assert_eq!(heard(&mut r, &modes), [3]);
    modes.sleep();
    assert_eq!(heard(&mut r, &modes), [4]);
    modes.wake();
    assert_eq!(heard(&mut r, &modes), [3]);
    modes.pop(Id(21));
    switch(&mut r, &modes);
    assert_eq!(r.events[0].phase, Cancelled);
    assert!(
        r.tick().is_empty() && r.tick().is_empty(),
        "its score is still up"
    );
    r.listen(5, custom(&cell), Scope::Mode("draw".into()), Owner::Host);
    assert!(r.tick().is_empty() && r.tick().is_empty());
    assert_eq!(heard(&mut r, &modes), [2, 5, 1]);
}

#[test]
fn a_half_closed_pinch_is_not_new_after_everything_was_cancelled() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.wait(1, pinch());
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
        r.right().pinch[1] = 0.7;
        r.events.clear();
        r.engine.cancel_all(r.now, &mut r.events);
        assert_eq!(r.events[0].phase, Cancelled);
        assert!(!r.engine.pinches()[1][1].active);
        for strength in [0.7, 0.8, 0.9, 0.9] {
            r.right().pinch[1] = strength;
            assert!(r.tick().is_empty());
        }
        r.close(false);
        assert_eq!(r.close(true), [(1, Began)]);
    }
}

#[test]
fn any_mode_is_every_mode_but_sleep() {
    let live = |name: &str, pushed| LiveMode {
        name: name.into(),
        pushed,
    };
    let mut r = Rig::new(33_333);
    r.listen(1, pinch(), Scope::Mode("any".into()), Owner::Host);
    r.engine
        .set_modes(&[live("default", false)], 0, &mut r.events);
    r.close(false);
    assert_eq!(r.close(true), [(1, Began)]);
    // It goes on when another mode hides the one it began in.
    r.engine
        .set_modes(&[live("play", true)], r.now, &mut r.events);
    assert_eq!(r.tick(), [(1, Changed)]);
    r.events.clear();
    r.engine
        .set_modes(&[live("sleep", false)], r.now, &mut r.events);
    assert_eq!(r.events[0].phase, Cancelled);
    r.close(false);
    assert!(r.close(true).is_empty());
}

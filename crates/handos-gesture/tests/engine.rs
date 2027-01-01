//! The engine from outside: triggers in, frames in, events out, at 15 and 30 fps.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests fail loudly on missing samples"
)]

use handos_gesture::{
    engine::Engine,
    modes::{LiveMode, Modes},
};
use handos_hands::{features::Pose, identity::index, synth::SynthHand};
use handos_model::{
    Finger, HandView, Id, Owner, Point, Quality, Role, Snapshot, Trigger,
    event::{
        Detail,
        Phase::{self, *},
        TriggerEvent,
    },
    signal::{Cell, PointNode},
    snapshot::synth_view,
    trigger::{
        Direction, HandSel, Hold, Listen, Node, Primitive, Region, Resource, ResourceSel, Scope,
    },
};
use proptest::prelude::*;

#[path = "engine/claims.rs"]
mod claims;
#[path = "engine/modes.rs"]
mod modes;
#[path = "engine/motion.rs"]
mod motion;
#[path = "engine/nesting.rs"]
mod nesting;
#[path = "engine/odd_input.rs"]
mod odd_input;

const LEFT: Role = Role::Left;
const RIGHT: Role = Role::Right;
const STEPS: [u64; 2] = [66_667, 33_333];

fn hand(role: Role, closed: bool) -> HandView {
    synth_view(
        &SynthHand::pinching(role, [0.5; 2], if closed { 0.1 } else { 0.8 }),
        1 + index(role) as u32,
        0,
    )
}

fn pinch() -> Trigger {
    Trigger::pinch(RIGHT, Finger::Index)
}

fn drag(trigger: &Trigger) -> Trigger {
    Trigger {
        hold: Some(Hold {
            seconds: 0.3,
            or_move: Some(0.3),
            still: None,
            ring: true,
        }),
        ..trigger.clone()
    }
}

fn custom(score: &Cell) -> Trigger {
    Trigger::primitive(Primitive::Custom {
        name: "score".into(),
        score: score.clone(),
    })
}

struct Rig {
    engine: Engine,
    world: Snapshot,
    now: u64,
    dt: u64,
    events: Vec<TriggerEvent>,
    allow: bool,
    asks: Vec<handos_gesture::engine::Ask>,
}

impl Rig {
    fn new(dt: u64) -> Self {
        Self {
            engine: Engine::default(),
            world: Snapshot::default(),
            now: 0,
            dt,
            events: vec![],
            allow: true,
            asks: vec![],
        }
    }
    fn listen(&mut self, id: u64, trigger: Trigger, scope: Scope, owner: Owner) {
        self.engine.listen(Listen {
            id: Id(id),
            trigger,
            scope,
            owner,
        });
    }
    fn wait(&mut self, id: u64, t: Trigger) {
        self.listen(id, t, Scope::Wait, Owner::Host);
    }
    fn put(&mut self, role: Role, closed: bool) {
        self.world.hands[index(role)] = Some(hand(role, closed));
    }
    fn right(&mut self) -> &mut HandView {
        self.world.hands[1].as_mut().unwrap()
    }
    fn tick(&mut self) -> Vec<(u64, Phase)> {
        self.now += self.dt;
        self.world.t_us = self.now.saturating_sub(1);
        self.world.seq += 1;
        self.events.clear();
        self.engine.update(
            &self.world,
            self.now,
            &mut |ask| {
                self.asks.push(*ask);
                self.allow
            },
            &mut self.events,
        );
        self.events.iter().map(|e| (e.id.0, e.phase)).collect()
    }
    fn close(&mut self, closed: bool) -> Vec<(u64, Phase)> {
        self.put(RIGHT, closed);
        self.tick()
    }
}

#[test]
fn any_binds_the_whole_tree_and_none_checks_both_hands() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let facing = Trigger::primitive(Primitive::Facing {
            hand: HandSel::Any,
            palm: true,
        });
        let pinching = Trigger::pinch(HandSel::Any, Finger::Index);
        r.wait(1, Trigger::new(Node::All(vec![facing, pinching.clone()])));
        r.wait(2, Trigger::new(Node::None(vec![pinching])));
        r.put(LEFT, false);
        r.put(RIGHT, true);
        r.right().facing = Some(1.0);
        assert_eq!(r.tick(), [(2, Began)]);
        assert_eq!(r.tick(), [(2, Ended)]);
        assert!(r.tick().is_empty());
        r.right().facing = Some(0.1);
        assert!(r.tick().is_empty());
        assert_eq!(r.tick(), [(1, Began)]);
        assert_eq!(r.events[0].hand, Some(RIGHT));
        assert_eq!(r.events[0].score, 0.9);
        r.put(LEFT, true);
        assert_eq!(r.tick(), [(1, Began), (1, Changed)]);
        r.world.hands = [None, None];
        assert_eq!(r.tick(), [(1, Cancelled), (1, Cancelled), (2, Began)]);
        assert_eq!(r.events[2].hand, None);
    }
}

#[test]
fn missing_world_landmarks_end_a_pose_and_a_lost_hand_ends_only_presence() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let sel = HandSel::Right;
        r.wait(
            1,
            Trigger::primitive(Primitive::Pose {
                hand: sel,
                is: Pose::Open,
            }),
        );
        r.wait(2, Trigger::primitive(Primitive::Present { hand: sel }));
        r.wait(
            3,
            Trigger::primitive(Primitive::Extended {
                hand: sel,
                fingers: [false, true, false, false, false],
                others_curled: true,
            }),
        );
        r.world.hands[1] = Some(synth_view(&SynthHand::open(RIGHT, [0.5; 2]), 1, 0));
        assert!(r.tick().is_empty());
        assert_eq!(r.tick(), [(1, Began), (2, Began)]);
        r.right().extension = None;
        assert_eq!(r.tick(), [(1, Ended), (2, Changed)]);
        r.right().extension = Some([0.05, 0.81, 0.1, 0.2, 0.1]);
        r.tick();
        assert_eq!(r.tick(), [(3, Began), (2, Changed)]);
        assert_eq!(r.events[0].score, 0.8);
        let last = r.events[0].point;
        r.world.hands[1] = None;
        assert_eq!(r.tick(), [(2, Ended), (3, Cancelled)]);
        assert_eq!(r.events[1].point, last);
    }
}

#[test]
fn coasting_keeps_the_hold_clock_but_waits_for_a_tracked_frame() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.wait(1, pinch().with_hold(0.3));
        r.close(true);
        assert!(r.tick().is_empty());
        let start = r.now;
        let origin = r.right().pinch_point(Finger::Index);
        assert!(r.engine.pinches()[1][1].began);
        r.right().quality = Quality::Coasting;
        r.now += 350_000;
        assert!(r.tick().is_empty());
        assert_eq!(r.engine.holds().next().unwrap().progress, 1.0);
        assert!(!r.engine.pinches()[1][1].began);
        r.right().quality = Quality::Tracked;
        r.right().joints[8][0] += 10.0;
        assert_eq!(r.tick(), [(1, Began)]);
        let e = &r.events[0];
        assert_eq!(e.origin, origin);
        assert_eq!(e.point[0], origin[0] + 5.0);
        assert_eq!(e.duration, (r.now - start) as f32 / 1e6);
        assert_eq!(e.t_us, r.world.t_us);
        assert_eq!(r.engine.holds().count(), 0);
        r.right().quality = Quality::Coasting;
        assert!(r.tick().is_empty());
        r.right().quality = Quality::Tracked;
        assert_eq!(r.tick(), [(1, Changed)]);
        r.right().track_id = 7;
        assert_eq!(r.tick(), [(1, Cancelled)]);
        assert!(r.tick().is_empty());
        assert_eq!(r.engine.holds().count(), 1);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn every_release_is_exactly_one_click_or_drag(
        dt in prop::sample::select(STEPS.to_vec()),
        duration in 1_u64..700_000,
        during in 0.0_f32..0.6,
        release in 0.0_f32..0.6,
    ) {
        let mut r = Rig::new(dt);
        let t = pinch();
        r.wait(1, t.clone().with_tap(0.3));
        r.wait(2, drag(&t));
        r.close(true);
        r.tick();
        let start = r.now;
        let unit = r.right().camera_hu;
        let mut phases = vec![];
        if duration > dt {
            r.right().camera[5][0] += during * unit;
            phases.extend(r.tick());
        }
        r.now = start + duration - dt;
        r.put(RIGHT, false);
        r.right().camera[5][0] += release * unit;
        phases.extend(r.tick());
        let dragged = duration >= 300_000 || release >= 0.3 || (duration > dt && during >= 0.3);
        let expected = if dragged { vec![(2, Began), (2, Ended)] } else { vec![(1, Fired)] };
        prop_assert_eq!(phases, expected);
    }
}

#[test]
fn tap_and_hold_split_at_the_exact_time_limit_and_only_or_move_catches_a_late_release() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let t = pinch();
        r.wait(1, t.clone().with_tap(0.3));
        r.wait(2, drag(&t));
        r.wait(3, t.with_hold(0.3));
        r.close(true);
        r.tick();
        r.now += 300_000 - dt;
        assert_eq!(r.close(false), [(2, Began), (2, Ended)]);
        assert_eq!(r.events[0].duration, 0.3);
        assert_eq!(r.events[1].duration, 0.3);
    }
}

#[test]
fn a_hold_that_wants_a_still_hand_begins_anew_wherever_the_hand_goes() {
    let holds = |still| Trigger {
        hold: Some(Hold {
            seconds: 0.5,
            or_move: None,
            still,
            ring: true,
        }),
        ..Trigger::primitive(Primitive::Pose {
            hand: RIGHT.into(),
            is: Pose::Open,
        })
    };
    for dt in STEPS {
        let mut r = Rig::new(dt);
        r.wait(1, holds(None));
        r.wait(2, holds(Some(0.3)));
        // The palm goes to and fro twice a second, by `swing` hand units to either side.
        let show = |r: &mut Rig, swing: f32, seconds: f32| {
            let until = r.now + (seconds * 1e6) as u64;
            let mut began = vec![];
            while r.now < until {
                let mut hand = SynthHand::open(RIGHT, [0.5; 2]);
                let way = (r.now as f32 * 1e-6 * 2.0 * std::f32::consts::TAU).sin();
                hand.at[0] += swing * way * hand.size * 0.75;
                r.world.hands[1] = Some(synth_view(&hand, 2, r.now));
                began.extend(r.tick().into_iter().filter(|e| e.1 == Began).map(|e| e.0));
            }
            began
        };
        assert_eq!(show(&mut r, 1.0, 3.0), [1], "somebody waves");
        assert!(r.engine.holds().all(|ring| ring.progress < 0.7));
        assert_eq!(show(&mut r, 0.02, 1.0), [2], "and then keeps still");
    }
}

#[test]
fn a_double_tap_uses_the_second_begin_and_a_cooldown_covers_both_hands() {
    for dt in STEPS {
        let mut r = Rig::new(dt);
        let t = Trigger {
            double_tap: Some(0.4),
            cooldown: Some(1.0),
            ..Trigger::pinch(HandSel::Any, Finger::Index)
        };
        r.wait(1, t);
        r.put(LEFT, false);
        r.close(false);
        r.close(true);
        assert!(r.close(false).is_empty());
        r.now += 390_000 - 2 * dt;
        r.close(true);
        r.tick();
        assert_eq!(r.close(false), [(1, Fired)]);
        for _ in 0..2 {
            r.put(LEFT, true);
            r.tick();
            r.put(LEFT, false);
            assert!(r.tick().is_empty());
        }
        r.now += 1_000_000;
        r.tick();
        for i in 0..2 {
            r.put(LEFT, true);
            r.tick();
            r.put(LEFT, false);
            assert_eq!(r.tick().len(), i);
        }
        assert_eq!(r.events[0].hand, Some(LEFT));
    }
}

#[test]
fn a_sequence_consumes_the_first_edge_and_obeys_the_deadline() {
    let (a, b) = (Cell::default(), Cell::default());
    let mut r = Rig::new(50_000);
    r.wait(
        1,
        Trigger::new(Node::Seq {
            first: Box::new(custom(&a).with_tap(0.2)),
            then: Box::new(custom(&b).with_hold(0.1)),
            within: 0.2,
        }),
    );
    for delay in [1, 0, 0] {
        a.set(1.0);
        r.tick();
        r.tick();
        a.set(0.0);
        r.tick();
        r.now += delay;
        b.set(1.0);
        for _ in 0..3 {
            assert!(r.tick().is_empty());
        }
        assert_eq!(r.tick().len(), usize::from(delay == 0));
        b.set(0.0);
        r.tick();
        b.set(1.0);
        for _ in 0..4 {
            assert!(r.tick().is_empty());
        }
        b.set(0.0);
        r.tick();
    }
}

#[test]
fn near_uses_camera_depth_and_hysteresis_while_inside_reads_world_pixels() {
    let mut r = Rig::new(33_333);
    r.put(LEFT, false);
    r.put(RIGHT, false);
    let joint = |role| Point::new(PointNode::Joint(role, 8));
    r.wait(
        1,
        Trigger::primitive(Primitive::Near {
            a: joint(LEFT),
            b: joint(RIGHT),
            within: 0.35,
        }),
    );
    r.wait(
        2,
        Trigger::primitive(Primitive::Inside {
            point: joint(RIGHT),
            region: Region::Rect([0.0, 0.0, 20.0, 20.0]),
        }),
    );
    let p = r.world.hands[0].as_ref().unwrap().camera[8];
    r.right().joints[8] = [10.0, 12.0];
    r.right().camera[8] = p;
    r.tick();
    assert_eq!(r.tick(), [(1, Began), (2, Began)]);
    assert_eq!(r.events[0].point, [10.0, 12.0]);
    let unit = r.right().camera_hu;
    r.right().camera[8][0] += unit * 0.4;
    r.right().joints[8] = [25.0, 12.0];
    assert_eq!(r.tick(), [(2, Ended), (1, Changed)]);
    r.right().camera[8][0] += unit * 0.1;
    assert_eq!(r.tick(), [(1, Ended)]);
    r.right().camera[8] = p;
    r.right().camera_hu *= 2.0;
    for _ in 0..3 {
        assert!(r.tick().is_empty());
    }
}

#[test]
#[ignore = "dev profile timing, run with --ignored --nocapture"]
fn fifty_triggers_on_two_hands() {
    let mut r = Rig::new(33_333);
    r.put(LEFT, false);
    r.put(RIGHT, false);
    for id in 0..50 {
        let any = HandSel::Any;
        let pinch = Trigger::pinch(any, Finger::Index);
        let trigger = match id % 5 {
            0 => pinch.with_tap(0.3),
            1 => drag(&pinch),
            2 => Trigger::primitive(Primitive::Facing {
                hand: any,
                palm: true,
            }),
            3 => Trigger::primitive(Primitive::Swipe {
                hand: any,
                direction: None,
            }),
            _ => Trigger::new(Node::All(vec![
                Trigger::primitive(Primitive::Present { hand: any }),
                Trigger::primitive(Primitive::Extended {
                    hand: any,
                    fingers: [false, true, false, false, false],
                    others_curled: false,
                }),
            ])),
        };
        r.wait(id, trigger);
    }
    let frames = 10_000;
    let mut run = |start: u64, count: u64| {
        for frame in start..start + count {
            r.world.t_us = frame * r.dt;
            for hand in r.world.hands.iter_mut().flatten() {
                hand.pinch[1] = f32::from(frame % 20 < 10);
            }
            r.events.clear();
            r.engine
                .update(&r.world, r.world.t_us, &mut |_| true, &mut r.events);
            std::hint::black_box(&r.events);
        }
    };
    run(0, 100);
    let start = std::time::Instant::now();
    run(100, frames);
    eprintln!(
        "50 triggers, two hands, mean {:?}",
        start.elapsed() / frames as u32
    );
}

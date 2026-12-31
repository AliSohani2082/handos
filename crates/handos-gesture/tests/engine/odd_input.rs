//! Whatever the tracker and the scripts do, nothing panics, every gesture that begins ends, and
//! nobody shares a pinch they do not own.

use std::collections::HashMap;

use super::*;

const PROCESS: Owner = Owner::Process {
    generation: 1,
    process: 2,
};

fn all(children: Vec<Trigger>) -> Trigger {
    Trigger::new(Node::All(children))
}

fn registrations(score: &Cell) -> Vec<Listen> {
    let any = Trigger::pinch(HandSel::Any, Finger::Index);
    let pointing = Trigger::primitive(Primitive::Extended {
        hand: HandSel::Any,
        fingers: [false, true, false, false, false],
        others_curled: true,
    });
    let near = |within| {
        Trigger::primitive(Primitive::Near {
            a: Point::new(PointNode::Joint(LEFT, 99)),
            b: Point::new(PointNode::Palm(RIGHT)),
            within,
        })
    };
    let string = Trigger::primitive(Primitive::Cross {
        hand: HandSel::Any,
        fingers: [true; 5],
        a: Point::new(PointNode::Pinch(LEFT, Finger::Index)),
        b: Point::new(PointNode::Item(Id(77))),
        min_speed: f32::NAN,
    });
    let base = Scope::Mode("default".into());
    let pushed = Scope::Mode("paint".into());
    let grab = Scope::Grab {
        item: Id(5),
        grace: 0.2,
    };
    let hand = Trigger {
        claims: Some(vec![ResourceSel::Hand(HandSel::Any)]),
        ..pointing.clone()
    };
    [
        (any.clone().with_tap(0.3), base.clone(), Owner::Host),
        (drag(&any), base.clone(), Owner::Host),
        (
            Trigger {
                double_tap: Some(0.4),
                ..any.clone()
            },
            Scope::Wait,
            PROCESS,
        ),
        (pinch(), grab.clone(), PROCESS),
        (
            Trigger::pinch(LEFT, Finger::Index),
            grab,
            Owner::Generation(1),
        ),
        (
            Trigger {
                cooldown: Some(0.1),
                ..pinch()
            },
            pushed.clone(),
            PROCESS,
        ),
        (hand, pushed, Owner::Generation(1)),
        (
            all(vec![pinch().with_tap(0.3), custom(score)]),
            Scope::Wait,
            Owner::Host,
        ),
        (all(vec![]), base.clone(), Owner::Host),
        (
            Trigger::new(Node::None(vec![pointing, any.clone()])),
            Scope::Wait,
            Owner::Host,
        ),
        (
            Trigger::new(Node::Any(vec![near(0.3), near(f32::NAN), string])),
            base,
            Owner::Host,
        ),
        (
            Trigger::new(Node::Seq {
                first: Box::new(any.clone()),
                then: Box::new(custom(score)),
                within: 0.8,
            })
            .with_hold(f32::NAN),
            Scope::Wait,
            Owner::Host,
        ),
        (
            Trigger::primitive(Primitive::Shake {
                hand: HandSel::Any,
                axis: Some(9),
            }),
            Scope::Wait,
            Owner::Host,
        ),
        (
            Trigger::primitive(Primitive::Swipe {
                hand: HandSel::Any,
                direction: None,
            }),
            Scope::Wait,
            Owner::Host,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (trigger, scope, owner))| Listen {
        id: Id(i as u64),
        owner,
        trigger,
        scope,
    })
    .collect()
}

#[derive(Clone, Debug)]
struct Step {
    dt: u64,
    hands: [(u8, u32, f32, f32, [f32; 2]); 2],
    score: f32,
    gate: bool,
    act: u8,
}

fn number() -> impl Strategy<Value = f32> {
    prop_oneof![
        4 => 0.0_f32..=1.0,
        4 => Just(1.0_f32),
        3 => Just(0.0_f32),
        1 => prop::sample::select(vec![f32::NAN, f32::INFINITY, -3.0]),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let hand = || {
        (
            0_u8..8,
            0_u32..12,
            number(),
            number(),
            [0.0_f32..1.0, 0.0_f32..1.0],
        )
    };
    let dt = prop_oneof![8 => Just(33_333_u64), 6 => Just(66_667_u64), 1 => Just(0_u64), 1 => Just(3_000_000_u64)];
    (dt, [hand(), hand()], number(), any::<bool>(), 0_u8..40).prop_map(
        |(dt, hands, score, gate, act)| Step {
            dt,
            hands,
            score,
            gate,
            act,
        },
    )
}

fn view(
    role: Role,
    (state, track, pinch, bend, at): (u8, u32, f32, f32, [f32; 2]),
) -> Option<HandView> {
    if state == 0 {
        return None;
    }
    let mut hand = synth_view(&SynthHand::open(role, at), u32::from(track == 0), 0);
    hand.quality = match state {
        1 => Quality::Lost,
        2 => Quality::Coasting,
        _ => Quality::Tracked,
    };
    hand.pinch = [0.0, pinch, 0.0, bend, 0.0];
    hand.extension = (state != 3).then_some([0.0, bend, 0.0, 0.0, 0.0]);
    hand.facing = Some(bend);
    if state == 4 {
        hand.joints[8] = [bend / 0.0, f32::NAN];
        hand.camera_hu = 0.0;
        hand.hu = bend;
    }
    Some(hand)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn events_pair_up_and_a_pinch_has_one_family(steps in prop::collection::vec(step(), 1..80)) {
        let score = Cell::default();
        let listens = registrations(&score);
        let mut r = Rig::new(0);
        let mode = |name: &str, pushed| LiveMode { name: name.into(), pushed };
        let both = [mode("paint", true), mode("default", false)];
        r.engine.set_modes(&both, 0, &mut r.events);
        for l in &listens {
            r.engine.listen(l.clone());
        }
        let mut active: HashMap<(Id, Option<Role>), usize> = HashMap::new();
        for s in steps {
            r.world.hands = [view(LEFT, s.hands[0]), view(RIGHT, s.hands[1])];
            score.set(s.score);
            r.allow = s.gate;
            r.dt = s.dt;
            let mut events = vec![];
            match s.act {
                0 => r.engine.set_modes(&both, r.now, &mut events),
                1 => r.engine.set_modes(&both[1..], r.now, &mut events),
                2 => r.engine.set_modes(&[], r.now, &mut events),
                3 => r.engine.claim(PROCESS, &[Resource::Hand(RIGHT)], r.now, &mut events),
                4 => r.engine.claim(Owner::Generation(1), &[Resource::Pinch(LEFT, Finger::Index), Resource::Pointer], r.now, &mut events),
                5 => {
                    r.engine.release(PROCESS);
                    active.retain(|(id, _), _| listens[id.0 as usize].owner != PROCESS);
                    for l in listens.iter().filter(|l| l.owner == PROCESS) {
                        r.engine.listen(l.clone());
                    }
                }
                6 => {
                    r.engine.listen(listens[3].clone());
                    active.retain(|(id, _), _| *id != Id(3));
                }
                7 => {
                    r.engine.cancel_all(r.now, &mut events);
                    prop_assert!(r.engine.holds().next().is_none());
                }
                _ => {}
            }
            r.tick();
            events.append(&mut r.events);
            for e in &events {
                prop_assert!(e.point.into_iter().chain(e.origin).all(f32::is_finite), "{:?}", e);
                prop_assert!((0.0..=1.0).contains(&e.score) && e.duration >= 0.0, "{:?}", e);
                let key = (e.id, e.hand);
                match e.phase {
                    Began => prop_assert!(active.insert(key, e.id.0 as usize).is_none(), "{:?}", e),
                    Changed => prop_assert!(active.contains_key(&key), "{:?}", e),
                    Ended | Cancelled => prop_assert!(active.remove(&key).is_some(), "{:?}", e),
                    Fired => prop_assert!(!active.contains_key(&key), "{:?}", e),
                }
            }
            for role in [LEFT, RIGHT] {
                let mut families: Vec<_> = active
                    .iter()
                    .map(|((_, hand), &i)| (hand, &listens[i]))
                    .filter(|(hand, l)| {
                        l.trigger.resources(**hand).iter().any(|r| {
                            r.conflicts(Resource::Pinch(role, Finger::Index))
                        })
                    })
                    .map(|(_, l)| l.trigger.family)
                    .collect();
                families.sort_unstable();
                families.dedup();
                prop_assert!(families.len() <= 1, "{:?}", families);
                let holder = r.engine.holder(Resource::Pinch(role, Finger::Index), None);
                prop_assert!(families.is_empty() || holder.is_some());
            }
            prop_assert_eq!(r.engine.report().len(), listens.len());
            prop_assert!(r.engine.holds().all(|h| (0.0..=1.0).contains(&h.progress)));
        }
    }
}

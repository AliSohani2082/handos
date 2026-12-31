//! Random commands, hands and clocks: nothing may panic or put a NaN on the screen.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::Arc;

use common::*;
use handos_hands::{features::Finger, synth::SynthHand};
use handos_model::{
    Bool, Id, Num, P2, Point, Role,
    command::{Accepts, Detach, GrabSpec, Tether},
    event::{Phase, TriggerEvent},
    item::{
        AnchorLost, Burst, Easing, Fit, Follow, Hit, ImageData, ItemSpec, Kind, Prop, TextAlign,
        Vertex,
    },
    signal::{NumNode, PointNode},
    trigger::{HandSel, Region},
};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Step {
    Create(u64, Kind, Vec<Prop>),
    Set(u64, Vec<Prop>),
    Animate(u64, Vec<Prop>, f32, Easing),
    Remove(u64, f32),
    Own(u64),
    Finish(u64),
    Pluck(u64, f32, f32),
    Burst(P2, u16, f32),
    Grab(u64, u64, HandSel, Option<[f32; 2]>, f32),
    Target(u64, Region, bool),
    Accept(u64, u64),
    Drop(u64),
    Release,
    Restyle,
    Hand(Role, Option<([f32; 2], f32, bool)>),
    Trigger(u64, Phase, Role, P2),
    /// Milliseconds, backwards too.
    Clock(i64),
    Track,
    Render,
}

fn odd() -> BoxedStrategy<f32> {
    prop_oneof![
        6 => -50.0f32..1500.0,
        3 => 0.0f32..1.5,
        1 => prop_oneof![
            Just(0.0),
            Just(f32::NAN),
            Just(f32::INFINITY),
            Just(f32::NEG_INFINITY),
            Just(1e30),
            Just(-1e30),
            Just(1e-30),
        ],
    ]
    .boxed()
}

fn at() -> BoxedStrategy<P2> {
    [odd(), odd()].boxed()
}

fn role() -> BoxedStrategy<Role> {
    prop_oneof![Just(Role::Left), Just(Role::Right)].boxed()
}

fn item() -> BoxedStrategy<u64> {
    prop_oneof![20 => 1000u64..1008, 1 => 1u64..3].boxed()
}

fn point() -> BoxedStrategy<Point> {
    prop_oneof![
        at().prop_map(Point::fixed),
        role().prop_map(palm),
        role().prop_map(|role| tip(role, Finger::Index)),
        role().prop_map(|role| Point::new(PointNode::Pinch(role, Finger::Index))),
        item().prop_map(|id| Point::new(PointNode::Item(Id(id)))),
        (role(), odd()).prop_map(|(role, dx)| palm(role).offset([num(dx), num(3.0)])),
        role().prop_map(|role| palm(role).smooth(0.1)),
    ]
    .boxed()
}

fn number() -> BoxedStrategy<Num> {
    prop_oneof![
        3 => odd().prop_map(Num::constant),
        1 => role().prop_map(|role| Num::new(NumNode::Pinch(role, Finger::Index))),
        1 => (point(), point()).prop_map(|(a, b)| Num::new(NumNode::Distance(a, b))),
        1 => (odd(), odd()).prop_map(|(a, k)| num(a).spring(k, 5.0)),
    ]
    .boxed()
}

fn color() -> BoxedStrategy<[f32; 4]> {
    [odd(), odd(), odd(), odd()].boxed()
}

fn prop() -> BoxedStrategy<Prop> {
    let moving = prop_oneof![
        point().prop_map(Prop::At),
        [number(), number()].prop_map(Prop::Offset),
        [number(), number()].prop_map(Prop::Extent),
        number().prop_map(Prop::Rotation),
        number().prop_map(Prop::Scale),
        number().prop_map(Prop::Opacity),
        number().prop_map(Prop::Z),
        number().prop_map(Prop::Glow),
        number().prop_map(Prop::Width),
        number().prop_map(Prop::Radius),
        number().prop_map(Prop::Sweep),
        number().prop_map(Prop::Size),
        number().prop_map(Prop::StrokeWidth),
        color().prop_map(Prop::Color),
        proptest::option::of(color()).prop_map(Prop::Fill),
        proptest::option::of(color()).prop_map(Prop::Stroke),
        proptest::option::of(color()).prop_map(Prop::Background),
    ];
    let fixed = prop_oneof![
        [odd(), odd()]
            .prop_map(|[stiffness, damping]| Prop::Follow(Follow::Spring { stiffness, damping })),
        any::<bool>().prop_map(|on| Prop::Visible(Bool::Const(on))),
        role().prop_map(|role| Prop::Visible(Bool::Visible(role))),
        odd().prop_map(|r| Prop::Hit(Hit::Radius(r))),
        Just(Prop::Hit(Hit::Bounds)),
        prop_oneof![
            Just(AnchorLost::Hide),
            Just(AnchorLost::Hold),
            Just(AnchorLost::Remove)
        ]
        .prop_map(Prop::OnAnchorLost),
        ".{0,12}".prop_map(Prop::Text),
        odd().prop_map(Prop::Padding),
        proptest::option::of(odd()).prop_map(Prop::MaxWidth),
        proptest::option::of(odd()).prop_map(Prop::BoxWidth),
        Just(Prop::Align(TextAlign::Right)),
        (0u32..3, 0u32..3).prop_map(|(w, h)| {
            let pixels = vec![0; (w * h * 4) as usize];
            Prop::Image(Arc::new(ImageData::new(w, h, pixels).unwrap()))
        }),
        prop_oneof![Just(Fit::Contain), Just(Fit::Cover), Just(Fit::Fill)].prop_map(Prop::Fit),
        proptest::collection::vec(
            prop_oneof![point().prop_map(Vertex::At), at().prop_map(Vertex::Offset)],
            0..4
        )
        .prop_map(Prop::Points),
        point().prop_map(Prop::From),
        point().prop_map(Prop::To),
        odd().prop_map(Prop::Smoothing),
        proptest::option::of((color(), odd())).prop_map(Prop::Joints),
        proptest::option::of(color()).prop_map(Prop::Outline),
        proptest::collection::vec(item().prop_map(Id), 0..4).prop_map(Prop::Children),
        Just(Prop::Tags(vec!["a".into()])),
    ];
    prop_oneof![moving, fixed].boxed()
}

fn props() -> BoxedStrategy<Vec<Prop>> {
    proptest::collection::vec(prop(), 0..6).boxed()
}

fn kind() -> BoxedStrategy<Kind> {
    proptest::sample::select(vec![
        Kind::Text,
        Kind::Image,
        Kind::Rect,
        Kind::Ellipse,
        Kind::Line,
        Kind::Polyline,
        Kind::Stroke,
        Kind::Group,
        Kind::String,
        Kind::Skeleton(Role::Left),
    ])
    .boxed()
}

fn region() -> BoxedStrategy<Region> {
    prop_oneof![
        [odd(), odd(), odd(), odd()].prop_map(Region::Rect),
        (point(), odd()).prop_map(|(center, radius)| Region::Circle { center, radius }),
        proptest::collection::vec([0.0f32..1600.0, 0.0f32..1200.0], 0..5)
            .prop_map(|path| Region::Polygon(Arc::new(path))),
        item().prop_map(|id| Region::Item(Id(id))),
    ]
    .boxed()
}

fn step() -> BoxedStrategy<Step> {
    let commands = prop_oneof![
        4 => (item(), kind(), props()).prop_map(|(id, kind, props)| Step::Create(id, kind, props)),
        3 => (item(), props()).prop_map(|(id, props)| Step::Set(id, props)),
        3 => (item(), props(), odd()).prop_map(|(id, props, seconds)| {
            Step::Animate(id, props, seconds, Easing::InOut)
        }),
        1 => (item(), odd()).prop_map(|(id, fade)| Step::Remove(id, fade)),
        1 => item().prop_map(Step::Own),
        1 => item().prop_map(Step::Finish),
        2 => (item(), odd(), odd()).prop_map(|(id, at, k)| Step::Pluck(id, at, k)),
        1 => (at(), any::<u16>(), odd()).prop_map(|(at, n, v)| Step::Burst(at, n, v)),
        1 => (2000u64..2004).prop_map(Step::Drop),
        1 => (3000u64..3003).prop_map(Step::Drop),
        1 => (3000u64..3003, item()).prop_map(|(target, item)| Step::Accept(target, item)),
        1 => prop_oneof![Just(Step::Release), Just(Step::Restyle)],
        2 => (3000u64..3003, region(), any::<bool>())
            .prop_map(|(id, region, ask)| Step::Target(id, region, ask)),
        4 => (
            2000u64..2004,
            item(),
            prop_oneof![Just(HandSel::Left), Just(HandSel::Right), Just(HandSel::Any)],
            proptest::option::of([odd(), odd()]),
            odd()
        )
            .prop_map(|(id, item, by, detach, k)| Step::Grab(id, item, by, detach, k)),
    ];
    let phase = proptest::sample::select(vec![
        Phase::Began,
        Phase::Began,
        Phase::Changed,
        Phase::Ended,
        Phase::Cancelled,
        Phase::Fired,
    ]);
    let hand = proptest::option::weighted(
        0.8,
        ([0.0f32..1.0, 0.0f32..1.0], 0.0f32..1.0, any::<bool>()),
    );
    prop_oneof![
        3 => commands,
        2 => (role(), hand).prop_map(|(role, hand)| Step::Hand(role, hand)),
        2 => (2000u64..2004, phase, role(), at())
            .prop_map(|(id, phase, role, at)| Step::Trigger(id, phase, role, at)),
        1 => prop_oneof![4 => 0i64..100, 1 => -500i64..5000].prop_map(Step::Clock),
        3 => Just(Step::Track),
        2 => Just(Step::Render),
    ]
    .boxed()
}

fn run(stage: &mut Stage, step: Step) {
    let now = stage.now_us;
    let scene = &mut stage.scene;
    match step {
        Step::Create(id, kind, props) => scene.create(ItemSpec {
            id: Id(id),
            kind,
            owner: FLOW,
            props,
        }),
        Step::Set(id, props) => scene.set(Id(id), props),
        Step::Animate(id, props, seconds, easing) => {
            scene.animate(Id(id), props, seconds, easing, now);
        }
        Step::Remove(id, fade) => scene.remove(Id(id), fade, now),
        Step::Own(id) => {
            scene.own(Id(id), SCRIPT);
        }
        Step::Finish(id) => scene.finish(Id(id)),
        Step::Pluck(id, at, strength) => scene.pluck(Id(id), at, strength, now),
        Step::Burst(at, count, v) => scene.burst(
            Burst {
                at,
                color: [v; 4],
                count,
                speed: v,
                life: v,
                size: v,
                gravity: v,
            },
            now,
        ),
        Step::Grab(id, item, by, detach, k) => scene.grab(GrabSpec {
            detach: detach.map(|[distance, speed]| Detach { distance, speed }),
            compliance: k,
            tether: if k > 1.0 { Tether::Line } else { Tether::Slime },
            ..grab_spec(id, Id(item), by)
        }),
        Step::Target(id, region, ask) => {
            let accepts = if ask {
                Accepts::Ask
            } else {
                Accepts::Everything
            };
            stage.target(id, region, accepts);
        }
        Step::Accept(target, item) => scene.accept(Id(target), Id(item), true),
        Step::Drop(id) => {
            scene.drop_registration(Id(id), now);
        }
        Step::Release => scene.release(FLOW, 0.1, now),
        Step::Restyle => scene.restyle_defaults(),
        Step::Hand(role, None) => stage.lose(role),
        Step::Hand(role, Some((at, gap, coasting))) => {
            stage.show(SynthHand::pinching(role, at, gap));
            if coasting {
                stage.coast(role);
            }
        }
        Step::Trigger(id, phase, role, point) => {
            let event = TriggerEvent {
                id: Id(id),
                phase,
                hand: Some(role),
                point,
                origin: point,
                score: 1.0,
                t_us: now,
                duration: 0.0,
                detail: None,
            };
            scene.is_candidate(Id(id), role, point);
            scene.on_trigger(&event, &stage.world, now, &mut stage.events);
        }
        Step::Clock(ms) => stage.now_us = now.saturating_add_signed(ms * 1000),
        Step::Track => stage.track(),
        Step::Render => {
            let prims = stage.draw();
            assert!(finite(&prims), "{prims:?}");
        }
    }
    for (id, view) in &stage.world.items {
        let numbers = view.at.iter().chain(&view.bounds);
        assert!(numbers.copied().all(f32::is_finite), "{id:?}: {view:?}");
        assert!(view.bounds[2] >= 0.0 && view.bounds[3] >= 0.0, "{view:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn nothing_breaks_the_scene(steps in proptest::collection::vec(step(), 1..60)) {
        let mut stage = Stage::default();
        for step in steps {
            run(&mut stage, step);
        }
        stage.track();
        let prims = stage.draw();
        prop_assert!(finite(&prims), "{:?}", prims);
        // Whoever was told that a hand hovers is told when it no longer does.
        let hovers: i32 = stage
            .events
            .iter()
            .map(|event| match event {
                handos_model::HostEvent::Grab(event) => match event.phase {
                    handos_model::event::GrabPhase::Hover(on) => if on { 1 } else { -1 },
                    _ => 0,
                },
                _ => 0,
            })
            .sum();
        prop_assert!((0..=2).contains(&hovers), "{}", hovers);
    }
}

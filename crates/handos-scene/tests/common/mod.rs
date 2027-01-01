//! A stage for the scene: synthetic hands in a 1600×1200 world, a text measure, and a stand-in
//! for the trigger engine that only knows the index pinch.
#![allow(dead_code)]

use handos_hands::{Quality, features::Finger, synth::SynthHand};
use handos_model::{
    HostEvent, Id, Num, Owner, P2, Point, Role, Snapshot, Trigger,
    command::{Accepts, Detach, GrabSpec, GrabWants, TargetSpec, Tether},
    event::{GrabPhase, Phase, TargetPhase, TriggerEvent},
    item::{ItemSpec, Kind, Prop},
    signal::PointNode,
    snapshot::{ItemView, OutputView, synth_view},
    trigger::{HandSel, Region},
};
use handos_render::{DisplayList, Measure, Prim, TextRun};
use handos_scene::Scene;

pub const FRAME_US: u64 = 33_333;
pub const FLOW: Owner = Owner::Process {
    generation: 1,
    process: 1,
};
pub const SCRIPT: Owner = Owner::Generation(1);

/// 0.6 of the size per character; one line.
pub struct Chars;

impl Measure for Chars {
    fn measure(&mut self, run: &TextRun) -> P2 {
        [run.text.chars().count() as f32 * run.size * 0.6, run.size]
    }
}

pub struct Stage {
    pub scene: Scene,
    pub world: Snapshot,
    pub now_us: u64,
    /// Everything the scene said since the last [`Stage::heard`].
    pub events: Vec<HostEvent>,
    /// Grabs whose trigger is on, and the hand that made it.
    active: Vec<(Id, Role)>,
    grabs: Vec<(Id, HandSel)>,
    was_closed: [bool; 2],
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            scene: Scene::default(),
            world: Snapshot {
                outputs: vec![OutputView {
                    name: "eDP-1".into(),
                    rect: [0.0, 0.0, 1600.0, 1200.0],
                    primary: true,
                }],
                mode: "default".into(),
                ..Snapshot::default()
            },
            now_us: 1_000_000,
            events: Vec::new(),
            active: Vec::new(),
            grabs: Vec::new(),
            was_closed: [false; 2],
        }
    }
}

const fn index(role: Role) -> usize {
    match role {
        Role::Left => 0,
        Role::Right => 1,
    }
}

impl Stage {
    pub fn item(&mut self, id: u64, kind: Kind, props: Vec<Prop>) -> Id {
        self.scene.create(ItemSpec {
            id: Id(id),
            kind,
            owner: SCRIPT,
            props,
        });
        Id(id)
    }

    /// A 60×40 box.
    pub fn block(&mut self, id: u64, at: Point) -> Id {
        self.item(id, Kind::Rect, vec![Prop::At(at), extent(60.0, 40.0)])
    }

    /// An open hand with its palm at `palm`.
    pub fn open(&mut self, role: Role, palm: P2) {
        self.show(SynthHand::open(role, [palm[0] / 1600.0, palm[1] / 1200.0]));
    }

    /// A hand whose thumb and index meet at `point`, `gap` hand units apart.
    pub fn pinch(&mut self, role: Role, point: P2, gap: f32) {
        let mut hand = SynthHand::pinching(role, [0.5, 0.5], gap);
        let got = synth_view(&hand, 1, 0).pinch_point(Finger::Index);
        hand.at[0] += (point[0] - got[0]) / 1600.0;
        hand.at[1] += (point[1] - got[1]) / 1200.0;
        self.show(hand);
    }

    pub fn show(&mut self, hand: SynthHand) {
        self.world.hands[index(hand.role)] =
            Some(synth_view(&hand, 1 + index(hand.role) as u32, self.now_us));
    }

    pub fn lose(&mut self, role: Role) {
        self.world.hands[index(role)] = None;
    }

    pub fn coast(&mut self, role: Role) {
        self.world.hands[index(role)].as_mut().unwrap().quality = Quality::Coasting;
    }

    pub fn hu(&self, role: Role) -> f32 {
        self.world.hand(role).unwrap().hu
    }

    pub fn track(&mut self) {
        self.now_us += FRAME_US;
        self.world.seq += 1;
        self.scene
            .track(&self.world, self.now_us, &mut Chars, &mut self.events);
        self.scene.views(&mut self.world.items);
    }

    /// One tracking frame as the host runs it: track, engine, views.
    pub fn frame(&mut self) {
        self.track();
        for role in [Role::Left, Role::Right] {
            let hand = self
                .world
                .hand(role)
                .filter(|h| h.quality == Quality::Tracked);
            let Some(hand) = hand else { continue };
            let (point, strength) = (hand.pinch_point(Finger::Index), hand.pinch[1]);
            let was = self.was_closed[index(role)];
            let closed = strength >= if was { 0.45 } else { 0.75 };
            self.was_closed[index(role)] = closed;
            if closed && !was {
                let asked = self.grabs.iter().find(|(id, hand)| {
                    (*hand == HandSel::Any || *hand == HandSel::from(role))
                        && self.scene.is_candidate(*id, role, point)
                });
                if let Some((id, _)) = asked.copied() {
                    self.active.push((id, role));
                    self.trigger(id, role, Phase::Began, point);
                }
            } else if let Some(i) = self.active.iter().position(|(_, by)| *by == role) {
                let (id, _) = self.active[i];
                if closed {
                    self.trigger(id, role, Phase::Changed, point);
                } else {
                    self.active.swap_remove(i);
                    self.trigger(id, role, Phase::Ended, point);
                }
            }
        }
        self.scene.views(&mut self.world.items);
    }

    pub fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    pub fn trigger(&mut self, id: Id, hand: Role, phase: Phase, point: P2) {
        let event = TriggerEvent {
            id,
            phase,
            hand: Some(hand),
            point,
            origin: point,
            score: 1.0,
            t_us: self.now_us,
            duration: 0.0,
            detail: None,
        };
        assert!(
            self.scene
                .on_trigger(&event, &self.world, self.now_us, &mut self.events)
        );
        self.scene.views(&mut self.world.items);
    }

    /// The hand's hold ends the way a lost hand ends it.
    pub fn cancel(&mut self, role: Role) {
        let i = self.active.iter().position(|(_, by)| *by == role).unwrap();
        let (id, _) = self.active.swap_remove(i);
        self.was_closed[index(role)] = false;
        self.trigger(id, role, Phase::Cancelled, [0.0; 2]);
    }

    pub fn draw(&mut self) -> Vec<Prim> {
        let mut out = DisplayList::default();
        self.scene
            .render(&self.world, self.now_us, &mut Chars, &mut out);
        out.0
    }

    /// Renders for `seconds` at 60 Hz.
    pub fn wait(&mut self, seconds: f32) {
        for _ in 0..(seconds * 60.0).ceil() as usize {
            self.now_us += 16_667;
            self.draw();
        }
        self.scene.views(&mut self.world.items);
    }

    pub fn view(&self, id: Id) -> &ItemView {
        &self.world.items[&id]
    }

    pub fn at(&self, id: Id) -> P2 {
        self.view(id).at
    }

    pub fn grab(&mut self, id: u64, item: Id, by: HandSel, detach: bool) -> Id {
        self.grabs.push((Id(id), by));
        self.scene.grab(GrabSpec {
            detach: detach.then_some(Detach {
                distance: 1.0,
                speed: 8.0,
            }),
            ..grab_spec(id, item, by)
        });
        Id(id)
    }

    pub fn target(&mut self, id: u64, region: Region, accepts: Accepts) -> Id {
        self.scene.target(TargetSpec {
            id: Id(id),
            owner: SCRIPT,
            region,
            accepts,
            wants_hover: true,
        });
        Id(id)
    }

    /// What the grabs and targets said, in order, and forgets it.
    pub fn heard(&mut self) -> Vec<Said> {
        self.events
            .drain(..)
            .filter_map(|event| match event {
                HostEvent::Grab(event) => Some(Said::Grab(event.phase, event.target)),
                HostEvent::Target(event) => Some(Said::Target(event.id, event.phase)),
                HostEvent::Removed(id) => Some(Said::Removed(id)),
                _ => None,
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    Grab(GrabPhase, Option<Id>),
    Target(Id, TargetPhase),
    Removed(Id),
}

pub fn said(phase: GrabPhase) -> Said {
    Said::Grab(phase, None)
}

/// The defaults of `h.interact.grab`, without `detach`, wanting every event.
pub fn grab_spec(id: u64, item: Id, by: HandSel) -> GrabSpec {
    GrabSpec {
        id: Id(id),
        owner: SCRIPT,
        item,
        by: Trigger::pinch(by, Finger::Index),
        hover_radius: 0.6,
        grab_radius: 0.4,
        detach: None,
        compliance: 0.35,
        tether: Tether::Slime,
        grace: 0.3,
        wants: GrabWants {
            hover: true,
            grab: true,
            detach: true,
            drop: true,
            cancel: true,
        },
    }
}

pub fn num(value: f32) -> Num {
    Num::constant(value)
}

pub fn extent(w: f32, h: f32) -> Prop {
    Prop::Extent([num(w), num(h)])
}

pub fn offset(x: f32, y: f32) -> Prop {
    Prop::Offset([num(x), num(y)])
}

pub fn palm(role: Role) -> Point {
    Point::new(PointNode::Palm(role))
}

pub fn tip(role: Role, finger: Finger) -> Point {
    Point::new(PointNode::Joint(role, finger.tip()))
}

pub fn fixed(x: f32, y: f32) -> Point {
    Point::fixed([x, y])
}

pub fn gap(a: P2, b: P2) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[track_caller]
pub fn close(a: P2, b: P2) {
    assert!(gap(a, b) < 0.6, "{a:?} is not {b:?}");
}

/// Every number in the list, to check that all are finite.
pub fn finite(prims: &[Prim]) -> bool {
    prims.iter().all(|prim| {
        let numbers = format!("{prim:?}");
        prim.bounds().iter().all(|v| v.is_finite())
            && !numbers.contains("NaN")
            && !numbers.contains("inf")
    })
}

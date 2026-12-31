//! Signals: immutable expressions a script builds once and the host evaluates every frame.
//!
//! A [`Point`] is a position and a [`Num`] a number that change by themselves, because they read
//! the hands, the pointer or another item. Both are cheap to clone (`Arc`). [`SignalState`]
//! evaluates them against a [`Snapshot`] and holds what springs and smoothing remember between
//! frames, so the same expression can be evaluated by the host at display rate and by the script
//! thread for `sig:get()` without the two disturbing each other.
//!
//! Evaluation returns `None` when the value does not exist right now: a landmark of a hand that
//! is not visible, the position of an item that is gone.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
};

use handos_hands::{Role, features::Finger, identity::index};

use crate::{Id, P2, Snapshot};

/// Signals are evaluated on every frame, so scripts may not build one that costs more than this
/// ([`Point::cost`]). Whatever moves with a hand needs a dozen.
pub const MAX_COST: u32 = 256;
/// A pause longer than this (sleep, a stalled output) does not replay the missed motion.
const MAX_ADVANCE_S: f32 = 0.25;
/// State that no evaluation touched for this long is forgotten.
const FORGET_US: u64 = 2_000_000;

/// Unique per stateful node, so one spring shared by several items steps once per frame.
fn next_key() -> u64 {
    static KEYS: AtomicU64 = AtomicU64::new(1);
    KEYS.fetch_add(1, Ordering::Relaxed)
}

/// A value the host or a service writes and signals read, such as a recording's level.
#[derive(Clone, Debug, Default)]
pub struct Cell(Arc<AtomicU32>);

impl Cell {
    pub fn new(value: f32) -> Self {
        Self(Arc::new(AtomicU32::new(value.to_bits())))
    }

    pub fn set(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

#[derive(Clone, Debug)]
pub struct Point {
    node: Arc<PointNode>,
    cost: u32,
}

#[derive(Debug)]
pub enum PointNode {
    /// A fixed position in world pixels.
    Fixed(P2),
    /// A fraction of an output's rectangle; `None` names the output the hands map onto.
    Output {
        name: Option<String>,
        at: P2,
    },
    Joint(Role, usize),
    Palm(Role),
    /// Where the hand points: the thumb, index and middle fingertips' middle, held still while
    /// they pinch. The pointer preset follows it.
    Aim(Role),
    /// Halfway between the thumb tip and that finger's tip.
    Pinch(Role, Finger),
    /// A landmark with position, turn and size removed (ADR 13). Not a screen position.
    Align(Role, usize),
    /// The system pointer.
    Pointer,
    /// The centre of a canvas item.
    Item(Id),
    Lerp(Point, Point, Num),
    Offset(Point, [Num; 2]),
    Smooth {
        key: u64,
        of: Point,
        tau: f32,
    },
}

impl Point {
    pub fn new(node: PointNode) -> Self {
        let parts = match &node {
            PointNode::Fixed(_)
            | PointNode::Output { .. }
            | PointNode::Joint(..)
            | PointNode::Palm(_)
            | PointNode::Aim(_)
            | PointNode::Pinch(..)
            | PointNode::Align(..)
            | PointNode::Pointer
            | PointNode::Item(_) => 0,
            PointNode::Lerp(a, b, t) => sum([a.cost, b.cost, t.cost]),
            PointNode::Offset(p, [x, y]) => sum([p.cost, x.cost, y.cost]),
            PointNode::Smooth { of, .. } => of.cost,
        };
        Self {
            node: Arc::new(node),
            cost: parts.saturating_add(1),
        }
    }

    /// How many nodes one evaluation visits. A part used twice counts twice: `lerp(p, p, 0.5)`
    /// costs twice what `p` does, so thirty of them on top of each other would take minutes.
    pub fn cost(&self) -> u32 {
        self.cost
    }

    pub fn fixed(at: P2) -> Self {
        Self::new(PointNode::Fixed(at))
    }

    pub fn node(&self) -> &PointNode {
        &self.node
    }

    pub fn offset(&self, by: [Num; 2]) -> Self {
        Self::new(PointNode::Offset(self.clone(), by))
    }

    /// Follows the point with an exponential lag of `tau` seconds.
    pub fn smooth(&self, tau: f32) -> Self {
        Self::new(PointNode::Smooth {
            key: next_key(),
            of: self.clone(),
            tau,
        })
    }

    pub fn lerp(a: &Self, b: &Self, t: Num) -> Self {
        Self::new(PointNode::Lerp(a.clone(), b.clone(), t))
    }

    /// Which hands (left, right) the value depends on.
    pub fn hands(&self) -> [bool; 2] {
        let one = |role| {
            let mut hands = [false; 2];
            hands[index(role)] = true;
            hands
        };
        match self.node() {
            PointNode::Fixed(_)
            | PointNode::Output { .. }
            | PointNode::Pointer
            | PointNode::Item(_) => [false; 2],
            PointNode::Joint(role, _)
            | PointNode::Palm(role)
            | PointNode::Aim(role)
            | PointNode::Pinch(role, _)
            | PointNode::Align(role, _) => one(*role),
            PointNode::Lerp(a, b, t) => either(either(a.hands(), b.hands()), t.hands()),
            PointNode::Offset(p, [x, y]) => either(p.hands(), either(x.hands(), y.hands())),
            PointNode::Smooth { of, .. } => of.hands(),
        }
    }

    /// The hand this point is a landmark of, when it is one directly (not offset, not mixed).
    pub fn landmark(&self) -> Option<Role> {
        match self.node() {
            PointNode::Joint(role, _) | PointNode::Palm(role) | PointNode::Pinch(role, _) => {
                Some(*role)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Num {
    node: Arc<NumNode>,
    cost: u32,
}

#[derive(Debug)]
pub enum NumNode {
    Const(f32),
    /// 0 with the fingers apart, 1 closed.
    Pinch(Role, Finger),
    /// 0 curled, 1 straight.
    Extension(Role, Finger),
    /// 0 with the palm to the camera, 1 with the back of the hand to it.
    Facing(Role),
    /// Radians; 0 with the fingers up, positive leaning right on screen.
    Roll(Role),
    /// 1 while tracked, 0.5 while coasting, 0 while lost. Always has a value.
    Quality(Role),
    /// World pixels between two points.
    Distance(Point, Point),
    /// Radians of the line from the first point to the second; 0 pointing right.
    Angle(Point, Point),
    /// The point's x (0) or y (1).
    Axis(Point, usize),
    Scale(Num, f32),
    Clamp(Num, f32, f32),
    /// `[from_a, from_b, to_a, to_b]`, linear and unclamped.
    Remap(Num, [f32; 4]),
    Spring {
        key: u64,
        of: Num,
        stiffness: f32,
        damping: f32,
    },
    /// Ramps from 0 to 1 once, starting at `start_us`.
    Timer {
        start_us: u64,
        seconds: f32,
    },
    Cell(Cell),
}

impl Num {
    pub fn new(node: NumNode) -> Self {
        let parts = match &node {
            NumNode::Const(_)
            | NumNode::Pinch(..)
            | NumNode::Extension(..)
            | NumNode::Facing(_)
            | NumNode::Roll(_)
            | NumNode::Quality(_)
            | NumNode::Timer { .. }
            | NumNode::Cell(_) => 0,
            NumNode::Distance(a, b) | NumNode::Angle(a, b) => sum([a.cost, b.cost]),
            NumNode::Axis(p, _) => p.cost,
            NumNode::Scale(n, _) | NumNode::Clamp(n, ..) | NumNode::Remap(n, _) => n.cost,
            NumNode::Spring { of, .. } => of.cost,
        };
        Self {
            node: Arc::new(node),
            cost: parts.saturating_add(1),
        }
    }

    /// Like [`Point::cost`].
    pub fn cost(&self) -> u32 {
        self.cost
    }

    pub fn constant(value: f32) -> Self {
        Self::new(NumNode::Const(value))
    }

    pub fn node(&self) -> &NumNode {
        &self.node
    }

    /// The value, if it can never change.
    pub fn as_const(&self) -> Option<f32> {
        match self.node() {
            NumNode::Const(value) => Some(*value),
            _ => None,
        }
    }

    pub fn scale(&self, k: f32) -> Self {
        Self::new(NumNode::Scale(self.clone(), k))
    }

    pub fn clamp(&self, lo: f32, hi: f32) -> Self {
        Self::new(NumNode::Clamp(self.clone(), lo.min(hi), hi.max(lo)))
    }

    pub fn remap(&self, from: [f32; 2], to: [f32; 2]) -> Self {
        Self::new(NumNode::Remap(
            self.clone(),
            [from[0], from[1], to[0], to[1]],
        ))
    }

    pub fn spring(&self, stiffness: f32, damping: f32) -> Self {
        Self::new(NumNode::Spring {
            key: next_key(),
            of: self.clone(),
            stiffness,
            damping,
        })
    }

    pub fn hands(&self) -> [bool; 2] {
        let one = |role| {
            let mut hands = [false; 2];
            hands[index(role)] = true;
            hands
        };
        match self.node() {
            NumNode::Const(_) | NumNode::Timer { .. } | NumNode::Cell(_) => [false; 2],
            NumNode::Pinch(role, _)
            | NumNode::Extension(role, _)
            | NumNode::Facing(role)
            | NumNode::Roll(role)
            | NumNode::Quality(role) => one(*role),
            NumNode::Distance(a, b) | NumNode::Angle(a, b) => either(a.hands(), b.hands()),
            NumNode::Axis(p, _) => p.hands(),
            NumNode::Scale(n, _) | NumNode::Clamp(n, ..) | NumNode::Remap(n, _) => n.hands(),
            NumNode::Spring { of, .. } => of.hands(),
        }
    }
}

impl From<f32> for Num {
    fn from(value: f32) -> Self {
        Self::constant(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bool {
    Const(bool),
    /// The hand is tracked or coasting.
    Visible(Role),
}

fn either(a: [bool; 2], b: [bool; 2]) -> [bool; 2] {
    [a[0] || b[0], a[1] || b[1]]
}

fn sum<const N: usize>(costs: [u32; N]) -> u32 {
    costs.into_iter().fold(0, u32::saturating_add)
}

#[derive(Clone, Copy, Debug)]
struct Memory {
    value: P2,
    velocity: P2,
    at_us: u64,
}

/// Evaluates signals and remembers what springs and smoothing carry from frame to frame.
#[derive(Debug, Default)]
pub struct SignalState {
    memory: HashMap<u64, Memory>,
    moving: bool,
}

impl SignalState {
    /// Call once per frame, before evaluating: clears [`Self::moving`] and forgets the state of
    /// signals nobody has used for a while.
    pub fn begin_frame(&mut self, now_us: u64) {
        self.moving = false;
        self.memory
            .retain(|_, m| now_us.saturating_sub(m.at_us) <= FORGET_US);
    }

    /// Something evaluated since `begin_frame` will have another value next frame even if the
    /// hands stay still (a spring in motion, a running timer), so the display clock must go on.
    pub fn moving(&self) -> bool {
        self.moving
    }

    pub fn point(&mut self, point: &Point, world: &Snapshot, now_us: u64) -> Option<P2> {
        match point.node() {
            PointNode::Fixed(at) => Some(*at),
            PointNode::Output { name, at } => {
                let rect = world.output(name.as_deref())?.rect;
                Some([rect[0] + at[0] * rect[2], rect[1] + at[1] * rect[3]])
            }
            PointNode::Joint(role, joint) => world.hand(*role)?.joints.get(*joint).copied(),
            PointNode::Palm(role) => Some(world.hand(*role)?.palm),
            PointNode::Aim(role) => Some(world.hand(*role)?.aim),
            PointNode::Pinch(role, finger) => Some(world.hand(*role)?.pinch_point(*finger)),
            PointNode::Align(role, joint) => {
                world.hand(*role)?.align.as_ref()?.get(*joint).copied()
            }
            PointNode::Pointer => world.pointer,
            PointNode::Item(id) => world.items.get(id).map(|item| item.at),
            PointNode::Lerp(a, b, t) => {
                let (a, b) = (self.point(a, world, now_us)?, self.point(b, world, now_us)?);
                let t = self.num(t, world, now_us)?;
                Some([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
            }
            PointNode::Offset(p, [dx, dy]) => {
                let at = self.point(p, world, now_us)?;
                let by = [self.num(dx, world, now_us)?, self.num(dy, world, now_us)?];
                Some([at[0] + by[0], at[1] + by[1]])
            }
            PointNode::Smooth { key, of, tau } => {
                let Some(target) = self.point(of, world, now_us) else {
                    // A returning hand starts afresh instead of gliding in from where it left.
                    self.memory.remove(key);
                    return None;
                };
                Some(self.smooth(*key, target, *tau, now_us))
            }
        }
    }

    pub fn num(&mut self, num: &Num, world: &Snapshot, now_us: u64) -> Option<f32> {
        match num.node() {
            NumNode::Const(value) => Some(*value),
            NumNode::Pinch(role, finger) => Some(world.hand(*role)?.strength(*finger)),
            NumNode::Extension(role, finger) => {
                Some(world.hand(*role)?.extension?[*finger as usize])
            }
            NumNode::Facing(role) => world.hand(*role)?.facing,
            NumNode::Roll(role) => Some(world.hand(*role)?.roll),
            NumNode::Quality(role) => {
                Some(world.hand(*role).map_or(0.0, |hand| hand.quality.score()))
            }
            NumNode::Distance(a, b) => {
                let (a, b) = (self.point(a, world, now_us)?, self.point(b, world, now_us)?);
                Some((b[0] - a[0]).hypot(b[1] - a[1]))
            }
            NumNode::Angle(a, b) => {
                let (a, b) = (self.point(a, world, now_us)?, self.point(b, world, now_us)?);
                Some((b[1] - a[1]).atan2(b[0] - a[0]))
            }
            NumNode::Axis(p, axis) => self.point(p, world, now_us)?.get(*axis).copied(),
            NumNode::Scale(n, k) => Some(self.num(n, world, now_us)? * k),
            NumNode::Clamp(n, lo, hi) => Some(self.num(n, world, now_us)?.max(*lo).min(*hi)),
            NumNode::Remap(n, [a, b, c, d]) => {
                let value = self.num(n, world, now_us)?;
                let span = b - a;
                Some(if span.abs() < 1e-9 {
                    *c
                } else {
                    c + (value - a) / span * (d - c)
                })
            }
            NumNode::Spring {
                key,
                of,
                stiffness,
                damping,
            } => {
                let Some(target) = self.num(of, world, now_us) else {
                    self.memory.remove(key);
                    return None;
                };
                Some(self.spring(*key, [target, 0.0], *stiffness, *damping, now_us)[0])
            }
            NumNode::Timer { start_us, seconds } => {
                let elapsed = now_us.saturating_sub(*start_us) as f32 * 1e-6;
                let t = if *seconds > 0.0 {
                    (elapsed / seconds).min(1.0)
                } else {
                    1.0
                };
                self.moving |= t < 1.0;
                Some(t)
            }
            NumNode::Cell(cell) => {
                // A service writes it at any time; keep drawing while one is on screen.
                self.moving = true;
                Some(cell.get())
            }
        }
    }

    pub fn bool(&mut self, value: Bool, world: &Snapshot) -> bool {
        match value {
            Bool::Const(value) => value,
            Bool::Visible(role) => world.hand(role).is_some(),
        }
    }

    fn smooth(&mut self, key: u64, target: P2, tau: f32, now_us: u64) -> P2 {
        let memory = self.memory.entry(key).or_insert(Memory {
            value: target,
            velocity: [0.0; 2],
            at_us: now_us,
        });
        let dt = seconds_between(memory.at_us, now_us);
        if dt > 0.0 {
            let k = if tau > 1e-6 {
                1.0 - (-dt / tau).exp()
            } else {
                1.0
            };
            memory.value =
                std::array::from_fn(|i| memory.value[i] + (target[i] - memory.value[i]) * k);
            memory.at_us = now_us;
        }
        self.moving |= distance(memory.value, target) > 0.05;
        memory.value
    }

    /// Steps the spring stored under `key` towards `target` and returns its value. The scene
    /// uses it for items that follow their anchor with `{ stiffness, damping }`.
    pub fn spring(
        &mut self,
        key: u64,
        target: P2,
        stiffness: f32,
        damping: f32,
        now_us: u64,
    ) -> P2 {
        let memory = self.memory.entry(key).or_insert(Memory {
            value: target,
            velocity: [0.0; 2],
            at_us: now_us,
        });
        let dt = seconds_between(memory.at_us, now_us);
        if dt > 0.0 {
            spring_step(
                &mut memory.value,
                &mut memory.velocity,
                target,
                stiffness,
                damping,
                dt,
            );
            memory.at_us = now_us;
        }
        let speed = memory.velocity[0].hypot(memory.velocity[1]);
        let settled = speed < 0.01 && distance(memory.value, target) < 0.01;
        if settled {
            memory.value = target;
            memory.velocity = [0.0; 2];
        }
        self.moving |= !settled;
        memory.value
    }
}

fn distance(a: P2, b: P2) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn seconds_between(from_us: u64, to_us: u64) -> f32 {
    (to_us.saturating_sub(from_us) as f32 * 1e-6).min(MAX_ADVANCE_S)
}

/// Advances a damped spring by `dt` seconds. This is the exact movement, not an approximation in
/// small steps: it takes the same path at any display rate, and no stiffness makes it run away.
pub fn spring_step(
    value: &mut P2,
    velocity: &mut P2,
    target: P2,
    stiffness: f32,
    damping: f32,
    dt: f32,
) {
    let (stiffness, half) = (stiffness.clamp(0.0, 1e6), damping.clamp(0.0, 1e4) / 2.0);
    let square = stiffness - half * half;
    let rate = square.abs().sqrt();
    // How much of the way it had is left after `dt`, and how far a push carries it by then.
    let (left, push) = if rate * dt < 1e-3 {
        // Critically damped.
        let fade = (-half * dt).exp();
        (fade, fade * dt)
    } else if square > 0.0 {
        let fade = (-half * dt).exp();
        let (sin, cos) = (rate * dt).sin_cos();
        (fade * cos, fade * sin / rate)
    } else {
        let slow = (-stiffness / (half + rate) * dt).exp();
        let fast = (-(half + rate) * dt).exp();
        ((slow + fast) / 2.0, (slow - fast) / (2.0 * rate))
    };
    for i in 0..2 {
        let (away, speed) = (value[i] - target[i], velocity[i]);
        value[i] = target[i] + away * left + (speed + half * away) * push;
        velocity[i] = speed * left - (half * speed + stiffness * away) * push;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{ItemView, OutputView, test_hand};

    fn world() -> Snapshot {
        let mut world = Snapshot {
            outputs: vec![
                OutputView {
                    name: "eDP-1".into(),
                    rect: [0.0, 0.0, 1000.0, 500.0],
                    primary: false,
                },
                OutputView {
                    name: "DP-1".into(),
                    rect: [1000.0, 0.0, 2000.0, 1000.0],
                    primary: true,
                },
            ],
            ..Snapshot::default()
        };
        world.hands[1] = Some(test_hand(Role::Right, [400.0, 300.0]));
        world
    }

    fn eval(point: &Point, world: &Snapshot) -> Option<P2> {
        SignalState::default().point(point, world, 0)
    }

    #[test]
    fn landmarks_follow_the_hand_and_vanish_with_it() {
        let mut world = world();
        let palm = Point::new(PointNode::Palm(Role::Right));
        assert_eq!(eval(&palm, &world), Some([400.0, 300.0]));
        assert_eq!(eval(&Point::new(PointNode::Palm(Role::Left)), &world), None);
        world.hands[1] = None;
        assert_eq!(eval(&palm, &world), None);
        // Anything built on it vanishes too.
        assert_eq!(eval(&palm.offset([1.0.into(), 2.0.into()]), &world), None);
    }

    #[test]
    fn output_points_are_fractions_of_the_named_or_primary_output() {
        let world = world();
        let at = |name: Option<&str>| {
            eval(
                &Point::new(PointNode::Output {
                    name: name.map(Into::into),
                    at: [0.5, 1.0],
                }),
                &world,
            )
        };
        assert_eq!(at(Some("eDP-1")), Some([500.0, 500.0]));
        assert_eq!(at(None), Some([2000.0, 1000.0]));
        assert_eq!(at(Some("HDMI-1")), None);
    }

    #[test]
    fn operators_compose() {
        let mut world = world();
        world.items.insert(
            Id(1000),
            ItemView {
                at: [10.0, 20.0],
                ..ItemView::default()
            },
        );
        let item = Point::new(PointNode::Item(Id(1000)));
        let mid = Point::lerp(&item, &Point::fixed([30.0, 40.0]), 0.5.into());
        assert_eq!(eval(&mid, &world), Some([20.0, 30.0]));
        let mut state = SignalState::default();
        let span = Num::new(NumNode::Distance(
            Point::fixed([0.0, 0.0]),
            Point::fixed([3.0, 4.0]),
        ));
        assert_eq!(state.num(&span, &world, 0), Some(5.0));
        let mapped = span.remap([0.0, 10.0], [100.0, 200.0]).clamp(0.0, 120.0);
        assert_eq!(state.num(&mapped, &world, 0), Some(120.0));
        let x = Num::new(NumNode::Axis(item, 0)).scale(3.0);
        assert_eq!(state.num(&x, &world, 0), Some(30.0));
    }

    #[test]
    fn a_shared_spring_steps_once_per_frame_and_settles() {
        let world = world();
        let cell = Cell::new(0.0);
        let spring = Num::new(NumNode::Cell(cell.clone())).spring(220.0, 26.0);
        let mut state = SignalState::default();
        assert_eq!(state.num(&spring, &world, 0), Some(0.0));
        cell.set(100.0);
        let first = state.num(&spring, &world, 16_667).unwrap();
        // A second item reading the same signal in the same frame sees the same value.
        assert_eq!(state.num(&spring, &world, 16_667), Some(first));
        assert!(first > 0.0 && first < 100.0, "{first}");
        let mut value = first;
        for frame in 2..120_u64 {
            value = state.num(&spring, &world, frame * 16_667).unwrap();
        }
        assert!((value - 100.0).abs() < 0.1, "{value}");
    }

    #[test]
    fn springs_do_not_depend_on_the_frame_rate() {
        // Swinging, just not swinging, creeping, and one so stiff that small steps would fail.
        for (stiffness, damping) in [(220.0, 26.0), (100.0, 20.0), (20.0, 60.0), (90_000.0, 30.0)] {
            let run = |fps: u64| {
                let (mut value, mut velocity) = ([0.0; 2], [50.0, -300.0]);
                for _ in 0..fps / 10 {
                    let dt = 1.0 / fps as f32;
                    let to = [100.0, 0.0];
                    spring_step(&mut value, &mut velocity, to, stiffness, damping, dt);
                }
                value
            };
            for fps in [10, 30, 60, 120, 240, 1000] {
                let (one, other) = (run(fps), run(20));
                assert!(
                    distance(one, other) < 0.1,
                    "{stiffness}/{damping} at {fps}: {one:?} {other:?}"
                );
            }
        }
    }

    #[test]
    fn a_spring_moves_as_its_equation_says() {
        for (stiffness, damping) in [(220.0, 26.0), (100.0, 20.0), (20.0, 60.0)] {
            let (mut value, mut velocity) = ([30.0, 0.0], [-200.0, 0.0]);
            spring_step(&mut value, &mut velocity, [0.0; 2], stiffness, damping, 0.1);
            // The same with very small steps.
            let (mut x, mut v) = (30.0_f64, -200.0_f64);
            for _ in 0..100_000 {
                v += (-f64::from(stiffness) * x - f64::from(damping) * v) * 1e-6;
                x += v * 1e-6;
            }
            assert!((f64::from(value[0]) - x).abs() < 0.01, "{value:?} {x}");
            assert!((f64::from(velocity[0]) - v).abs() < 0.1, "{velocity:?} {v}");
        }
        // Nonsense stays finite.
        for (stiffness, damping) in [(f32::MAX, 1.0), (1.0, f32::MAX), (0.0, 0.0)] {
            let (mut value, mut velocity) = ([30.0, 0.0], [-200.0, 0.0]);
            for _ in 0..100 {
                spring_step(
                    &mut value,
                    &mut velocity,
                    [0.0; 2],
                    stiffness,
                    damping,
                    0.25,
                );
            }
            assert!(value[0].is_finite() && velocity[0].is_finite(), "{value:?}");
        }
    }

    #[test]
    fn a_signal_knows_what_it_costs() {
        let palm = Point::new(PointNode::Palm(Role::Right));
        assert_eq!(palm.cost(), 1);
        assert_eq!(palm.offset([1.0.into(), 2.0.into()]).cost(), 4);
        let apart = Num::new(NumNode::Distance(palm.clone(), palm.smooth(0.1)));
        assert_eq!(apart.spring(220.0, 26.0).scale(2.0).cost(), 6);
        // Shared parts are evaluated again and again.
        let mut point = palm;
        for _ in 0..100 {
            point = Point::lerp(&point, &point, 0.5.into());
        }
        assert_eq!(point.cost(), u32::MAX);
    }

    #[test]
    fn smoothing_restarts_when_the_hand_returns() {
        let mut world = world();
        let point = Point::new(PointNode::Palm(Role::Right)).smooth(0.1);
        let mut state = SignalState::default();
        assert_eq!(state.point(&point, &world, 0), Some([400.0, 300.0]));
        world.hands[1] = Some(test_hand(Role::Right, [500.0, 300.0]));
        let lagging = state.point(&point, &world, 33_333).unwrap();
        assert!(lagging[0] > 400.0 && lagging[0] < 500.0, "{lagging:?}");
        world.hands[1] = None;
        assert_eq!(state.point(&point, &world, 66_666), None);
        world.hands[1] = Some(test_hand(Role::Right, [900.0, 300.0]));
        assert_eq!(state.point(&point, &world, 99_999), Some([900.0, 300.0]));
    }

    #[test]
    fn moving_is_reported_only_while_something_changes_by_itself() {
        let world = world();
        let mut state = SignalState::default();
        let timer = Num::new(NumNode::Timer {
            start_us: 0,
            seconds: 1.0,
        });
        state.begin_frame(500_000);
        assert_eq!(state.num(&timer, &world, 500_000), Some(0.5));
        assert!(state.moving());
        state.begin_frame(1_500_000);
        assert_eq!(state.num(&timer, &world, 1_500_000), Some(1.0));
        assert!(!state.moving());
        state.num(&Num::constant(3.0), &world, 1_500_000);
        assert!(!state.moving());
    }

    #[test]
    fn a_point_knows_which_hands_it_needs() {
        let left = Point::new(PointNode::Joint(Role::Left, 8));
        let right = Point::new(PointNode::Palm(Role::Right));
        assert_eq!(left.hands(), [true, false]);
        assert_eq!(Point::lerp(&left, &right, 0.5.into()).hands(), [true, true]);
        assert_eq!(Point::fixed([0.0; 2]).hands(), [false, false]);
        assert_eq!(right.landmark(), Some(Role::Right));
        assert_eq!(right.smooth(0.1).landmark(), None);
    }
}

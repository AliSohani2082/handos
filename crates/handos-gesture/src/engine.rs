//! The trigger engine: what scripts listen for goes in, one [`Snapshot`] per tracking frame goes
//! in, and events come out.
//!
//! It is a pure state machine: no threads, no I/O, and all times are given to it, in monotonic
//! microseconds. Every registration is evaluated as a tree (`eval`, `primitive`, `motion`); what
//! wants to begin then competes for hands, pinches, the pointer and the keyboard (`arbitration`),
//! so that one gesture has one effect.

mod arbitration;
mod eval;
mod motion;
mod primitive;

use handos_model::{
    Finger, Id, Owner, P2, Point, Quality, Role, SignalState, Snapshot, Trigger,
    event::{Phase, TriggerEvent},
    trigger::{Listen, Resource, Scope},
};

use crate::{
    modes::{self, LiveMode},
    pinch::PinchPhase,
};
use arbitration::{Candidate, Key};
use eval::Eval;

/// A grab trigger is about to begin: is its item under this pinch, and is it the nearest one?
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    /// The registration that asks.
    pub grab: Id,
    pub item: Id,
    pub hand: Role,
    /// Where it pinches, in world pixels.
    pub point: P2,
}

/// A hold that is counting down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoldRing {
    pub id: Id,
    pub hand: Option<Role>,
    /// World pixels.
    pub point: P2,
    /// 0 when the gesture begins, 1 when the hold does.
    pub progress: f32,
}

/// One finger's pinch with the default thresholds, for drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PinchView {
    pub active: bool,
    /// It closed in this very frame.
    pub began: bool,
    /// It turned out in this very frame to be none.
    pub cancelled: bool,
    /// World pixels; the origin while the hand is not visible.
    pub point: P2,
}

/// Who holds a resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holder {
    pub owner: Owner,
    /// 5 a begun grab, 3 a standing claim, 2 a pushed mode or a waiting process, 1 the base mode.
    pub level: u8,
}

/// What a registration is doing, for `handos inspect` and the HUD.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TriggerReport {
    pub id: Id,
    pub owner: Owner,
    pub hand: Option<Role>,
    pub score: f32,
    /// `idle`, `pending` (a tap or hold waits), `active`, `blocked` or `suspended`.
    pub state: &'static str,
}

fn seconds(now: u64, since: u64) -> f32 {
    now.saturating_sub(since) as f32 / 1_000_000.0
}

fn distance(a: P2, b: P2) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn finite(point: P2) -> bool {
    point.into_iter().all(f32::is_finite)
}

/// One update as the trees see it.
struct Frame<'a> {
    world: &'a Snapshot,
    signals: &'a mut SignalState,
    pinches: &'a [[PinchView; 5]; 2],
    now: u64,
    /// Hands that vanished, or came back as another track, in this very frame.
    lost_track: [bool; 2],
    /// The tree being evaluated belongs to a grab whose hand came back in time.
    resume: bool,
    /// A pinch that turned into a fist, or a broken sensor sample: neither is letting go.
    invalid_pinch: bool,
}

impl Frame<'_> {
    fn point(&mut self, p: &Point) -> Option<P2> {
        self.signals
            .point(p, self.world, self.now)
            .filter(|p| finite(*p))
    }

    fn quality(&self, needs: [bool; 2]) -> Quality {
        let mut quality = Quality::Tracked;
        for (i, needed) in needs.into_iter().enumerate() {
            if needed {
                match self.world.hands[i].as_ref().map(|h| h.quality) {
                    None | Some(Quality::Lost) => return Quality::Lost,
                    Some(Quality::Coasting) => quality = Quality::Coasting,
                    Some(Quality::Tracked) => {}
                }
            }
        }
        quality
    }

    /// Nothing may begin, end or fire while one of the hands is being guessed.
    fn coasting(&self, needs: [bool; 2]) -> bool {
        (0..2).any(|i| {
            needs[i]
                && self.world.hands[i]
                    .as_ref()
                    .is_some_and(|h| h.quality == Quality::Coasting)
        })
    }

    fn lost(&self, needs: [bool; 2]) -> bool {
        (needs[0] && self.lost_track[0]) || (needs[1] && self.lost_track[1])
    }
}

/// Each binding has one run, or two independent runs for an unbound hand.
struct Run {
    tree: Eval,
    resources: Vec<Resource>,
    /// A gesture already being made at the next tracked frame does not count.
    fresh: bool,
    /// Ignores its trigger until that has been off once.
    blocked: bool,
    /// Track and last sighting of a wake gesture held on entering sleep.
    blocked_wake: Option<(u32, u64)>,
    active: bool,
    /// Since when a begun grab has been without its hand.
    suspended: Option<u64>,
    /// Owes a `Changed`, unless arbitration cancels it first.
    changed: bool,
}

impl Run {
    fn new(listen: &Listen, bound: Option<Role>) -> Self {
        Self {
            tree: Eval::new(&listen.trigger, bound),
            resources: listen.trigger.resources(bound),
            fresh: matches!(listen.scope, Scope::Mode(_)),
            blocked: false,
            blocked_wake: None,
            active: false,
            suspended: None,
            changed: false,
        }
    }

    fn state(&self) -> &'static str {
        if self.suspended.is_some() {
            "suspended"
        } else if self.active {
            "active"
        } else if self.blocked {
            "blocked"
        } else if self.tree.raw {
            "pending"
        } else {
            "idle"
        }
    }

    fn emit(&self, id: Id, phase: Phase, now: u64, capture: u64, out: &mut Vec<TriggerEvent>) {
        out.push(TriggerEvent {
            id,
            phase,
            hand: self.tree.hand,
            point: self.tree.point,
            origin: self.tree.origin(),
            duration: self.tree.duration(now),
            t_us: capture,
            score: self.tree.value.score,
            detail: self.tree.value.detail,
        });
    }

    /// Nothing more comes of the gesture being made now.
    fn block(&mut self, trigger: &Trigger) {
        self.blocked = self.tree.raw;
        self.tree.mute_pending(trigger);
    }

    fn finish(
        &mut self,
        id: Id,
        phase: Phase,
        now: u64,
        capture: u64,
        out: &mut Vec<TriggerEvent>,
    ) {
        self.emit(id, phase, now, capture, out);
        self.active = false;
        self.changed = false;
        self.suspended = None;
    }

    fn reset(&mut self) {
        self.tree.reset();
        self.blocked = false;
        self.blocked_wake = None;
        self.fresh = true;
        self.changed = false;
    }

    /// Keep a grab's tree and claim intact through a short absence, including a track swap.
    fn suspend(&mut self, scope: &Scope, frame: &mut Frame<'_>) -> Option<Phase> {
        let Scope::Grab { grace, .. } = scope else {
            return None;
        };
        let quality = frame.quality(self.tree.needs);
        if quality == Quality::Lost || frame.lost(self.tree.needs) {
            self.suspended.get_or_insert(frame.now);
        }
        let start = self.suspended?;
        if !grace.is_finite()
            || seconds(frame.now, start) > *grace
            || (quality != Quality::Tracked && seconds(frame.now, start) >= *grace)
        {
            return Some(Phase::Cancelled);
        }
        if quality == Quality::Tracked {
            frame.resume = true;
            self.suspended = None;
        }
        None
    }

    /// An ending is delivered immediately. Starts and changes must wait for arbitration.
    fn update(
        &mut self,
        listen: &Listen,
        frame: &mut Frame<'_>,
        gate: &mut dyn FnMut(&Ask) -> bool,
        out: &mut Vec<TriggerEvent>,
    ) -> bool {
        self.changed = false;
        frame.resume = false;
        let now = frame.now;
        let capture = frame.world.t_us;
        let mut cancelled = false;
        if self.active {
            if self.suspend(&listen.scope, frame).is_some() {
                self.finish(listen.id, Phase::Cancelled, now, capture, out);
                self.reset();
                return false;
            }
            if self.suspended.is_some() {
                return false;
            }
            // A hand that only had to be present ends the trigger through its score instead.
            if !frame.resume && frame.lost(self.tree.strict) {
                self.finish(listen.id, Phase::Cancelled, now, capture, out);
                cancelled = true;
            }
        }
        // At idle a single missed picture can outlast coasting. Absence alone does
        // not release a held wake gesture while the same hand can still return.
        if let Some((track, seen)) = self.blocked_wake
            && self.blocked
        {
            let hand = self
                .tree
                .hand
                .and_then(|role| frame.world.hand(role))
                .filter(|hand| hand.quality != Quality::Lost);
            if hand.is_none() && capture.saturating_sub(seen) < handos_hands::identity::GRACE_US {
                return false;
            }
            if hand.is_none_or(|hand| hand.track_id != track) {
                self.tree.reset();
                self.blocked = false;
                self.blocked_wake = None;
            }
        }
        let was_raw = self.tree.raw;
        frame.invalid_pinch = false;
        let value = self.tree.step(&listen.trigger, frame, true);
        if frame.invalid_pinch {
            if self.active {
                self.finish(listen.id, Phase::Cancelled, now, capture, out);
            }
            self.reset();
            return false;
        }
        if frame.coasting(self.tree.needs) {
            self.fresh |= cancelled;
            return false;
        }
        if cancelled {
            // `any` can still be on with the other hand: not a new gesture.
            self.blocked = self.tree.raw;
        }
        if self.fresh {
            self.fresh = false;
            // That nobody is there is no gesture somebody could still be making.
            self.blocked = value.engaged && !value.pulse && !self.tree.negates;
        }
        if self.blocked {
            self.tree.forget_tap();
            self.blocked = self.tree.raw || (!was_raw && value.engaged && !value.pulse);
            if matches!(&listen.scope, Scope::Mode(mode) if mode == "sleep") {
                self.blocked_wake = self
                    .tree
                    .hand
                    .and_then(|role| frame.world.hand(role))
                    .filter(|_| self.blocked)
                    .map(|hand| (hand.track_id, capture));
            }
            return false;
        }
        if self.active {
            if value.sustained() {
                self.changed = true;
            } else {
                self.finish(listen.id, Phase::Ended, now, capture, out);
            }
            return false;
        }
        if !value.on {
            return false;
        }
        if let Scope::Grab { item, .. } = listen.scope
            && !self.tree.hand.is_some_and(|hand| {
                gate(&Ask {
                    grab: listen.id,
                    item,
                    hand,
                    point: self.tree.point,
                })
            })
        {
            self.block(&listen.trigger);
            return false;
        }
        true
    }
}

/// A registration.
struct Binding {
    listen: Listen,
    runs: Vec<Run>,
    /// Its level without standing claims; 0 while its mode is not live.
    mode_level: u8,
    primitives: usize,
    /// When either hand last ended it, for the cooldown.
    last_end: Option<u64>,
}

impl Binding {
    fn level(scope: &Scope, live: &[LiveMode]) -> u8 {
        match scope {
            Scope::Mode(name) => modes::level(name, live),
            Scope::Wait => 2,
            Scope::Grab { .. } => 4,
        }
    }

    fn cancel(&mut self, slot: usize, now: u64, capture: u64, out: &mut Vec<TriggerEvent>) {
        let run = &mut self.runs[slot];
        if run.active {
            run.finish(self.listen.id, Phase::Cancelled, now, capture, out);
            self.last_end = Some(now);
        }
        run.block(&self.listen.trigger);
    }

    fn reset(&mut self, now: u64, out: &mut Vec<TriggerEvent>) {
        for slot in 0..self.runs.len() {
            self.cancel(slot, now, now, out);
            self.runs[slot].reset();
        }
    }
}

/// Evaluates every registration and decides who gets what. See the module's documentation.
#[derive(Default)]
pub struct Engine {
    /// In order of registration.
    bindings: Vec<Binding>,
    modes: Vec<LiveMode>,
    /// Claims taken with `p:claim`, earliest first.
    standing: Vec<(Owner, Resource)>,
    tracks: [Option<u32>; 2],
    phases: [[PinchPhase; 5]; 2],
    pinches: [[PinchView; 5]; 2],
    signals: SignalState,
    now: u64,
    // Frame scratch. Keys are indices into bindings and are never reused across updates.
    candidates: Vec<Candidate>,
    held: Vec<Key>,
}

impl Engine {
    /// Registers a trigger, replacing any with the same id.
    pub fn listen(&mut self, listen: Listen) {
        self.unlisten(listen.id);
        let runs = if listen.trigger.any_hand() {
            vec![
                Run::new(&listen, Some(Role::Left)),
                Run::new(&listen, Some(Role::Right)),
            ]
        } else {
            vec![Run::new(&listen, None)]
        };
        self.bindings.push(Binding {
            mode_level: Binding::level(&listen.scope, &self.modes),
            primitives: listen.trigger.primitives(),
            listen,
            runs,
            last_end: None,
        });
    }

    /// Forgets a registration and its claims. No event: whoever dropped it knows.
    pub fn unlisten(&mut self, id: Id) {
        self.bindings.retain(|b| b.listen.id != id);
    }

    /// Forgets everything, for a new generation of scripts.
    pub fn clear(&mut self) {
        self.bindings.clear();
        self.standing.clear();
    }

    /// The same for everything `owner` registered, and drops its standing claims.
    pub fn release(&mut self, owner: Owner) {
        self.bindings.retain(|b| b.listen.owner != owner);
        self.standing.retain(|&(o, _)| o != owner);
    }

    /// Hands a registration to another owner: a plucked item outlives its process.
    pub fn own(&mut self, id: Id, owner: Owner) {
        if let Some(b) = self.bindings.iter_mut().find(|b| b.listen.id == id) {
            b.listen.owner = owner;
        }
    }

    /// Which modes are live now, topmost first. What was begun in a mode that is no longer live is
    /// cancelled; what comes alive needs a fresh gesture.
    pub fn set_modes(&mut self, live: &[LiveMode], now_us: u64, out: &mut Vec<TriggerEvent>) {
        self.modes.clear();
        self.modes.extend_from_slice(live);
        for b in &mut self.bindings {
            let level = Binding::level(&b.listen.scope, live);
            if level == 0 && b.mode_level != 0 {
                b.reset(now_us, out);
            }
            b.mode_level = level;
        }
    }

    /// Sleep, pause, output lost: every begun trigger is cancelled, grabs included, and
    /// everything needs a fresh gesture. Standing claims stay with their owners.
    pub fn cancel_all(&mut self, now_us: u64, out: &mut Vec<TriggerEvent>) {
        for b in &mut self.bindings {
            b.reset(now_us, out);
        }
        // The hands' own phases go on, so that a pinch still closed is known not to be a new one.
        self.pinches = Default::default();
        self.signals = SignalState::default();
    }

    /// The pinches as the engine saw them in the last update: `[hand][finger]`, thumb first (its
    /// own is never on).
    pub fn pinches(&self) -> &[[PinchView; 5]; 2] {
        &self.pinches
    }

    /// Holds that are counting down with `ring` set: where to draw the ring and how full it is.
    pub fn holds(&self) -> impl Iterator<Item = HoldRing> {
        self.bindings.iter().flat_map(move |b| {
            b.runs.iter().filter_map(move |run| {
                let hold = b.listen.trigger.hold?;
                (hold.ring && run.tree.raw && !run.blocked && !run.active && hold.seconds > 0.0)
                    .then(|| HoldRing {
                        id: b.listen.id,
                        hand: run.tree.hand,
                        point: run.tree.point,
                        progress: (run.tree.duration(self.now) / hold.seconds).clamp(0.0, 1.0),
                    })
            })
        })
    }

    pub fn trigger(&self, id: Id) -> Option<&Trigger> {
        let binding = self.bindings.iter().find(|b| b.listen.id == id);
        binding.map(|b| &b.listen.trigger)
    }

    /// Whether a glance at the hands now and then is enough for everything in modes that are live: it
    /// all waits for something to be held, and nobody seems to begin.
    pub fn patient(&self) -> bool {
        let begins = |run: &Run| run.tree.value.engaged && !run.blocked && !run.active;
        self.bindings
            .iter()
            .filter(|b| b.mode_level > 0 && !matches!(b.listen.scope, Scope::Grab { .. }))
            .all(|b| b.listen.trigger.patient() && !b.runs.iter().any(begins))
    }

    /// Whether anything that is live right now needs `resource`.
    pub fn listens_to(&self, resource: Resource) -> bool {
        self.bindings
            .iter()
            .any(|b| b.mode_level > 0 && b.runs.iter().any(|run| run.resources.contains(&resource)))
    }

    /// One line per registration. With `hand = any` it shows the busier hand, or the one that
    /// scores better.
    pub fn report(&self) -> Vec<TriggerReport> {
        self.bindings
            .iter()
            .filter_map(|b| {
                let run = b.runs.iter().max_by(|a, b| {
                    let rank = |r: &Run| (r.active, r.tree.raw && !r.blocked, r.blocked);
                    rank(a)
                        .cmp(&rank(b))
                        .then(a.tree.value.score.total_cmp(&b.tree.value.score))
                })?;
                Some(TriggerReport {
                    id: b.listen.id,
                    owner: b.listen.owner,
                    hand: run.tree.hand,
                    score: run.tree.value.score,
                    state: run.state(),
                })
            })
            .collect()
    }

    /// Updates the shared pinch phases and says which hands were lost in this frame.
    fn track(&mut self, world: &Snapshot, now: u64) -> [bool; 2] {
        std::array::from_fn(|i| {
            let hand = world.hands[i]
                .as_ref()
                .filter(|h| h.quality != Quality::Lost);
            let id = hand.map(|h| h.track_id);
            let lost = self.tracks[i].is_some() && self.tracks[i] != id;
            if lost {
                self.phases[i] = Default::default();
            }
            self.tracks[i] = id;
            for finger in Finger::ALL {
                let j = finger as usize;
                let phase = &mut self.phases[i][j];
                let quality = hand.map_or(Quality::Lost, |h| h.quality);
                let folded = hand.is_some_and(|h| h.folded[j]);
                let strength = hand.map(|h| h.pinch[j]);
                let event = phase.update(strength, folded, quality, now, primitive::PINCH);
                let view = &mut self.pinches[i][j];
                view.active = phase.is_active();
                view.began = event == Some(crate::phase::Phase::Began);
                view.cancelled = event == Some(crate::phase::Phase::Cancelled);
                if quality != Quality::Coasting {
                    view.point = hand
                        .map(|h| h.pinch_point(finger))
                        .filter(|p| finite(*p))
                        .unwrap_or_default();
                }
            }
            lost
        })
    }

    /// Evaluates one tracking frame and appends its events to `out`: endings and cancellations
    /// before what they make room for, then `Changed`. `gate` answers for the scene whether a grab
    /// may begin.
    pub fn update(
        &mut self,
        world: &Snapshot,
        now_us: u64,
        gate: &mut dyn FnMut(&Ask) -> bool,
        out: &mut Vec<TriggerEvent>,
    ) {
        self.now = now_us;
        self.signals.begin_frame(now_us);
        self.candidates.clear();
        self.held.clear();
        let mut frame = Frame {
            lost_track: self.track(world, now_us),
            world,
            now: now_us,
            signals: &mut self.signals,
            pinches: &self.pinches,
            resume: false,
            invalid_pinch: false,
        };
        for (i, b) in self.bindings.iter_mut().enumerate() {
            if b.mode_level == 0 {
                continue;
            }
            for j in 0..b.runs.len() {
                let key = Key(i, j);
                let active = b.runs[j].active;
                if b.runs[j].update(&b.listen, &mut frame, gate, out) {
                    self.candidates.push(Candidate::new(key, b, &self.standing));
                }
                if b.runs[j].active {
                    if !b.runs[j].resources.is_empty()
                        || matches!(b.listen.scope, Scope::Grab { .. })
                    {
                        self.held.push(key);
                    }
                } else if active {
                    b.last_end = Some(now_us);
                }
            }
        }
        self.arbitrate(world.t_us, out);
    }
}

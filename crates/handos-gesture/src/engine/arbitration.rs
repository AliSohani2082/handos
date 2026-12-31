//! All-or-nothing claims. Only new edges compete. Retained claims include suspended grabs.

use std::cmp::Reverse;

use super::{Binding, Engine, Holder, Run, eval::is_tap, seconds};
use handos_model::{
    Finger, Owner, Role,
    event::{Phase, TriggerEvent},
    trigger::{Resource, Scope},
};

type Standing = [(Owner, Resource)];

/// Of two standing claims on one resource the earlier one counts.
fn standing_owner(claims: &Standing, resource: Resource) -> Option<Owner> {
    claims
        .iter()
        .find(|(_, r)| r.conflicts(resource))
        .map(|&(owner, _)| owner)
}

fn conflicts(a: &Run, b: &Run) -> bool {
    a.resources
        .iter()
        .any(|r| b.resources.iter().any(|s| r.conflicts(*s)))
}

/// Somebody else has a standing claim on something `run` needs. A hand claimed as a whole is off
/// limits for everything that looks at it, also for a pose, which claims nothing itself: the fist
/// that ends a recording must not put handOs to sleep.
fn reserved(claims: &Standing, owner: Owner, run: &Run) -> bool {
    let watched = [Role::Left, Role::Right]
        .into_iter()
        .zip(run.tree.needs)
        .filter_map(|(role, needed)| needed.then_some(Resource::Hand(role)))
        .filter(|&hand| !run.resources.iter().any(|r| r.conflicts(hand)));
    for hand in watched {
        let whole = claims.iter().find(|&&(_, r)| r == hand);
        if whole.is_some_and(|&(o, _)| o != owner) {
            return true;
        }
    }
    let taken = |r| standing_owner(claims, r).is_some_and(|o| o != owner);
    run.resources.iter().any(|&r| match r {
        // Different owners can hold independent fingers of this hand.
        Resource::Hand(role) => Finger::ALL
            .into_iter()
            .any(|f| taken(Resource::Pinch(role, f))),
        _ => taken(r),
    })
}

impl Binding {
    fn rank(&self, key: Key, standing: &Standing) -> Rank {
        let run = &self.runs[key.1];
        let level = if matches!(self.listen.scope, Scope::Grab { .. }) {
            if run.active { 5 } else { 4 }
        } else if !run.resources.is_empty()
            && run.resources.iter().all(|&r| {
                standing_owner(standing, r) == Some(self.listen.owner)
                    && standing.iter().any(|&(o, held)| {
                        o == self.listen.owner
                            && (r == held || matches!(held, Resource::Hand(_)) && r.conflicts(held))
                    })
            })
        {
            3
        } else {
            self.mode_level
        };
        (
            level,
            self.listen.trigger.priority,
            self.primitives,
            Reverse(key),
        )
    }
}

/// A run: the index of its binding, and of the run in it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Key(pub usize, pub usize);

/// Level, priority, primitives, then the earlier registration.
type Rank = (u8, i32, usize, Reverse<Key>);

/// A run that wants to begin or fire in this frame.
#[derive(Clone, Copy)]
pub(super) struct Candidate {
    key: Key,
    rank: Rank,
}

impl Candidate {
    pub fn new(key: Key, binding: &Binding, claims: &Standing) -> Self {
        Self {
            key,
            rank: binding.rank(key, claims),
        }
    }
}

impl Engine {
    /// `p:claim`: `owner` holds `resources` until [`Engine::release`], whether or not one of its
    /// triggers uses them. Whoever ranks below is cancelled now; a begun grab keeps what it has.
    pub fn claim(
        &mut self,
        owner: Owner,
        resources: &[Resource],
        now_us: u64,
        out: &mut Vec<TriggerEvent>,
    ) {
        for &resource in resources {
            if !self.standing.contains(&(owner, resource)) {
                self.standing.push((owner, resource));
            }
        }
        for b in &mut self.bindings {
            if matches!(b.listen.scope, Scope::Grab { .. }) {
                continue;
            }
            for j in 0..b.runs.len() {
                if reserved(&self.standing, b.listen.owner, &b.runs[j]) {
                    b.cancel(j, now_us, now_us, out);
                }
            }
        }
    }

    /// Who holds `resource`, ignoring what `except` holds; the highest level if several do.
    pub fn holder(&self, resource: Resource, except: Option<Owner>) -> Option<Holder> {
        let mut holder = self
            .standing
            .iter()
            .find(|(owner, r)| Some(*owner) != except && r.conflicts(resource))
            .map(|&(owner, _)| Holder { owner, level: 3 });
        for (i, b) in self.bindings.iter().enumerate() {
            if Some(b.listen.owner) == except {
                continue;
            }
            for (j, run) in b.runs.iter().enumerate() {
                if run.active && run.resources.iter().any(|r| r.conflicts(resource)) {
                    let level = b.rank(Key(i, j), &self.standing).0;
                    if holder.is_none_or(|h| level > h.level) {
                        holder = Some(Holder {
                            owner: b.listen.owner,
                            level,
                        });
                    }
                }
            }
        }
        holder
    }

    fn run(&self, key: Key) -> &Run {
        &self.bindings[key.0].runs[key.1]
    }

    fn rank(&self, key: Key) -> Rank {
        self.bindings[key.0].rank(key, &self.standing)
    }

    fn family(&self, a: Key, b: Key) -> bool {
        let x = &self.bindings[a.0].listen;
        let y = &self.bindings[b.0].listen;
        x.owner == y.owner
            && x.trigger.family == y.trigger.family
            && self.rank(a).0 == self.rank(b).0
    }

    fn competes(&self, a: Key, b: Key) -> bool {
        conflicts(self.run(a), self.run(b)) && !self.family(a, b)
    }

    fn allowed(&self, candidate: Candidate) -> bool {
        let Candidate { key, rank } = candidate;
        let b = &self.bindings[key.0];
        let run = self.run(key);
        if b.last_end
            .zip(b.listen.trigger.cooldown)
            .is_some_and(|(t, limit)| seconds(self.now, t) < limit)
        {
            return false;
        }
        if rank.0 < 4 && reserved(&self.standing, b.listen.owner, run) {
            return false;
        }
        // The scene answers every gate before it sees any Began events. Reserve the item
        // and the carrying hand here too, even when a script overrides the pinch claims.
        if let Scope::Grab { item, .. } = b.listen.scope
            && self.held.iter().any(|&other| {
                matches!(self.bindings[other.0].listen.scope, Scope::Grab { item: held, .. }
                    if held == item || self.run(other).tree.hand == run.tree.hand)
            })
        {
            return false;
        }
        if run.resources.is_empty() {
            return true;
        }
        !self
            .held
            .iter()
            .any(|&other| self.competes(key, other) && self.rank(other) >= rank)
    }

    /// Cancels everyone who holds what `key` needs, and takes it.
    fn acquire(&mut self, key: Key, capture: u64, out: &mut Vec<TriggerEvent>) {
        if self.run(key).resources.is_empty() {
            if matches!(self.bindings[key.0].listen.scope, Scope::Grab { .. }) {
                self.held.push(key);
            }
            return;
        }
        let mut n = 0;
        while n < self.held.len() {
            let other = self.held[n];
            if self.competes(key, other) {
                self.bindings[other.0].cancel(other.1, self.now, capture, out);
                self.held.swap_remove(n);
            } else {
                n += 1;
            }
        }
        // Keep even instantaneous claims in this list until every candidate has competed.
        self.held.push(key);
    }

    fn begin(&mut self, key: Key, capture: u64, out: &mut Vec<TriggerEvent>) {
        let b = &mut self.bindings[key.0];
        let run = &mut b.runs[key.1];
        let phase = if run.tree.value.pulse {
            Phase::Fired
        } else {
            Phase::Began
        };
        run.emit(b.listen.id, phase, self.now, capture, out);
        if run.tree.value.late && phase == Phase::Began {
            run.emit(b.listen.id, Phase::Ended, self.now, capture, out);
        }
        run.active = run.tree.value.sustained();
        if !run.active {
            b.last_end = Some(self.now);
        }
    }

    /// Once a hold begins, the taps of its family are over until the next pinch.
    fn suppress_taps(&mut self, key: Key) {
        let hand = self.run(key).tree.hand;
        for i in 0..self.bindings.len() {
            if !is_tap(&self.bindings[i].listen.trigger) {
                continue;
            }
            for j in 0..self.bindings[i].runs.len() {
                let other = Key(i, j);
                if other != key && self.run(other).tree.hand == hand && self.family(key, other) {
                    let b = &mut self.bindings[i];
                    b.runs[j].block(&b.listen.trigger);
                    b.runs[j].tree.value.on = false;
                }
            }
        }
    }

    /// A pending tap or hold must not outlive a competing claim, even a one-frame one.
    fn block_pending(&mut self) {
        for i in 0..self.bindings.len() {
            for j in 0..self.bindings[i].runs.len() {
                let key = Key(i, j);
                let run = self.run(key);
                if run.active || run.blocked || !run.tree.pending(&self.bindings[i].listen.trigger)
                {
                    continue;
                }
                let refused = (self.rank(key).0 < 4
                    && reserved(&self.standing, self.bindings[i].listen.owner, run))
                    || self.held.iter().any(|&other| self.competes(key, other));
                if refused {
                    let b = &mut self.bindings[i];
                    b.runs[j].block(&b.listen.trigger);
                }
            }
        }
    }

    pub(super) fn arbitrate(&mut self, capture: u64, out: &mut Vec<TriggerEvent>) {
        self.candidates.sort_unstable_by_key(|c| Reverse(c.rank));
        for n in 0..self.candidates.len() {
            let candidate = self.candidates[n];
            let key = candidate.key;
            let trigger = &self.bindings[key.0].listen.trigger;
            // A late drag can win on the very frame a longer tap would fire.
            let late_hold = is_tap(trigger)
                && self.candidates[n + 1..].iter().any(|c| {
                    self.run(c.key).tree.value.late
                        && self.run(c.key).tree.hand == self.run(key).tree.hand
                        && self.family(key, c.key)
                        && self.allowed(*c)
                });
            if !self.run(key).tree.value.on || late_hold || !self.allowed(candidate) {
                let b = &mut self.bindings[key.0];
                b.runs[key.1].block(&b.listen.trigger);
                continue;
            }
            let hold = trigger.hold.is_some();
            self.acquire(key, capture, out);
            if hold {
                self.suppress_taps(key);
            }
            self.begin(key, capture, out);
        }
        self.block_pending();
        for b in &self.bindings {
            for run in &b.runs {
                if run.changed {
                    run.emit(b.listen.id, Phase::Changed, self.now, capture, out);
                }
            }
        }
    }
}

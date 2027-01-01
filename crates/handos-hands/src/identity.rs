use std::collections::{HashMap, HashSet};

use handos_proto::{Hand, Handedness};

use crate::{Landmarks, quality::MIN_PRESENCE};

pub type Role = Handedness;
const GRACE_US: u64 = 500_000;
const MIN_SCORE: f32 = 0.8;
const CONFIRM_FRAMES: u8 = 3;
/// How long the tracker has to contradict a role before the hand changes it. After hands have crossed,
/// each may go on with the track of the other one.
const DOUBT_US: u64 = 500_000;
/// Hands that cover less of each other than this are still told apart: held up close to the
/// camera, two open hands touch with their thumbs.
const OVERLAP: f32 = 0.4;

pub const fn index(role: Role) -> usize {
    match role {
        Role::Left => 0,
        Role::Right => 1,
    }
}

#[derive(Default)]
struct Track {
    last_seen: u64,
    candidate: Option<(Role, u8)>,
    /// Since when the tracker has taken it for the other hand.
    doubt: Option<u64>,
}

#[derive(Default)]
pub struct Identity {
    tracks: HashMap<u32, Track>,
    owners: [Option<u32>; 2],
}

impl Identity {
    pub fn update(&mut self, hands: &[Hand], now_us: u64) -> [Option<u32>; 2] {
        self.tracks
            .retain(|_, track| now_us.saturating_sub(track.last_seen) < GRACE_US);
        for owner in &mut self.owners {
            if owner.is_some_and(|id| !self.tracks.contains_key(&id)) {
                *owner = None;
            }
        }

        let visible: Vec<_> = hands
            .iter()
            .filter(|hand| hand.presence >= MIN_PRESENCE)
            .collect();
        let overlap = visible.iter().enumerate().any(|(i, a)| {
            visible[i + 1..]
                .iter()
                .any(|b| a.track_id != b.track_id && overlaps(&a.landmarks, &b.landmarks))
        });
        let visible_ids: HashSet<u32> = visible.iter().map(|hand| hand.track_id).collect();
        let mut seen = HashSet::with_capacity(visible.len());
        for hand in visible {
            if !seen.insert(hand.track_id) {
                continue;
            }
            let track = self.tracks.entry(hand.track_id).or_default();
            track.last_seen = now_us;
            let unsure = overlap || hand.handedness_score < MIN_SCORE;
            let role = self.owners.iter().position(|&o| o == Some(hand.track_id));
            if let Some(role) = role {
                track.doubt = (!unsure && role != index(hand.handedness))
                    .then(|| track.doubt.unwrap_or(now_us));
                continue;
            }
            if unsure {
                track.candidate = None;
                continue;
            }
            let n = match track.candidate {
                Some((role, n)) if role == hand.handedness => (n + 1).min(CONFIRM_FRAMES),
                _ => 1,
            };
            track.candidate = Some((hand.handedness, n));
            if n == CONFIRM_FRAMES {
                let preferred = index(hand.handedness);
                // Take the other role only when the preferred owner is actually in view. An
                // owner kept alive by the grace period is most likely this same hand under an
                // old track id, so wait for its role to expire instead.
                let free = match self.owners[preferred] {
                    None => Some(preferred),
                    Some(owner) if visible_ids.contains(&owner) => Some(1 - preferred),
                    Some(_) => None,
                };
                if let Some(free) = free.filter(|&free| self.owners[free].is_none()) {
                    self.owners[free] = Some(hand.track_id);
                }
            }
        }
        for (id, track) in &mut self.tracks {
            if !seen.contains(id) {
                track.candidate = None;
                track.doubt = None;
            }
        }
        self.correct(now_us);
        self.owners
    }

    /// Gives a hand the other role if the tracker says so for long enough, and nobody disagrees who has
    /// that role now.
    fn correct(&mut self, now_us: u64) {
        let wrong = self.owners.map(|owner| {
            let since = owner.and_then(|id| self.tracks.get(&id)?.doubt);
            since.is_some_and(|since| now_us.saturating_sub(since) >= DOUBT_US)
        });
        let agrees = |role: usize| wrong[role] || self.owners[role].is_none();
        if wrong != [false; 2] && agrees(0) && agrees(1) {
            self.owners.swap(0, 1);
            for track in self.tracks.values_mut() {
                track.doubt = None;
            }
        }
    }
}

fn bounds(points: &Landmarks) -> ([f32; 2], [f32; 2]) {
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for point in points {
        for axis in 0..2 {
            min[axis] = min[axis].min(point[axis]);
            max[axis] = max[axis].max(point[axis]);
        }
    }
    (min, max)
}

/// Whether the boxes around two hands share `OVERLAP` of the smaller one.
fn overlaps(a: &Landmarks, b: &Landmarks) -> bool {
    let [a, b] = [bounds(a), bounds(b)];
    let shared = (
        [0, 1].map(|axis| a.0[axis].max(b.0[axis])),
        [0, 1].map(|axis| a.1[axis].min(b.1[axis])),
    );
    let area = |(min, max): ([f32; 2], [f32; 2])| (max[0] - min[0]) * (max[1] - min[1]);
    (0..2).all(|axis| shared.0[axis] <= shared.1[axis])
        && area(shared) >= OVERLAP * area(a).min(area(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hand(id: u32, x: f32) -> Hand {
        Hand {
            track_id: id,
            handedness: Role::Right,
            handedness_score: 0.9,
            presence: 1.0,
            landmarks: [[x, 0.0, 0.0]; 21],
            world: None,
        }
    }

    #[test]
    fn overlap_and_flicker_leave_roles_stable() {
        let mut identity = Identity::default();
        for now in 0..3 {
            assert_eq!(
                identity.update(&[hand(1, 0.0), hand(2, 0.0)], now),
                [None; 2]
            );
        }
        let both = [hand(1, 0.0), hand(2, 1.0)];
        for now in 3..5 {
            assert_eq!(identity.update(&both, now), [None; 2]);
        }
        assert_eq!(identity.update(&both, 5), [Some(2), Some(1)]);
        let mut swapped = both;
        swapped[0].handedness = Role::Left;
        assert_eq!(identity.update(&swapped, 6), [Some(2), Some(1)]);
        assert_eq!(identity.update(&[], 500_005), [Some(2), Some(1)]);
        assert_eq!(identity.update(&[], 500_006), [None; 2]);
    }

    /// `hands` say their track and the side that the tracker sees, for a while at 30 pictures a second.
    fn watch(
        identity: &mut Identity,
        now: &mut u64,
        seconds: f32,
        hands: &[(u32, Role)],
    ) -> [Option<u32>; 2] {
        let hands: Vec<_> = hands
            .iter()
            .map(|&(id, handedness)| Hand {
                handedness,
                ..hand(id, id as f32)
            })
            .collect();
        (0..(seconds * 30.0) as u32).fold([None; 2], |_, _| {
            *now += 33_333;
            identity.update(&hands, *now)
        })
    }

    #[test]
    fn hands_that_left_a_crossing_with_the_wrong_track_get_their_sides_back() {
        use Handedness::{Left, Right};
        let (mut identity, mut now) = (Identity::default(), 0);
        let mut watch = |seconds, hands: &[_]| watch(&mut identity, &mut now, seconds, hands);
        let (before, after) = ([(1, Left), (2, Right)], [(1, Right), (2, Left)]);
        assert_eq!(watch(0.2, &before), [Some(1), Some(2)]);
        assert_eq!(watch(0.4, &after), [Some(1), Some(2)]);
        // One picture that agrees, and the doubt begins anew.
        watch(0.04, &before);
        assert_eq!(watch(0.4, &after), [Some(1), Some(2)]);
        assert_eq!(watch(0.2, &after), [Some(2), Some(1)]);
        assert_eq!(watch(2.0, &after), [Some(2), Some(1)]);
    }

    #[test]
    fn a_side_that_another_hand_has_by_right_stays_there() {
        use Handedness::{Left, Right};
        let (mut identity, mut now) = (Identity::default(), 0);
        let mut watch = |seconds, hands: &[_]| watch(&mut identity, &mut now, seconds, hands);
        watch(0.2, &[(1, Left), (2, Right)]);
        assert_eq!(watch(3.0, &[(1, Right), (2, Right)]), [Some(1), Some(2)]);
        // As soon as that one is gone for good, there is nobody left to disagree.
        assert_eq!(watch(0.4, &[(1, Right)]), [Some(1), Some(2)]);
        assert_eq!(watch(0.2, &[(1, Right)]), [None, Some(1)]);
    }

    #[test]
    fn hands_may_touch_but_not_cover_each_other() {
        use crate::synth::SynthHand;
        let pair = |x: f32, size: f32| {
            [Role::Left, Role::Right].map(|role| {
                let side = if role == Role::Left { -x } else { x };
                let hand = SynthHand {
                    size,
                    ..SynthHand::open(role, [0.5 + side, 0.5])
                };
                hand.packet(role as u32 + 1, 4.0 / 3.0)
            })
        };
        let roles = |hands: [Hand; 2]| {
            let mut identity = Identity::default();
            (0..3).fold([None; 2], |_, now| identity.update(&hands, now))
        };
        let touching = pair(0.19, 0.2);
        let [(_, left), (right, _)] = [
            bounds(&touching[1].landmarks),
            bounds(&touching[0].landmarks),
        ];
        assert!(left[0] > right[0], "the thumbs do not touch");
        assert_eq!(roles(touching), [Some(1), Some(2)]);
        assert_eq!(roles(pair(0.05, 0.2)), [None; 2]);
    }

    #[test]
    fn a_replacement_track_waits_for_its_own_role_during_grace() {
        let mut identity = Identity::default();
        for now in 0..3 {
            identity.update(&[hand(1, 0.0)], now);
        }
        assert_eq!(identity.update(&[hand(1, 0.0)], 3), [None, Some(1)]);
        // The tracker re-ids the same right hand; the old id still holds Right for 500 ms.
        for now in 4..10 {
            assert_eq!(identity.update(&[hand(2, 0.5)], now), [None, Some(1)]);
        }
        assert_eq!(identity.update(&[hand(2, 0.5)], 500_003), [None, Some(2)]);
    }
}

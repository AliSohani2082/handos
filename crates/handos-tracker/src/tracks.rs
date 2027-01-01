//! Numbers that tell which hand of a picture is which one of the pictures before.

use crate::hands::{HANDS, Hand, PALM};

/// A hand that was lost for no longer than this keeps its number, in microseconds.
const KEPT_US: u64 = 500_000;
/// It has to appear again this near, in parts of the picture.
const NEAR: f32 = 0.25;

#[derive(Clone, Copy, Debug)]
struct Track {
    number: u32,
    centre: [f32; 2],
    seen_us: u64,
}

#[derive(Debug, Default)]
pub struct Tracks {
    /// The hands of the last picture, in its order.
    here: Vec<Track>,
    lost: Vec<Track>,
    last: u32,
}

impl Tracks {
    /// Whoever comes next may be someone else.
    pub fn forget(&mut self) {
        self.here.clear();
        self.lost.clear();
    }

    /// The number of each hand in the picture that was taken at `taken_us`.
    pub fn number(&mut self, hands: &[Hand], taken_us: u64) -> Vec<u32> {
        let before = std::mem::take(&mut self.here);
        let gone = (0..before.len()).filter(|i| hands.iter().all(|hand| hand.before != Some(*i)));
        self.lost.extend(gone.map(|i| before[i]));
        self.lost
            .retain(|track| taken_us.saturating_sub(track.seen_us) <= KEPT_US);

        let centres: Vec<[f32; 2]> = hands.iter().map(centre).collect();
        let new: Vec<[f32; 2]> = hands
            .iter()
            .zip(&centres)
            .filter(|(hand, _)| hand.before.is_none())
            .map(|(_, c)| *c)
            .collect();
        let mut found = pair(&new, &self.lost).numbers.into_iter();
        for (hand, centre) in hands.iter().zip(centres) {
            let known = match hand.before {
                Some(i) => before.get(i).map(|track| track.number),
                None => found.next().flatten(),
            };
            let number = known.unwrap_or_else(|| {
                self.last += 1;
                self.last
            });
            self.here.push(Track {
                number,
                centre,
                seen_us: taken_us,
            });
        }
        self.lost
            .retain(|track| self.here.iter().all(|other| other.number != track.number));
        self.here.iter().map(|track| track.number).collect()
    }
}

/// Which of the lost hands the new ones are.
#[derive(Debug, Default)]
struct Pairs {
    numbers: Vec<Option<u32>>,
    strangers: usize,
    way: f32,
}

/// As many hands as possible are known ones, and then they moved as little as possible. To take the nearest
/// for each in turn would let one hand take the number of the other when both move the same way.
fn pair(hands: &[[f32; 2]], lost: &[Track]) -> Pairs {
    debug_assert!(hands.len() <= HANDS, "this tries all that is possible");
    let Some((first, others)) = hands.split_first() else {
        return Pairs::default();
    };
    let with = |known: Option<(&Track, f32)>| {
        let number = known.map(|(track, _)| track.number);
        let left: Vec<Track> = lost
            .iter()
            .filter(|track| Some(track.number) != number)
            .copied()
            .collect();
        let mut pairs = pair(others, &left);
        pairs.numbers.insert(0, number);
        pairs.strangers += usize::from(known.is_none());
        pairs.way += known.map_or(0.0, |(_, way)| way);
        pairs
    };
    lost.iter()
        .map(|track| {
            (
                track,
                (track.centre[0] - first[0]).hypot(track.centre[1] - first[1]),
            )
        })
        .filter(|(_, way)| *way <= NEAR)
        .map(Some)
        .chain([None])
        .map(with)
        .min_by(|a, b| a.strangers.cmp(&b.strangers).then(a.way.total_cmp(&b.way)))
        .unwrap_or_default()
}

/// The middle of the palm.
fn centre(hand: &Hand) -> [f32; 2] {
    [0, 1].map(|axis| PALM.iter().map(|i| hand.points[*i][axis]).sum::<f32>() / PALM.len() as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hand(before: Option<usize>, x: f32, y: f32) -> Hand {
        Hand {
            before,
            right: 1.0,
            present: 1.0,
            points: [[x, y, 0.0]; 21],
            world: [[0.0; 3]; 21],
        }
    }

    #[test]
    fn a_hand_that_stays_keeps_its_number() {
        let mut tracks = Tracks::default();
        assert_eq!(
            tracks.number(&[hand(None, 0.2, 0.5), hand(None, 0.8, 0.5)], 0),
            [1, 2]
        );
        // However far it moved, and in whatever order they come.
        assert_eq!(
            tracks.number(&[hand(Some(1), 0.1, 0.5), hand(Some(0), 0.9, 0.5)], 33_000),
            [2, 1]
        );
        assert_eq!(tracks.number(&[hand(Some(1), 0.9, 0.5)], 66_000), [1]);
    }

    #[test]
    fn a_hand_that_comes_back_soon_and_near_is_the_same() {
        let mut tracks = Tracks::default();
        tracks.number(&[hand(None, 0.5, 0.5)], 0);
        assert!(tracks.number(&[], 33_000).is_empty());
        assert_eq!(tracks.number(&[hand(None, 0.6, 0.6)], 500_000), [1]);
        tracks.number(&[], 533_000);
        assert_eq!(
            tracks.number(&[hand(None, 0.6, 0.6)], 1_000_001),
            [2],
            "it was away for too long"
        );
        tracks.number(&[], 1_033_000);
        assert_eq!(
            tracks.number(&[hand(None, 0.9, 0.6)], 1_066_000),
            [3],
            "it is too far away"
        );
    }

    #[test]
    fn both_hands_keep_their_numbers_when_they_move_the_same_way() {
        let mut tracks = Tracks::default();
        tracks.number(&[hand(None, 0.3, 0.5), hand(None, 0.5, 0.5)], 0);
        tracks.number(&[], 33_000);
        // The left one is now nearest to where the right one was.
        assert_eq!(
            tracks.number(&[hand(None, 0.45, 0.5), hand(None, 0.7, 0.5)], 66_000),
            [1, 2]
        );
        tracks.number(&[], 99_000);
        // Only one of them is back.
        assert_eq!(tracks.number(&[hand(None, 0.65, 0.5)], 133_000), [2]);
    }

    #[test]
    fn the_nearest_of_two_new_hands_is_the_lost_one() {
        let mut tracks = Tracks::default();
        tracks.number(&[hand(None, 0.5, 0.5)], 0);
        tracks.number(&[], 33_000);
        assert_eq!(
            tracks.number(&[hand(None, 0.3, 0.5), hand(None, 0.55, 0.5)], 66_000),
            [2, 1]
        );
    }

    #[test]
    fn nobody_is_known_after_a_break() {
        let mut tracks = Tracks::default();
        tracks.number(&[hand(None, 0.5, 0.5)], 0);
        tracks.forget();
        assert_eq!(tracks.number(&[hand(None, 0.5, 0.5)], 33_000), [2]);
    }

    #[test]
    fn a_hand_that_is_there_cannot_be_the_lost_one() {
        let mut tracks = Tracks::default();
        tracks.number(&[hand(None, 0.5, 0.5)], 0);
        assert_eq!(
            tracks.number(&[hand(Some(0), 0.5, 0.5), hand(None, 0.55, 0.5)], 33_000),
            [1, 2]
        );
    }
}

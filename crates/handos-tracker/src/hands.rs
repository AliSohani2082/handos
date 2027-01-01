//! Finds hands in pictures: where palms are, and for each of them the 21 points of the hand.
//!
//! The steps around the two networks are those of MediaPipe's hand landmarker, as are the numbers in them.
//! What differs is how often palms are looked for, which takes as long as to follow a hand. MediaPipe does
//! both in every picture as long as there is room for another hand.

use std::f32::consts::{PI, TAU};

use anyhow::{Result, ensure};

use crate::{
    network::{Memory, Network, Picture},
    picture::{Outside, Rgb, Square, cut},
};

pub const POINTS: usize = 21;

/// The most hands that are followed.
pub const HANDS: usize = 2;

/// So much time passes between two searches for palms while no hand is there, and while one is, in
/// microseconds. When a hand gets lost, the search is at once.
const ALONE_US: u64 = 50_000;
const SECOND_US: u64 = 150_000;

/// In a picture that did not change since a search found nobody new, the next search is after this long.
const SAME_US: u64 = 1_000_000;
/// It changed if the mean colour of any block of so many pixels did by this much, where white is 1. A hand that
/// comes into view changes more.
const BLOCK: usize = 16;
const CHANGE: f32 = 0.02;

/// How sure the networks have to be that something is a palm, and that a hand is still there.
const PALM_SURE: f32 = 0.5;
const HAND_SURE: f32 = 0.5;

const WRIST: usize = 0;
const INDEX_KNUCKLE: usize = 5;
const MIDDLE_KNUCKLE: usize = 9;
const RING_KNUCKLE: usize = 13;
const LITTLE_KNUCKLE: usize = 17;

/// The points around the palm.
pub const PALM: [usize; 5] = [
    WRIST,
    INDEX_KNUCKLE,
    MIDDLE_KNUCKLE,
    RING_KNUCKLE,
    LITTLE_KNUCKLE,
];

/// The points of the palm and the first joint of every finger: they say where the hand is, however its
/// fingers move.
const STEADY: [usize; 12] = [0, 1, 2, 3, 5, 6, 9, 10, 13, 14, 17, 18];

#[derive(Clone, Debug, PartialEq)]
pub struct Hand {
    /// Which of the hands in the picture before it is, or `None` for a new one.
    pub before: Option<usize>,
    /// How sure it is that this is a right hand. Below 0.5 it is a left one.
    pub right: f32,
    pub present: f32,
    /// From 0 to 1 over the picture. The third number is the distance from the wrist, below zero towards
    /// the camera, in the same measure as the first.
    pub points: [[f32; 3]; POINTS],
    /// In metres from the middle of the hand.
    pub world: [[f32; 3]; POINTS],
}

/// A palm, in numbers from 0 to 1 over the square that the network saw.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Palm {
    score: f32,
    /// Left, top, right, bottom.
    edges: [f32; 4],
    /// The wrist and the knuckle of the middle finger.
    axis: [[f32; 2]; 2],
}

pub struct Finder {
    palms: Network,
    points: Network,
    palms_input: Picture,
    points_input: Picture,
    memory: Memory,
    /// Where the next picture shows the hands of the last one.
    expected: Vec<Square>,
    searched_us: Option<u64>,
    /// What the last search that found nobody new saw, as the mean colours of its blocks, and when it was.
    seen: Option<(Vec<[f32; 3]>, u64)>,
}

impl Finder {
    /// `palms` and `points` are the two TensorFlow Lite files within MediaPipe's model.
    pub fn new(palms: &[u8], points: &[u8]) -> Result<Self> {
        let (palms, points) = (Network::new(palms)?, Network::new(points)?);
        ensure!(
            palms.outputs() == 2 && points.outputs() == 4,
            "the model is of another kind"
        );
        Ok(Self {
            palms_input: palms.picture(),
            points_input: points.picture(),
            palms,
            points,
            memory: Memory::default(),
            expected: Vec::new(),
            searched_us: None,
            seen: None,
        })
    }

    /// Whoever comes next may be someone else.
    pub fn forget(&mut self) {
        self.expected.clear();
        self.searched_us = None;
        self.seen = None;
    }

    /// The hands in a picture. Pictures have to come in the order in which they were taken, `taken_us`.
    pub fn find(&mut self, picture: &Rgb, taken_us: u64) -> Vec<Hand> {
        let size = [picture.width as f32, picture.height as f32];
        let expected = std::mem::take(&mut self.expected);
        let mut hands = Vec::with_capacity(HANDS);
        for (i, square) in expected.iter().enumerate() {
            hands.extend(
                self.look(picture, *square, Some(i))
                    .map(|hand| (hand, *square)),
            );
        }
        let wait = if hands.is_empty() {
            ALONE_US
        } else {
            SECOND_US
        };
        let due = self
            .searched_us
            .is_none_or(|last| taken_us.saturating_sub(last) >= wait);
        let lost = hands.len() < expected.len();
        if lost {
            // The last search excluded this hand, even if the picture looks the same.
            self.seen = None;
        }
        if hands.len() < HANDS && (due || lost) {
            self.searched_us = Some(taken_us);
            let known: Vec<Square> = hands.iter().map(|(_, square)| *square).collect();
            for square in self.palms(picture, known, taken_us) {
                hands.extend(self.look(picture, square, None).map(|hand| (hand, square)));
            }
        }
        // A square can slide onto the other hand. That one was there before.
        if let [(first, at), (second, other)] = &hands[..]
            && same(&first.points, &second.points, size)
        {
            let moved = |hand: &Hand, from: &Square| {
                let to = next(&hand.points, size).centre;
                (to[0] - from.centre[0]).hypot(to[1] - from.centre[1])
            };
            let slid = usize::from(moved(first, at) <= moved(second, other));
            hands.remove(slid);
        }
        let hands: Vec<Hand> = hands.into_iter().map(|(hand, _)| hand).collect();
        self.expected = hands.iter().map(|hand| next(&hand.points, size)).collect();
        hands
    }

    /// The hand in a square of the picture, if there is one.
    fn look(&mut self, picture: &Rgb, square: Square, before: Option<usize>) -> Option<Hand> {
        cut(picture, square, Outside::Edge, &mut self.points_input);
        self.points.run(&self.points_input, &mut self.memory);
        let number = |output| {
            self.points
                .output(&self.memory, output)
                .next()
                .unwrap_or(0.0)
        };
        let (present, right) = (number(1), number(2));
        if present < HAND_SURE {
            return None;
        }
        let side = self.points_input.side() as f32;
        let mut points = self.triples(0);
        for point in &mut points {
            let [x, y, z] = *point;
            let [across, down] = square.place([x / side, y / side]);
            // The network was trained on depths that are stretched like this.
            let depth = z / side / 0.4 * square.side;
            *point = [
                across / picture.width as f32,
                down / picture.height as f32,
                depth / picture.width as f32,
            ];
        }
        let (sin, cos) = square.angle.sin_cos();
        let mut world = self.triples(3);
        for [x, y, _] in &mut world {
            (*x, *y) = (cos * *x - sin * *y, sin * *x + cos * *y);
        }
        let hand = Hand {
            before,
            right,
            present,
            points,
            world,
        };
        let finite = hand
            .points
            .iter()
            .chain(&hand.world)
            .flatten()
            .all(|v| v.is_finite())
            && right.is_finite();
        finite.then_some(hand)
    }

    fn triples(&self, output: usize) -> [[f32; 3]; POINTS] {
        let mut triples = [[0.0; 3]; POINTS];
        for (to, from) in triples
            .as_flattened_mut()
            .iter_mut()
            .zip(self.points.output(&self.memory, output))
        {
            *to = from;
        }
        triples
    }

    /// Where hands with a visible palm are, besides the `known` ones.
    fn palms(&mut self, picture: &Rgb, known: Vec<Square>, taken_us: u64) -> Vec<Square> {
        // All of the picture, in the middle of a square.
        let (width, height) = (picture.width as f32, picture.height as f32);
        let whole = Square {
            centre: [width / 2.0, height / 2.0],
            side: width.max(height),
            angle: 0.0,
        };
        cut(picture, whole, Outside::Black, &mut self.palms_input);
        let blocks = blocks(&self.palms_input);
        if let Some((seen, seen_us)) = &self.seen
            && taken_us.saturating_sub(*seen_us) < SAME_US
            && blocks
                .iter()
                .flatten()
                .zip(seen.iter().flatten())
                .all(|(a, b)| (a - b).abs() < CHANGE)
        {
            return Vec::new();
        }
        self.palms.run(&self.palms_input, &mut self.memory);
        let places: Vec<f32> = self.palms.output(&self.memory, 0).collect();
        let chances: Vec<f32> = self.palms.output(&self.memory, 1).collect();
        let mut all = known;
        let known = all.len();
        // The surest come first.
        for palm in merge(read_palms(&places, &chances, self.palms_input.side())) {
            let square = around(&palm, whole);
            if all.len() < HANDS
                && all
                    .iter()
                    .all(|other| overlap(bounds(*other), bounds(square)) <= 0.5)
            {
                all.push(square);
            }
        }
        let new = all.split_off(known);
        self.seen = new.is_empty().then_some((blocks, taken_us));
        new
    }
}

/// The mean colour of each block of a picture.
fn blocks(picture: &Picture) -> Vec<[f32; 3]> {
    let across = picture.side().div_ceil(BLOCK);
    let mut blocks = vec![[0.0; 3]; across * across];
    for (y, row) in picture.rows().enumerate() {
        for (block, pixels) in blocks[y / BLOCK * across..]
            .iter_mut()
            .zip(row.chunks(BLOCK))
        {
            for pixel in pixels {
                for (mean, value) in block.iter_mut().zip(pixel) {
                    *mean += value / (BLOCK * BLOCK) as f32;
                }
            }
        }
    }
    blocks
}

/// The palms among the answers of the network: it has one for two sizes of palms at each of 24 × 24 places,
/// and then one for six at each of 12 × 12.
fn read_palms(places: &[f32], chances: &[f32], side: usize) -> Vec<Palm> {
    let grid = |cells: usize, each: usize| {
        (0..cells * cells * each).map(move |i| {
            let (x, y) = (i / each % cells, i / each / cells);
            [
                (x as f32 + 0.5) / cells as f32,
                (y as f32 + 0.5) / cells as f32,
            ]
        })
    };
    let (answers, _) = places.as_chunks::<18>();
    let mut palms = Vec::new();
    for ((centre, answer), chance) in grid(24, 2).chain(grid(12, 6)).zip(answers).zip(chances) {
        let score = 1.0 / (1.0 + (-chance.clamp(-100.0, 100.0)).exp());
        // A centre, a size, and seven points of the palm.
        let point = |i: usize| [0, 1].map(|axis| answer[i + axis] / side as f32 + centre[axis]);
        let size = [answer[2] / side as f32, answer[3] / side as f32];
        if score >= PALM_SURE
            && size[0] >= 0.0
            && size[1] >= 0.0
            && answer.iter().all(|v| v.is_finite())
        {
            let [x, y] = point(0);
            palms.push(Palm {
                score,
                edges: [
                    x - size[0] / 2.0,
                    y - size[1] / 2.0,
                    x + size[0] / 2.0,
                    y + size[1] / 2.0,
                ],
                axis: [point(4), point(8)],
            });
        }
    }
    palms
}

/// The network finds every palm several times. Those that overlap become one, in their middle: a palm counts
/// as much as its score.
fn merge(mut palms: Vec<Palm>) -> Vec<Palm> {
    palms.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut merged = Vec::new();
    while let Some(&best) = palms.first() {
        let (same, rest): (Vec<Palm>, Vec<Palm>) = palms
            .into_iter()
            .partition(|palm| overlap(palm.edges, best.edges) > 0.3);
        let total: f32 = same.iter().map(|palm| palm.score).sum();
        let mut middle = Palm {
            score: best.score,
            ..Palm::default()
        };
        for palm in &same {
            let share = palm.score / total;
            for (sum, v) in middle.edges.iter_mut().zip(palm.edges) {
                *sum += v * share;
            }
            for (sum, v) in middle
                .axis
                .as_flattened_mut()
                .iter_mut()
                .zip(palm.axis.as_flattened())
            {
                *sum += v * share;
            }
        }
        // A palm without a size does not even overlap itself.
        merged.push(if same.is_empty() { best } else { middle });
        palms = if same.is_empty() {
            rest[1..].to_vec()
        } else {
            rest
        };
    }
    merged
}

/// The square around the hand of a palm that was found in the square `whole`.
fn around(palm: &Palm, whole: Square) -> Square {
    let [left, top, right, bottom] = palm.edges;
    let [width, height] = [(right - left) * whole.side, (bottom - top) * whole.side];
    let [wrist, knuckle] = palm.axis.map(|point| whole.place(point));
    let angle = upright(wrist, knuckle);
    // The fingers are above the palm.
    let middle = whole.place([(left + right) / 2.0, (top + bottom) / 2.0]);
    Square {
        centre: towards(middle, angle, [0.0, -0.5 * height]),
        side: 2.6 * width.max(height),
        angle,
    }
}

/// The square where the next picture will show a hand.
fn next(points: &[[f32; 3]; POINTS], size: [f32; 2]) -> Square {
    let point = |i: usize| [points[i][0] * size[0], points[i][1] * size[1]];
    let [index, middle, ring] = [INDEX_KNUCKLE, MIDDLE_KNUCKLE, RING_KNUCKLE].map(point);
    let knuckles = [0, 1].map(|axis| (index[axis] + ring[axis]) / 4.0 + middle[axis] / 2.0);
    let angle = upright(point(WRIST), knuckles);

    // How far the hand reaches along its own axes.
    let (sin, cos) = angle.sin_cos();
    let turned = STEADY.map(|i| {
        let [x, y] = point(i);
        [cos * x + sin * y, cos * y - sin * x]
    });
    let reach = |axis: usize| {
        let values = turned.iter().map(|point| point[axis]);
        (
            values.clone().fold(f32::INFINITY, f32::min),
            values.fold(f32::NEG_INFINITY, f32::max),
        )
    };
    let ((left, right), (top, bottom)) = (reach(0), reach(1));
    let height = bottom - top;
    let centre = towards(
        [0.0; 2],
        angle,
        [(left + right) / 2.0, (top + bottom) / 2.0 - 0.1 * height],
    );
    Square {
        centre,
        side: 2.0 * (right - left).max(height),
        angle,
    }
}

/// The angle by which a hand is turned, from its wrist and a point between its knuckles.
fn upright(wrist: [f32; 2], knuckles: [f32; 2]) -> f32 {
    let angle = PI / 2.0 - f32::atan2(wrist[1] - knuckles[1], knuckles[0] - wrist[0]);
    angle - TAU * ((angle + PI) / TAU).floor()
}

/// A way along axes that are turned by an angle.
fn towards(from: [f32; 2], angle: f32, [x, y]: [f32; 2]) -> [f32; 2] {
    let (sin, cos) = angle.sin_cos();
    [from[0] + cos * x - sin * y, from[1] + sin * x + cos * y]
}

fn bounds(square: Square) -> [f32; 4] {
    let ([x, y], half) = (square.centre, square.side / 2.0);
    [x - half, y - half, x + half, y + half]
}

/// How much of the area that two rectangles cover belongs to both.
fn overlap(a: [f32; 4], b: [f32; 4]) -> f32 {
    let area =
        |[left, top, right, bottom]: [f32; 4]| (right - left).max(0.0) * (bottom - top).max(0.0);
    let both = area([
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]);
    let all = area(a) + area(b) - both;
    if all > 0.0 { both / all } else { 0.0 }
}

/// Whether two findings are the same hand: about half of their points are in the same place.
fn same(a: &[[f32; 3]; POINTS], b: &[[f32; 3]; POINTS], size: [f32; 2]) -> bool {
    let distance =
        |a: [f32; 3], b: [f32; 3]| ((a[0] - b[0]) * size[0]).hypot((a[1] - b[1]) * size[1]);
    let palm = |p: &[[f32; 3]; POINTS]| {
        let [wrist, index, little] = [WRIST, INDEX_KNUCKLE, LITTLE_KNUCKLE].map(|i| p[i]);
        distance(wrist, index)
            .max(distance(index, little))
            .max(distance(little, wrist))
    };
    let near = 0.2 * palm(a).max(palm(b));
    let bounds = |p: &[[f32; 3]; POINTS]| {
        p.iter().fold(
            [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ],
            |b, &[x, y, _]| [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)],
        )
    };
    a.iter()
        .zip(b)
        .filter(|&(&a, &b)| distance(a, b) < near)
        .count()
        >= 10
        && overlap(bounds(a), bounds(b)) > 0.2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the hand model"]
    fn losing_a_hand_repeats_the_palm_search_on_an_unchanged_picture() {
        let mut finder = crate::Tracker::new().unwrap().finder;
        let picture = Rgb::new(64, 64);
        finder.find(&picture, 0);
        finder.find(&picture, ALONE_US);
        assert_eq!(finder.seen.as_ref().unwrap().1, 0);
        finder.expected.push(Square {
            centre: [32.0; 2],
            side: 32.0,
            angle: 0.0,
        });
        finder.find(&picture, ALONE_US + 1);
        assert_eq!(finder.seen.as_ref().unwrap().1, ALONE_US + 1);
    }

    /// Points of an open hand in a picture of 200 × 100 pixels, turned around its wrist at (80, 60).
    fn hand(angle: f32) -> [[f32; 3]; POINTS] {
        let mut points = [[0.0; 3]; POINTS];
        for (finger, column) in [(0, -14.0), (1, -8.0), (2, 0.0), (3, 8.0), (4, 14.0)] {
            for joint in 0..4 {
                let up = if finger == 0 { 8.0 } else { 20.0 } + 8.0 * joint as f32;
                points[1 + 4 * finger + joint] = [column, -up, 0.0];
            }
        }
        points.map(|[x, y, z]| {
            let [x, y] = towards([80.0, 60.0], angle, [x, y]);
            [x / 200.0, y / 100.0, z]
        })
    }

    #[test]
    fn the_next_square_is_around_the_palm_and_turns_with_the_hand() {
        let upright = next(&hand(0.0), [200.0, 100.0]);
        // The steady points reach 28 pixels up from the wrist, and 14 to both sides.
        assert!(
            (upright.side - 56.0).abs() < 1e-3 && upright.angle.abs() < 1e-5,
            "{upright:?}"
        );
        assert!((upright.centre[0] - 80.0).abs() < 1e-3 && (upright.centre[1] - 43.2).abs() < 1e-3);
        for angle in [-3.0, -1.5, 0.5, 2.0] {
            let turned = next(&hand(angle), [200.0, 100.0]);
            assert!(
                (turned.side - 56.0).abs() < 1e-3 && (turned.angle - angle).abs() < 1e-4,
                "{turned:?}"
            );
            let centre = towards([80.0, 60.0], angle, [0.0, -16.8]);
            assert!(
                (0..2).all(|axis| (turned.centre[axis] - centre[axis]).abs() < 1e-3),
                "{turned:?}"
            );
        }
    }

    #[test]
    fn a_palm_is_read_from_the_answers_of_the_network() {
        let (mut places, mut chances) = (vec![0.0; 2016 * 18], vec![-5.0; 2016]);
        // The second answer of the third place in the second row of the coarse grid.
        let i = 24 * 24 * 2 + (12 + 2) * 6 + 1;
        chances[i] = 2.0;
        // 19.2 pixels are a tenth of the picture.
        places[i * 18..][..14].copy_from_slice(&[
            19.2, 0.0, 38.4, 19.2, 0.0, 19.2, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -19.2,
        ]);
        let palms = read_palms(&places, &chances, 192);
        let (x, y) = (2.5 / 12.0, 1.5 / 12.0);
        let [palm] = palms[..] else {
            panic!("{palms:?}")
        };
        assert!((palm.score - 0.8808).abs() < 1e-3);
        for (got, wanted) in palm.edges.iter().zip([x, y - 0.05, x + 0.2, y + 0.05]) {
            assert!((got - wanted).abs() < 1e-5, "{palm:?}");
        }
        assert!(
            (palm.axis[0][1] - y - 0.1).abs() < 1e-5 && (palm.axis[1][1] - y).abs() < 1e-5,
            "{palm:?}"
        );
    }

    #[test]
    fn findings_of_the_same_palm_become_one() {
        let palm = |score, left: f32| Palm {
            score,
            edges: [left, 0.1, left + 0.2, 0.3],
            axis: [[left, 0.2], [left, 0.1]],
        };
        let merged = merge(vec![palm(0.6, 0.12), palm(0.7, 0.6), palm(0.9, 0.1)]);
        assert_eq!(merged.len(), 2);
        assert_eq!([merged[0].score, merged[1].score], [0.9, 0.7]);
        assert!((merged[0].edges[0] - 0.108).abs() < 1e-5, "{:?}", merged[0]);
        assert!(
            (merged[0].axis[0][0] - 0.108).abs() < 1e-5,
            "{:?}",
            merged[0]
        );
        let point = Palm {
            score: 0.8,
            edges: [0.5; 4],
            axis: [[0.5; 2]; 2],
        };
        assert_eq!(merge(vec![point]), [point], "a palm without a size");
    }

    #[test]
    fn two_findings_of_one_hand_are_the_same() {
        let size = [200.0, 100.0];
        let moved = |by: f32| hand(0.0).map(|[x, y, z]| [x + by / 200.0, y, z]);
        assert!(same(&hand(0.0), &moved(2.0), size));
        assert!(!same(&hand(0.0), &moved(12.0), size));
    }

    #[test]
    fn a_picture_changes_where_a_block_does() {
        let mut picture = Picture::new(40);
        let before = blocks(&picture);
        assert_eq!(before.len(), 9);
        let row = picture.rows_mut().nth(17).unwrap();
        row[2..10].fill([1.0, 0.0, 0.5]);
        let after = blocks(&picture);
        assert_eq!(after[3], [8.0 / 256.0, 0.0, 4.0 / 256.0]);
        assert!((0..9).all(|i| i == 3 || after[i] == before[i]));
    }
}

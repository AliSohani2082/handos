//! The wrist-fixed hand frame (design doc, Tracking & gestures → Learned poses: `local`).
//!
//! The hand is expressed in a frame fixed to its own wrist, so the orientation of the arm and
//! wrist drops out and only the finger shape remains: the same finger position gives the same
//! `local` points however the hand is turned. Origin: landmark 0 (wrist); y: towards landmark 9
//! (middle knuckle); z: the palm normal `(p5 − p0) × (p17 − p0)`; x completes the frame;
//! distances in hand units (`|p5 − p17|`). Left hands are mirrored in x, so a shape looks the
//! same on either hand.
//!
//! The spec builds it from MediaPipe's world landmarks. Those never close a real pinch (plan B10
//! RESULT), so this uses the image landmarks with their depth instead, scaled to one unit per
//! picture height: x by the camera's aspect ratio, and z like x (MediaPipe gives z on x's scale).

use crate::{Landmarks, Role};

/// The 21 landmarks in the wrist-fixed frame, in hand units.
pub type Local = [[f32; 3]; 21];

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn unit(a: [f32; 3]) -> Option<[f32; 3]> {
    let n = norm(a);
    (n > 1e-9).then(|| [a[0] / n, a[1] / n, a[2] / n])
}

/// `image` (mirrored image landmarks with depth) in the wrist-fixed frame, for a camera of
/// width / height `aspect`. `None` for a degenerate hand (all points on a line).
pub fn local(image: &Landmarks, aspect: f32, role: Role) -> Option<Local> {
    let p: [[f32; 3]; 21] =
        std::array::from_fn(|i| [image[i][0] * aspect, image[i][1], image[i][2] * aspect]);
    from_points(&p, role)
}

/// The same transform for points that are already isotropic (equal units on every axis).
pub fn from_points(p: &[[f32; 3]; 21], role: Role) -> Option<Local> {
    // Mirror the left hand's landmarks first: the palm normal (and so the frame) follows.
    let p: [[f32; 3]; 21] = if role == Role::Left {
        p.map(|q| [-q[0], q[1], q[2]])
    } else {
        *p
    };
    let o = p[0];
    let y = unit(sub(p[9], o))?;
    let normal = cross(sub(p[5], o), sub(p[17], o));
    let x = unit(cross(y, normal))?;
    let z = cross(x, y);
    let hu = norm(sub(p[5], p[17]));
    if hu <= 1e-9 {
        return None;
    }
    Some(std::array::from_fn(|i| {
        let d = sub(p[i], o);
        [dot(d, x) / hu, dot(d, y) / hu, dot(d, z) / hu]
    }))
}

/// The palm landmarks (wrist, thumb base, and the index, middle, ring and pinky knuckles).
pub const PALM: [usize; 6] = [0, 1, 5, 9, 13, 17];

/// A rigid palm in the wrist-fixed frame: the mean of 9,425 tracked hands in
/// `traces/click-good.htrace` and `traces/palm-good.htrace`. Measured live, these points wobble
/// by 0.08–0.14 hu (RMS) as the hand turns: the image depth is only an estimate.
pub const PALM_TEMPLATE: [[f32; 3]; 6] = [
    [0.0, 0.0, 0.0],
    [0.419, 0.366, -0.266],
    [0.342, 1.513, -0.052],
    [0.0, 1.523, 0.0],
    [-0.314, 1.409, -0.002],
    [-0.608, 1.205, -0.041],
];

/// Each finger: its base on the palm, then its three joints out to the tip.
const FINGERS: [(usize, [usize; 3]); 5] = [
    (1, [2, 3, 4]),
    (5, [6, 7, 8]),
    (9, [10, 11, 12]),
    (13, [14, 15, 16]),
    (17, [18, 19, 20]),
];

/// `local` with a rigid palm, for showing the hand: only the fingers move.
///
/// The measured palm is fitted onto [`PALM_TEMPLATE`] by rotation, scale and shift in the palm
/// plane (least squares), and every point follows that fit, so the hand is not bent. The palm
/// points are then exactly the template. Each finger is moved so its base sits on the template's
/// knuckle, the move fading out along the finger to nothing at the tip, so fingertips keep their
/// true places relative to each other (a pinch still shows the tips touching).
pub fn fixed_palm(local: &Local) -> Local {
    let template = |i: usize| PALM.iter().position(|&p| p == i).map(|k| PALM_TEMPLATE[k]);
    // Similarity fit in x-y of the measured palm onto the template.
    let n = PALM.len() as f32;
    let mean = |pts: &dyn Fn(usize) -> [f32; 3]| {
        let s = PALM.iter().fold([0.0, 0.0], |a, &i| {
            let p = pts(i);
            [a[0] + p[0], a[1] + p[1]]
        });
        [s[0] / n, s[1] / n]
    };
    let measured = |i: usize| local[i];
    let target = |i: usize| template(i).unwrap_or([0.0; 3]);
    let (cm, ct) = (mean(&measured), mean(&target));
    let (mut a, mut b, mut norm) = (0.0, 0.0, 0.0);
    for &i in &PALM {
        let p = [local[i][0] - cm[0], local[i][1] - cm[1]];
        let q = [target(i)[0] - ct[0], target(i)[1] - ct[1]];
        a += p[0] * q[0] + p[1] * q[1];
        b += p[0] * q[1] - p[1] * q[0];
        norm += p[0] * p[0] + p[1] * p[1];
    }
    if norm <= 1e-9 {
        return *local;
    }
    let scale = a.hypot(b) / norm;
    let (sin, cos) = (b.atan2(a).sin(), b.atan2(a).cos());
    let fit = |p: [f32; 3]| {
        let (x, y) = (p[0] - cm[0], p[1] - cm[1]);
        [
            ct[0] + scale * (cos * x - sin * y),
            ct[1] + scale * (sin * x + cos * y),
            scale * p[2],
        ]
    };
    let mut out: Local = local.map(fit);
    for (base, joints) in FINGERS {
        let t = target(base);
        let shift = [
            t[0] - out[base][0],
            t[1] - out[base][1],
            t[2] - out[base][2],
        ];
        for (k, &j) in joints.iter().enumerate() {
            let fade = 1.0 - (k + 1) as f32 / joints.len() as f32;
            for axis in 0..3 {
                out[j][axis] += shift[axis] * fade;
            }
        }
    }
    for (k, &i) in PALM.iter().enumerate() {
        out[i] = PALM_TEMPLATE[k];
    }
    out
}

/// Distance between two local points, in hand units.
pub fn distance(local: &Local, a: usize, b: usize) -> f32 {
    norm(sub(local[a], local[b]))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests fail loudly on unexpected None")]
mod tests {
    use super::*;

    /// A right hand in isotropic units: palm in the x-y plane, fingers along -y (image up),
    /// the thumb tip `gap` from the index tip.
    fn hand(gap: f32) -> [[f32; 3]; 21] {
        let mut p = [[0.0; 3]; 21];
        let base = [
            [-0.04, -0.03],
            [-0.03, -0.1],
            [-0.01, -0.11],
            [0.01, -0.105],
            [0.03, -0.095],
        ];
        // Thumb 1-4, then index 5-8, middle 9-12, ring 13-16, pinky 17-20.
        for (f, b) in base.iter().enumerate() {
            for j in 0..4 {
                let k = 1 + f * 4 + j;
                let reach = if f == 0 { 0.025 } else { 0.03 };
                let sideways = if f == 0 { -0.01 * j as f32 } else { 0.0 };
                p[k] = [b[0] + sideways, b[1] - reach * j as f32, 0.002 * j as f32];
            }
        }
        p[4] = [p[8][0] - gap, p[8][1], p[8][2]];
        p
    }

    fn rotate(p: [f32; 3], [a, b, c]: [f32; 3]) -> [f32; 3] {
        let rx = |v: [f32; 3]| {
            [
                v[0],
                v[1] * a.cos() - v[2] * a.sin(),
                v[1] * a.sin() + v[2] * a.cos(),
            ]
        };
        let ry = |v: [f32; 3]| {
            [
                v[0] * b.cos() + v[2] * b.sin(),
                v[1],
                -v[0] * b.sin() + v[2] * b.cos(),
            ]
        };
        let rz = |v: [f32; 3]| {
            [
                v[0] * c.cos() - v[1] * c.sin(),
                v[0] * c.sin() + v[1] * c.cos(),
                v[2],
            ]
        };
        rz(ry(rx(p)))
    }

    #[test]
    fn the_frame_is_wrist_origin_middle_knuckle_up_in_hand_units() {
        let l = from_points(&hand(0.02), Role::Right).unwrap();
        assert_eq!(l[0], [0.0, 0.0, 0.0]);
        assert!(l[9][0].abs() < 1e-5 && l[9][2].abs() < 1e-5 && l[9][1] > 0.0);
        assert!((distance(&l, 5, 17) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn turning_moving_and_scaling_the_hand_changes_nothing() {
        let still = from_points(&hand(0.02), Role::Right).unwrap();
        for angles in [[0.3, -0.8, 2.0], [1.4, 0.2, -2.9], [-0.7, 1.1, 0.5]] {
            let turned: [[f32; 3]; 21] = hand(0.02).map(|p| {
                let r = rotate(p, angles);
                [r[0] * 2.5 + 0.4, r[1] * 2.5 - 0.1, r[2] * 2.5 + 0.2]
            });
            let l = from_points(&turned, Role::Right).unwrap();
            for i in 0..21 {
                for k in 0..3 {
                    assert!((l[i][k] - still[i][k]).abs() < 1e-4, "{angles:?} point {i}");
                }
            }
        }
    }

    #[test]
    fn a_left_hand_is_mirrored_into_the_same_shape() {
        let right = hand(0.02);
        let left: [[f32; 3]; 21] = right.map(|p| [-p[0], p[1], p[2]]);
        let r = from_points(&right, Role::Right).unwrap();
        let l = from_points(&left, Role::Left).unwrap();
        for i in 0..21 {
            for k in 0..3 {
                assert!((l[i][k] - r[i][k]).abs() < 1e-4, "point {i}");
            }
        }
    }

    #[test]
    fn the_shown_palm_never_changes_shape() {
        // The same hand with its palm points pushed around, as noisy depth does.
        for wobble in [0.0, 0.1, -0.15] {
            let mut l = from_points(&hand(0.02), Role::Right).unwrap();
            for (k, &i) in PALM.iter().enumerate().skip(1) {
                l[i][0] += wobble * (k as f32 - 3.0);
                l[i][1] -= wobble * 0.5;
            }
            let shown = fixed_palm(&l);
            for (k, &i) in PALM.iter().enumerate() {
                assert_eq!(shown[i], PALM_TEMPLATE[k], "wobble {wobble}, point {i}");
            }
        }
    }

    #[test]
    fn fingertips_keep_their_places_relative_to_each_other() {
        let pinched = from_points(&hand(0.0), Role::Right).unwrap();
        let shown = fixed_palm(&pinched);
        assert!(distance(&shown, 4, 8) < 1e-4, "{}", distance(&shown, 4, 8));
        let open = from_points(&hand(0.06), Role::Right).unwrap();
        let shown = fixed_palm(&open);
        assert!(distance(&shown, 4, 8) > 0.5);
    }

    #[test]
    fn a_pinch_shows_as_a_short_thumb_index_distance() {
        let open = from_points(&hand(0.06), Role::Right).unwrap();
        let closed = from_points(&hand(0.0), Role::Right).unwrap();
        assert!(distance(&open, 4, 8) > 0.5);
        assert!(distance(&closed, 4, 8) < 1e-4);
    }
}

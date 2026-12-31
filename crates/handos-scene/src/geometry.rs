//! Plane geometry in world pixels: boxes, distances and the numbers that are safe to draw.

use handos_model::P2;

/// Nothing is drawn further out than this, so that no sum or product overflows.
const FAR: f32 = 1e6;

/// `[left, top, right, bottom]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Area(pub [f32; 4]);

impl Area {
    pub fn around(points: impl IntoIterator<Item = P2>) -> Option<Self> {
        let mut points = points.into_iter();
        let [x, y] = points.next()?;
        Some(Self(points.fold([x, y, x, y], |[l, t, r, b], p| {
            [l.min(p[0]), t.min(p[1]), r.max(p[0]), b.max(p[1])]
        })))
    }

    pub fn join(self, other: Self) -> Self {
        let ([l, t, r, b], [l2, t2, r2, b2]) = (self.0, other.0);
        Self([l.min(l2), t.min(t2), r.max(r2), b.max(b2)])
    }

    pub fn grown(self, by: f32) -> Self {
        let [l, t, r, b] = self.0;
        Self([l - by, t - by, r + by, b + by])
    }

    pub fn center(self) -> P2 {
        let [l, t, r, b] = self.0;
        [(l + r) / 2.0, (t + b) / 2.0]
    }

    /// As the model wants it: `[x, y, width, height]`.
    pub fn rect(self) -> [f32; 4] {
        let [l, t, r, b] = self.0;
        [l, t, r - l, b - t]
    }

    pub fn from_rect([x, y, w, h]: [f32; 4]) -> Self {
        Self([x, y, x + w, y + h])
    }
}

pub(crate) fn add(a: P2, b: P2) -> P2 {
    [a[0] + b[0], a[1] + b[1]]
}

pub(crate) fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

pub(crate) fn times(a: P2, k: f32) -> P2 {
    [a[0] * k, a[1] * k]
}

pub(crate) fn mix(a: P2, b: P2, t: f32) -> P2 {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

pub(crate) fn length(a: P2) -> f32 {
    a[0].hypot(a[1])
}

pub(crate) fn distance(a: P2, b: P2) -> f32 {
    length(sub(a, b))
}

/// Turned by `angle` radians, clockwise on screen.
pub(crate) fn turned(p: P2, angle: f32) -> P2 {
    let (sin, cos) = angle.sin_cos();
    [p[0] * cos - p[1] * sin, p[0] * sin + p[1] * cos]
}

/// A position that can be drawn: finite, and not absurdly far away.
pub(crate) fn place(p: P2) -> Option<P2> {
    (p[0].is_finite() && p[1].is_finite()).then(|| p.map(|v| v.clamp(-FAR, FAR)))
}

/// `v` limited to `lo..=hi`, and `lo` if it is not a number.
pub(crate) fn within(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_nan() { lo } else { v.clamp(lo, hi) }
}

pub(crate) fn to_segment(p: P2, a: P2, b: P2) -> f32 {
    let (along, from_a) = (sub(b, a), sub(p, a));
    let squared = along[0] * along[0] + along[1] * along[1];
    if squared <= 0.0 {
        return length(from_a);
    }
    let t = ((from_a[0] * along[0] + from_a[1] * along[1]) / squared).clamp(0.0, 1.0);
    distance(p, mix(a, b, t))
}

pub(crate) fn to_path(p: P2, path: &[P2]) -> f32 {
    match path {
        [] => f32::INFINITY,
        [only] => distance(p, *only),
        _ => path
            .windows(2)
            .map(|pair| to_segment(p, pair[0], pair[1]))
            .fold(f32::INFINITY, f32::min),
    }
}

/// Distance to a box of `size` turned by `rotation` about `center`; 0 inside.
pub(crate) fn to_box(p: P2, center: P2, size: P2, rotation: f32) -> f32 {
    let local = turned(sub(p, center), -rotation);
    length([
        (local[0].abs() - size[0] / 2.0).max(0.0),
        (local[1].abs() - size[1] / 2.0).max(0.0),
    ])
}

/// The same to the ellipse inside that box, measured towards its centre.
pub(crate) fn to_ellipse(p: P2, center: P2, size: P2, rotation: f32) -> f32 {
    let local = turned(sub(p, center), -rotation);
    let radii = size.map(|side| side / 2.0);
    if radii[0] < 0.5 || radii[1] < 0.5 {
        return to_box(p, center, size, rotation);
    }
    let reach = length([local[0] / radii[0], local[1] / radii[1]]);
    if reach <= 1.0 {
        0.0
    } else {
        length(local) * (1.0 - 1.0 / reach)
    }
}

/// The upright box around a turned one.
pub(crate) fn box_area(center: P2, size: P2, rotation: f32) -> Area {
    let (sin, cos) = rotation.sin_cos();
    let half = [
        (size[0] * cos.abs() + size[1] * sin.abs()) / 2.0,
        (size[0] * sin.abs() + size[1] * cos.abs()) / 2.0,
    ];
    let ([l, t], [r, b]) = (sub(center, half), add(center, half));
    Area([l, t, r, b])
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use super::*;

    #[test]
    fn a_distance_to_a_box_respects_its_turn() {
        let far = to_box([0.0, 40.0], [0.0; 2], [100.0, 20.0], 0.0);
        assert!((far - 30.0).abs() < 1e-3);
        let inside = to_box([0.0, 40.0], [0.0; 2], [100.0, 20.0], FRAC_PI_2);
        assert_eq!(inside, 0.0);
    }

    #[test]
    fn a_distance_to_a_line_ends_at_its_ends() {
        assert_eq!(to_segment([5.0, 3.0], [0.0; 2], [10.0, 0.0]), 3.0);
        assert_eq!(to_segment([13.0, 4.0], [0.0; 2], [10.0, 0.0]), 5.0);
        // Both ends in one place.
        assert_eq!(to_segment([3.0, 4.0], [0.0; 2], [0.0; 2]), 5.0);
        assert_eq!(to_path([3.0, 4.0], &[]), f32::INFINITY);
    }

    #[test]
    fn an_ellipse_is_hit_inside_its_outline_only() {
        assert_eq!(to_ellipse([40.0, 0.0], [0.0; 2], [100.0, 20.0], 0.0), 0.0);
        assert!((to_ellipse([0.0, 30.0], [0.0; 2], [100.0, 20.0], 0.0) - 20.0).abs() < 1e-3);
        assert!(to_ellipse([45.0, 9.0], [0.0; 2], [100.0, 20.0], 0.0) > 0.0);
        assert_eq!(to_ellipse([3.0, 0.0], [0.0; 2], [0.0; 2], 0.0), 3.0);
    }

    #[test]
    fn only_finite_positions_can_be_drawn() {
        assert_eq!(place([f32::NAN, 0.0]), None);
        assert_eq!(place([1e30, -5.0]), Some([FAR, -5.0]));
        assert_eq!(within(f32::NAN, 1.0, 2.0), 1.0);
        assert_eq!(within(f32::INFINITY, 1.0, 2.0), 2.0);
    }
}

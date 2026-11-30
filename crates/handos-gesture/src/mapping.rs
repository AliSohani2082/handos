//! Where a hand lands on the screen.
//!
//! Only the hand's *position* goes through the calibrated box: its aim point (see
//! [`crate::aim`]) maps linearly from the box onto the output, without clamping, so the hand can
//! leave the screen like a real hand leaves a window. The hand keeps its *shape*: every other
//! point sits at its true offset from the aim point, scaled the same way in x and y (`unit`), so
//! calibration changes how far the hand travels, never how it looks. Both the box and the points
//! use mirrored image coordinates.

#[derive(Clone, Copy, Debug)]
pub struct Mapping {
    min: [f32; 2],
    max: [f32; 2],
    /// Output pixels per image unit for the hand's shape, x and y. They differ only by the
    /// camera's aspect ratio (an image unit across is wider than one down on a 4:3 camera).
    unit: [f32; 2],
    output: u32,
    origin: [f32; 2],
    size: [f32; 2],
}

impl Mapping {
    pub fn new(
        min: [f32; 2],
        max: [f32; 2],
        unit: [f32; 2],
        output: u32,
        origin: [f32; 2],
        size: [f32; 2],
    ) -> Option<Self> {
        let valid = (0..2).all(|i| {
            let span = max[i] - min[i];
            span.is_finite()
                && span > 0.0
                && size[i] > 0.0
                && origin[i].is_finite()
                && (origin[i] + size[i]).is_finite()
                && unit[i].is_finite()
                && unit[i] >= 0.0
        });
        valid.then_some(Self {
            min,
            max,
            unit,
            output,
            origin,
            size,
        })
    }

    pub fn output(self) -> u32 {
        self.output
    }

    /// The screen position of the aim point: the box onto the output, linear and unclamped.
    pub fn position(self, aim: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| {
            self.origin[i] + (aim[i] - self.min[i]) / (self.max[i] - self.min[i]) * self.size[i]
        })
    }

    /// Any point of the hand: at its true offset from the aim point, uniformly scaled.
    pub fn point(self, aim: [f32; 2], point: [f32; 2]) -> [f32; 2] {
        let at = self.position(aim);
        std::array::from_fn(|i| at[i] + self.unit[i] * (point[i] - aim[i]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> Mapping {
        Mapping::new(
            [0.25; 2],
            [0.75; 2],
            [400.0, 300.0],
            2,
            [10.0, 20.0],
            [200.0, 100.0],
        )
        .unwrap_or_else(|| unreachable!())
    }

    #[test]
    fn the_box_maps_onto_the_output_without_clamping() {
        let m = map();
        assert_eq!(m.position([0.25, 0.25]), [10.0, 20.0]);
        assert_eq!(m.position([0.75, 0.75]), [210.0, 120.0]);
        assert_eq!(m.position([0.5, 0.5]), [110.0, 70.0]);
        // Past the box: past the output's edge, not squeezed onto it.
        assert_eq!(m.position([1.0, 0.0]), [310.0, -30.0]);
    }

    #[test]
    fn the_hand_keeps_its_shape_wherever_it_is() {
        let m = map();
        // The same offsets from the aim point, at the centre and far outside the box.
        for aim in [[0.5, 0.5], [0.9, 0.1]] {
            let at = m.position(aim);
            let p = m.point(aim, [aim[0] + 0.1, aim[1] - 0.2]);
            assert!((p[0] - at[0] - 40.0).abs() < 1e-3 && (p[1] - at[1] + 60.0).abs() < 1e-3);
        }
        assert_eq!(m.point([0.5, 0.5], [0.5, 0.5]), m.position([0.5, 0.5]));
    }

    #[test]
    fn an_empty_box_or_a_bad_unit_is_refused() {
        assert!(Mapping::new([0.5; 2], [0.5; 2], [1.0; 2], 0, [0.0; 2], [1.0; 2]).is_none());
        assert!(Mapping::new([0.0; 2], [1.0; 2], [f32::NAN, 1.0], 0, [0.0; 2], [1.0; 2]).is_none());
    }
}

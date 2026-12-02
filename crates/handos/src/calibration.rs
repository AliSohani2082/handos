//! `calibration.yaml`: the user's hand box and pinch distances (Task D7).
//!
//! `handos calibrate` captures the four comfortable reach positions of the palm centre and the
//! open and closed thumb–index distances, builds a [`Calibration`] here, and writes it. The
//! daemon resolves the box with [`resolve_box`] (`handos.yaml` > calibration > default) and the
//! pinch with [`Calibration::pinch_model`].

use std::{fs, io, path::Path};

use handos_hands::features::{PinchModel, PinchSpace};
use serde::Deserialize;

use crate::{
    pipeline::DEFAULT_BOX,
    settings::{ConfigError, check_box, parse_yaml},
};

/// The file format. Version 2 measures the box on the cursor point (between the thumb, index
/// and middle fingertips); version 1 measured the palm centre and no longer fits.
pub const VERSION: u32 = 2;
/// Below this, a box would turn a few millimetres of hand motion into the whole screen.
pub const MIN_BOX_SIZE: f32 = 0.15;
/// Below this, open and closed are too close to tell apart reliably.
pub const MIN_PINCH_SPAN_HU: f32 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calibration {
    pub version: u32,
    #[serde(rename = "box")]
    pub hand_box: [[f32; 2]; 2],
    pub pinch: Pinch,
    /// Unix seconds.
    pub measured_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pinch {
    pub space: Space,
    pub open_hu: f32,
    pub closed_hu: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    World,
    Image,
    Local,
}

impl From<PinchSpace> for Space {
    fn from(space: PinchSpace) -> Self {
        match space {
            PinchSpace::World => Self::World,
            PinchSpace::Image => Self::Image,
            PinchSpace::Local => Self::Local,
        }
    }
}

impl From<Space> for PinchSpace {
    fn from(space: Space) -> Self {
        match space {
            Space::World => Self::World,
            Space::Image => Self::Image,
            Space::Local => Self::Local,
        }
    }
}

/// The six measurements `handos calibrate` takes, palm centre in mirrored image coordinates
/// and pinch distances in hand units of `space`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Samples {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    pub pinch_open: f32,
    pub pinch_closed: f32,
    pub space: PinchSpace,
}

/// Which step to repeat.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum Rejected {
    #[error("the box is {0:.2} wide; reach further left and right (at least {MIN_BOX_SIZE})")]
    Narrow(f32),
    #[error("the box is {0:.2} tall; reach further up and down (at least {MIN_BOX_SIZE})")]
    Short(f32),
    #[error(
        "open and closed pinch differ by {0:.2} hu; open wider and pinch firmly (at least {MIN_PINCH_SPAN_HU})"
    )]
    Pinch(f32),
}

impl Calibration {
    pub fn from_samples(s: Samples, measured_at: u64) -> Result<Self, Rejected> {
        let width = s.right - s.left;
        if width.is_nan() || width < MIN_BOX_SIZE {
            return Err(Rejected::Narrow(width));
        }
        let height = s.bottom - s.top;
        if height.is_nan() || height < MIN_BOX_SIZE {
            return Err(Rejected::Short(height));
        }
        let span = s.pinch_open - s.pinch_closed;
        if span.is_nan() || span < MIN_PINCH_SPAN_HU {
            return Err(Rejected::Pinch(span));
        }
        let clamp = |v: f32| v.clamp(0.0, 1.0);
        Ok(Self {
            version: VERSION,
            hand_box: [
                [clamp(s.left), clamp(s.top)],
                [clamp(s.right), clamp(s.bottom)],
            ],
            pinch: Pinch {
                space: s.space.into(),
                open_hu: s.pinch_open,
                closed_hu: s.pinch_closed.max(0.0),
            },
            measured_at,
        })
    }

    /// The pinch model this calibration measured, or `None` when it was measured in a different
    /// space than the build uses (a recalibration is needed then).
    pub fn pinch_model(&self, space: PinchSpace) -> Option<PinchModel> {
        (PinchSpace::from(self.pinch.space) == space).then_some(PinchModel {
            space,
            open_hu: self.pinch.open_hu,
            closed_hu: self.pinch.closed_hu,
        })
    }

    pub fn to_yaml(&self) -> String {
        let [[l, t], [r, b]] = self.hand_box;
        let space = match self.pinch.space {
            Space::World => "world",
            Space::Image => "image",
            Space::Local => "local",
        };
        format!(
            "# Written by `handos calibrate`. `mapping.box` in handos.yaml overrides the box.\n\
             version: 2\n\
             box: [[{l:.4}, {t:.4}], [{r:.4}, {b:.4}]]\n\
             pinch:\n  space: {space}\n  open_hu: {:.4}\n  closed_hu: {:.4}\n\
             measured_at: {}\n",
            self.pinch.open_hu, self.pinch.closed_hu, self.measured_at
        )
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, ConfigError> {
        let calibration: Self = parse_yaml(text, path)?;
        let invalid = |message: String| ConfigError::Invalid {
            path: path.to_owned(),
            message,
        };
        if calibration.version == 1 {
            return Err(invalid(
                "measured before the cursor moved to the fingertips (version 1); \
                 run `handos calibrate` again"
                    .into(),
            ));
        }
        if calibration.version != VERSION {
            return Err(invalid(format!(
                "unknown version {}; run `handos calibrate` again",
                calibration.version
            )));
        }
        check_box(calibration.hand_box).map_err(|e| invalid(format!("box: {e}")))?;
        let p = calibration.pinch;
        if !(p.closed_hu >= 0.0
            && p.open_hu - p.closed_hu >= MIN_PINCH_SPAN_HU
            && p.open_hu.is_finite())
        {
            return Err(invalid(
                "pinch: open_hu must exceed closed_hu by at least 0.15".into(),
            ));
        }
        Ok(calibration)
    }

    /// Reads `path`; `Ok(None)` when it does not exist.
    pub fn load(path: &Path) -> Result<Option<Self>, ConfigError> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text, path).map(Some),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Writes atomically (temporary file, then rename), creating the directory.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        crate::paths::write_atomic(path, &self.to_yaml())
    }
}

/// Where the hand box in use came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxSource {
    Settings,
    Calibration,
    Default,
}

impl BoxSource {
    pub fn name(self) -> &'static str {
        match self {
            Self::Settings => "handos.yaml",
            Self::Calibration => "calibration.yaml",
            Self::Default => "default",
        }
    }
}

/// An explicit `mapping.box` in `handos.yaml` wins, then the calibration, then the default.
pub fn resolve_box(
    settings: Option<[[f32; 2]; 2]>,
    calibration: Option<&Calibration>,
) -> ([[f32; 2]; 2], BoxSource) {
    match (settings, calibration) {
        (Some(b), _) => (b, BoxSource::Settings),
        (None, Some(c)) => (c.hand_box, BoxSource::Calibration),
        (None, None) => (DEFAULT_BOX, BoxSource::Default),
    }
}

/// The pinch model in use: the calibration's if it was measured in the build's space.
pub fn resolve_pinch(calibration: Option<&Calibration>) -> (PinchModel, bool) {
    let default = PinchModel::DEFAULT;
    match calibration.and_then(|c| c.pinch_model(default.space)) {
        Some(model) => (model, true),
        None => (default, false),
    }
}

/// Mean and population standard deviation.
pub fn mean_stddev(values: &[f32]) -> Option<(f32, f32)> {
    if values.is_empty() {
        return None;
    }
    let n = values.len() as f32;
    let mean = values.iter().sum::<f32>() / n;
    let var = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n;
    Some((mean, var.sqrt()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Samples {
        Samples {
            left: 0.22,
            right: 0.78,
            top: 0.25,
            bottom: 0.70,
            pinch_open: 1.1,
            pinch_closed: 0.12,
            space: PinchSpace::Local,
        }
    }

    #[test]
    fn four_edges_make_the_box() {
        let c = Calibration::from_samples(samples(), 7).unwrap();
        assert_eq!(c.hand_box, [[0.22, 0.25], [0.78, 0.70]]);
        assert_eq!(c.pinch.open_hu, 1.1);
        assert_eq!(c.pinch.space, Space::Local);
    }

    #[test]
    fn a_small_box_or_close_pinch_distances_are_rejected() {
        let narrow = Samples {
            right: 0.32,
            ..samples()
        };
        assert!(matches!(
            Calibration::from_samples(narrow, 0),
            Err(Rejected::Narrow(_))
        ));
        let short = Samples {
            bottom: 0.3,
            ..samples()
        };
        assert!(matches!(
            Calibration::from_samples(short, 0),
            Err(Rejected::Short(_))
        ));
        // Left and right swapped (reached the wrong way) is a negative width.
        let swapped = Samples {
            left: 0.78,
            right: 0.22,
            ..samples()
        };
        assert!(matches!(
            Calibration::from_samples(swapped, 0),
            Err(Rejected::Narrow(_))
        ));
        let pinch = Samples {
            pinch_open: 0.3,
            pinch_closed: 0.2,
            ..samples()
        };
        assert!(matches!(
            Calibration::from_samples(pinch, 0),
            Err(Rejected::Pinch(_))
        ));
    }

    #[test]
    fn the_file_round_trips_strictly() {
        let c = Calibration::from_samples(samples(), 1_763_600_000).unwrap();
        let path = Path::new("calibration.yaml");
        assert_eq!(Calibration::parse(&c.to_yaml(), path).unwrap(), c);
        assert!(Calibration::parse("version: 3\n", path).is_err());
        let old = c.to_yaml().replace("version: 2", "version: 1");
        let err = Calibration::parse(&old, path).unwrap_err().to_string();
        assert!(err.contains("calibrate"), "{err}");
        let text = c.to_yaml().replace("version: 2", "version: 2\nextra: 1");
        assert!(Calibration::parse(&text, path).is_err());

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state/calibration.yaml");
        assert_eq!(Calibration::load(&file).unwrap(), None);
        c.save(&file).unwrap();
        assert_eq!(Calibration::load(&file).unwrap(), Some(c));
    }

    #[test]
    fn handos_yaml_wins_then_the_calibration_then_the_default() {
        let c = Calibration::from_samples(samples(), 0).unwrap();
        let yaml = [[0.1, 0.1], [0.9, 0.9]];
        assert_eq!(
            resolve_box(Some(yaml), Some(&c)),
            (yaml, BoxSource::Settings)
        );
        assert_eq!(
            resolve_box(None, Some(&c)),
            (c.hand_box, BoxSource::Calibration)
        );
        assert_eq!(resolve_box(None, None), (DEFAULT_BOX, BoxSource::Default));
    }

    #[test]
    fn the_calibrated_pinch_is_used_only_in_its_own_space() {
        let c = Calibration::from_samples(samples(), 0).unwrap();
        let (model, calibrated) = resolve_pinch(Some(&c));
        assert!(calibrated);
        assert_eq!((model.open_hu, model.closed_hu), (1.1, 0.12));
        let world = Calibration {
            pinch: Pinch {
                space: Space::World,
                ..c.pinch
            },
            ..c
        };
        assert_eq!(resolve_pinch(Some(&world)), (PinchModel::DEFAULT, false));
    }

    #[test]
    fn the_strength_formula_equals_b5_at_the_spec_anchors() {
        let spec = PinchModel {
            space: PinchSpace::World,
            open_hu: 0.60,
            closed_hu: 0.20,
        };
        for d in [0.0, 0.2, 0.3, 0.45, 0.6, 1.0] {
            assert!(
                (spec.strength(d) - handos_hands::features::pinch_strength(d)).abs() < 1e-6,
                "{d}"
            );
        }
    }

    #[test]
    fn mean_and_stddev() {
        assert_eq!(mean_stddev(&[]), None);
        let (m, s) = mean_stddev(&[1.0, 3.0]).unwrap();
        assert_eq!((m, s), (2.0, 1.0));
    }
}

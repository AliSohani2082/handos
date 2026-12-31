//! The host as `handos.yaml`, `calibration.yaml` and `layout.yaml` configure it.

use handos_host::{Config, Target};

use crate::{
    calibration::{BoxSource, Calibration, resolve_box, resolve_pinch},
    layout::Arrangement,
    settings::Settings,
};

/// Where the configured box and pinch came from, for `handos status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sources {
    pub mapping_box: BoxSource,
    pub pinch_calibrated: bool,
    /// A saved arrangement is in use.
    pub arranged: bool,
}

/// An explicit `mapping.target` wins; otherwise a saved arrangement means `all-outputs`.
pub fn configure(
    settings: &Settings,
    calibration: Option<&Calibration>,
    arrangement: Option<&Arrangement>,
) -> (Config, Sources) {
    let target = settings.mapping.target.clone();
    let target = target.unwrap_or(match arrangement {
        Some(_) => Target::AllOutputs,
        None => Target::ActiveOutput,
    });
    let (mapping_box, box_source) = resolve_box(settings.mapping.hand_box, calibration);
    let (pinch, pinch_calibrated) = resolve_pinch(calibration);
    let [width, height] = settings.tracker.resolution;
    let sources = Sources {
        mapping_box: box_source,
        pinch_calibrated,
        arranged: arrangement.is_some() && target == Target::AllOutputs,
    };
    let config = Config {
        pointer_hand: settings.pointer.hand.into(),
        mapping_box,
        hand_scale: settings.mapping.hand_scale,
        camera_aspect: width as f32 / height.max(1) as f32,
        pinch,
        target,
        arrangement: arrangement.cloned(),
        skeleton: settings.overlay.skeleton,
        filter: settings.tracker.filter.into(),
        filter_world: settings.tracker.filter_world.into(),
    };
    (config, sources)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::layout::Screen;

    #[test]
    fn an_arrangement_means_all_outputs_unless_a_target_is_set() {
        let arrangement = Arrangement::new(vec![Screen {
            name: "eDP-1".into(),
            x: 0.0,
            y: 0.0,
            width: 310.0,
            height: 174.0,
        }]);
        let target = |yaml: &str, arrangement| {
            let settings = Settings::parse(yaml, Path::new("handos.yaml")).unwrap();
            let (config, sources) = configure(&settings, None, arrangement);
            (config.target, sources.arranged)
        };
        assert_eq!(target("", None), (Target::ActiveOutput, false));
        assert_eq!(target("", Some(&arrangement)), (Target::AllOutputs, true));
        assert_eq!(
            target("mapping: {target: active-output}", Some(&arrangement)),
            (Target::ActiveOutput, false)
        );
        let (config, _) = configure(&Settings::default(), None, None);
        assert_eq!(config.camera_aspect, 4.0 / 3.0);
        assert_eq!(config.hand_scale, 0.6);
    }
}

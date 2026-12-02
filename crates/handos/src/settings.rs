//! `handos.yaml`, the M1 subset (Task D1).
//!
//! Parsing is strict: unknown keys, YAML 1.1 booleans (`yes`/`no`), duplicate keys, anchors,
//! merge keys and custom tags are all errors, so a typo is never silently ignored. Keys that
//! belong to later milestones are rejected with a message naming the milestone.

use std::{
    fmt, io,
    path::{Path, PathBuf},
};

use handos_hands::{Role, one_euro};
use serde::{Deserialize, Deserializer, de};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("{path}:\n{message}")]
    Parse { path: PathBuf, message: String },
    #[error("{path}: {message}")]
    Invalid { path: PathBuf, message: String },
}

/// The parser options every handOs YAML file is read with.
pub fn yaml_options() -> serde_saphyr::Options {
    serde_saphyr::options! {
        strict_booleans: true,
        reject_unsupported_tags: true,
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
        merge_keys: serde_saphyr::MergeKeyPolicy::Error,
        budget: serde_saphyr::budget! { max_anchors: 0 },
    }
}

/// Parses `text` strictly; `path` only labels errors.
pub fn parse_yaml<T: de::DeserializeOwned>(text: &str, path: &Path) -> Result<T, ConfigError> {
    serde_saphyr::from_str_with_options(text, yaml_options()).map_err(|err| ConfigError::Parse {
        path: path.to_owned(),
        message: err.to_string(),
    })
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    pub tracker: TrackerSettings,
    pub overlay: OverlaySettings,
    pub mapping: MappingSettings,
    pub pointer: PointerSettings,
    pub clutch: ClutchSettings,
    pub control: ControlSettings,
    #[serde(deserialize_with = "later::<M2Limits, _>")]
    limits: Option<()>,
    #[serde(deserialize_with = "later::<M2Permissions, _>")]
    permissions: Option<()>,
    #[serde(deserialize_with = "later::<M4Providers, _>")]
    providers: Option<()>,
    #[serde(deserialize_with = "later::<M5Packages, _>")]
    packages: Option<()>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TrackerSettings {
    /// Program and arguments; the daemon appends `--socket`, `--camera`, `--width`,
    /// `--height` and `--fps`.
    pub command: Vec<String>,
    pub camera: String,
    pub resolution: [u32; 2],
    pub fps: f32,
    pub idle_fps: f32,
    pub filter: Filter,
    pub filter_world: Filter,
}

impl Default for TrackerSettings {
    fn default() -> Self {
        Self {
            // Installed with `uv tool install ./trackers/mediapipe-py`.
            command: vec!["handos-tracker-mp".into()],
            camera: "/dev/video0".into(),
            resolution: [640, 480],
            fps: 30.0,
            idle_fps: 5.0,
            filter: Filter::from(one_euro::IMAGE),
            filter_world: Filter::from(one_euro::WORLD),
        }
    }
}

/// One Euro parameters. The defaults are the values measured on the spike recordings.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub min_cutoff: f32,
    pub beta: f32,
    pub d_cutoff: f32,
}

impl From<one_euro::Params> for Filter {
    fn from(p: one_euro::Params) -> Self {
        Self {
            min_cutoff: p.min_cutoff,
            beta: p.beta,
            d_cutoff: p.d_cutoff,
        }
    }
}

impl From<Filter> for one_euro::Params {
    fn from(f: Filter) -> Self {
        Self {
            min_cutoff: f.min_cutoff,
            beta: f.beta,
            d_cutoff: f.d_cutoff,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct OverlaySettings {
    pub outputs: Outputs,
    pub skeleton: bool,
    pub vulkan_driver: Option<PathBuf>,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self {
            outputs: Outputs::All,
            skeleton: true,
            vulkan_driver: None,
        }
    }
}

/// `all`, or a list of connector names.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Outputs {
    #[default]
    All,
    Named(Vec<String>),
}

impl<'de> Deserialize<'de> for Outputs {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Outputs;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("`all` or a list of output names such as [eDP-1]")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Outputs, E> {
                if v == "all" {
                    Ok(Outputs::All)
                } else {
                    Err(E::invalid_value(de::Unexpected::Str(v), &self))
                }
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Outputs, A::Error> {
                let mut names = Vec::new();
                while let Some(name) = seq.next_element::<String>()? {
                    names.push(name);
                }
                Ok(Outputs::Named(names))
            }
        }
        d.deserialize_any(Visitor)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MappingSettings {
    /// Unset: `all-outputs` if `handos layout` saved an arrangement, else `active-output`.
    pub target: Option<Target>,
    /// The hand box, `[[left, top], [right, bottom]]` in mirrored image coordinates. Set here,
    /// it wins over `calibration.yaml`.
    #[serde(rename = "box")]
    pub hand_box: Option<[[f32; 2]; 2]>,
    pub hand_scale: f32,
}

impl Default for MappingSettings {
    fn default() -> Self {
        Self {
            target: None,
            hand_box: None,
            hand_scale: 0.6,
        }
    }
}

/// `active-output` (focused at wake), `all-outputs` (the layout's bounding box) or a name.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Target {
    #[default]
    ActiveOutput,
    AllOutputs,
    Named(String),
}

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Ok(match name.as_str() {
            "active-output" => Self::ActiveOutput,
            "all-outputs" => Self::AllOutputs,
            "" => return Err(de::Error::custom("mapping.target must not be empty")),
            _ => Self::Named(name),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PointerSettings {
    pub hand: Hand,
    pub scroll_gain: f32,
}

impl Default for PointerSettings {
    fn default() -> Self {
        Self {
            hand: Hand::Right,
            scroll_gain: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hand {
    Left,
    #[default]
    Right,
}

impl From<Hand> for Role {
    fn from(hand: Hand) -> Self {
        match hand {
            Hand::Left => Role::Left,
            Hand::Right => Role::Right,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ClutchSettings {
    pub wake: Wake,
}

/// How handOs wakes. The control socket (`handos toggle`, `handos wake`, the hotkey) always
/// works; `hotkey` additionally turns the gesture off and releases the camera while asleep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wake {
    Gesture,
    Hotkey,
    #[default]
    Both,
}

impl Wake {
    pub fn by_gesture(self) -> bool {
        self != Self::Hotkey
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ControlSettings {
    /// Accepted for forward compatibility; `eval` arrives with scripting in M2.
    pub eval: bool,
}

trait Milestone {
    const KEY: &'static str;
    const WHEN: &'static str;
}
struct M2Limits;
impl Milestone for M2Limits {
    const KEY: &'static str = "limits";
    const WHEN: &'static str = "M2 (scripting)";
}
struct M2Permissions;
impl Milestone for M2Permissions {
    const KEY: &'static str = "permissions";
    const WHEN: &'static str = "M2 (scripting)";
}
struct M4Providers;
impl Milestone for M4Providers {
    const KEY: &'static str = "providers";
    const WHEN: &'static str = "M4 (flows and providers)";
}
struct M5Packages;
impl Milestone for M5Packages {
    const KEY: &'static str = "packages";
    const WHEN: &'static str = "M5 (packages)";
}

fn later<'de, M: Milestone, D: Deserializer<'de>>(_: D) -> Result<Option<()>, D::Error> {
    Err(de::Error::custom(format!(
        "`{}` is not supported yet: it arrives in {}; remove it from handos.yaml",
        M::KEY,
        M::WHEN
    )))
}

impl Settings {
    /// `~/.config/handos/handos.yaml` (honours `XDG_CONFIG_HOME`).
    pub fn default_path() -> Option<PathBuf> {
        crate::paths::config_dir().map(|dir| dir.join("handos.yaml"))
    }

    /// Reads `path`; a missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text, path),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, ConfigError> {
        // An empty file is a null document: the defaults.
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let settings: Self = parse_yaml(text, path)?;
        settings
            .validate()
            .map_err(|message| ConfigError::Invalid {
                path: path.to_owned(),
                message,
            })?;
        Ok(settings)
    }

    fn validate(&self) -> Result<(), String> {
        let t = &self.tracker;
        if t.command.first().is_none_or(String::is_empty) {
            return Err("tracker.command must name a program".into());
        }
        if !(t.fps > 0.0 && t.fps <= 30.0) {
            return Err(format!("tracker.fps must be in (0, 30], got {}", t.fps));
        }
        if !(t.idle_fps > 0.0 && t.idle_fps <= t.fps) {
            return Err(format!(
                "tracker.idle_fps must be in (0, tracker.fps], got {}",
                t.idle_fps
            ));
        }
        if t.resolution.contains(&0) {
            return Err("tracker.resolution must be [width, height], both > 0".into());
        }
        for (name, f) in [("filter", t.filter), ("filter_world", t.filter_world)] {
            if !(f.min_cutoff > 0.0
                && f.beta >= 0.0
                && f.d_cutoff > 0.0
                && [f.min_cutoff, f.beta, f.d_cutoff]
                    .iter()
                    .all(|v| v.is_finite()))
            {
                return Err(format!(
                    "tracker.{name}: min_cutoff and d_cutoff must be > 0, beta >= 0"
                ));
            }
        }
        if let Outputs::Named(names) = &self.overlay.outputs
            && names.is_empty()
        {
            return Err("overlay.outputs: list at least one output, or use `all`".into());
        }
        if let Some(b) = self.mapping.hand_box {
            check_box(b).map_err(|e| format!("mapping.box: {e}"))?;
        }
        let k = self.mapping.hand_scale;
        if !(k > 0.0 && k <= 4.0) {
            return Err(format!("mapping.hand_scale must be in (0, 4], got {k}"));
        }
        let g = self.pointer.scroll_gain;
        if !(g.is_finite() && g != 0.0 && g.abs() <= 20.0) {
            return Err(format!(
                "pointer.scroll_gain must be non-zero and within ±20, got {g}"
            ));
        }
        Ok(())
    }
}

/// A hand box must lie in the image (0–1) with min < max on both axes.
pub fn check_box([[x0, y0], [x1, y1]]: [[f32; 2]; 2]) -> Result<(), String> {
    let inside = |v: f32| (0.0..=1.0).contains(&v);
    if ![x0, y0, x1, y1].into_iter().all(inside) {
        return Err("every corner must be within 0..1".into());
    }
    if x0 >= x1 || y0 >= y1 {
        return Err(
            "expected [[left, top], [right, bottom]] with left < right, top < bottom".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Settings, ConfigError> {
        Settings::parse(text, Path::new("handos.yaml"))
    }

    fn error(text: &str) -> String {
        parse(text).expect_err("should be rejected").to_string()
    }

    #[test]
    fn an_empty_or_missing_file_gives_the_defaults() {
        assert_eq!(parse("").unwrap(), Settings::default());
        assert_eq!(parse("# nothing yet\n").unwrap(), Settings::default());
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(&dir.path().join("missing.yaml")).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn defaults_are_the_measured_filters_and_the_mediapipe_tracker() {
        let s = Settings::default();
        assert_eq!(s.tracker.command, ["handos-tracker-mp"]);
        assert_eq!(s.tracker.filter.beta, 8.0);
        assert_eq!(s.tracker.filter_world.beta, 15.0);
        assert_eq!(s.pointer.hand, Hand::Right);
        assert_eq!(s.clutch.wake, Wake::Both);
    }

    #[test]
    fn a_full_file_parses() {
        let s = parse(
            "tracker:\n  command: [uv, run, handos-tracker-mp]\n  camera: /dev/video2\n  fps: 24\n  \
             filter: {min_cutoff: 1.0, beta: 4.0, d_cutoff: 1.0}\n\
             overlay:\n  outputs: [eDP-1]\n  skeleton: false\n  vulkan_driver: /usr/share/vulkan/icd.d/intel_icd.json\n\
             mapping:\n  target: HDMI-A-1\n  box: [[0.2, 0.2], [0.8, 0.9]]\n  hand_scale: 1.0\n\
             pointer:\n  hand: left\n  scroll_gain: 2.5\n\
             clutch:\n  wake: hotkey\n\
             control:\n  eval: false\n",
        )
        .unwrap();
        assert_eq!(s.tracker.command, ["uv", "run", "handos-tracker-mp"]);
        assert_eq!(s.tracker.idle_fps, 5.0, "unset keys keep their defaults");
        assert_eq!(s.overlay.outputs, Outputs::Named(vec!["eDP-1".into()]));
        assert!(!s.overlay.skeleton);
        assert_eq!(s.mapping.target, Some(Target::Named("HDMI-A-1".into())));
        assert_eq!(s.mapping.hand_box, Some([[0.2, 0.2], [0.8, 0.9]]));
        assert_eq!(s.pointer.hand, Hand::Left);
        assert_eq!(s.clutch.wake, Wake::Hotkey);
        assert_eq!(
            parse("mapping: {target: all-outputs}")
                .unwrap()
                .mapping
                .target,
            Some(Target::AllOutputs)
        );
        assert_eq!(
            parse("overlay: {outputs: all}").unwrap().overlay.outputs,
            Outputs::All
        );
    }

    #[test]
    fn an_unknown_key_is_an_error_with_a_snippet() {
        let message = error("pointer:\n  hand: right\n  scrol_gain: 2\n");
        assert!(message.contains("scrol_gain"), "{message}");
        assert!(message.contains("handos.yaml"), "{message}");
        // The snippet quotes the offending line.
        assert!(message.contains("scrol_gain: 2"), "{message}");
    }

    #[test]
    fn yaml_one_one_booleans_and_unknown_variants_are_errors() {
        assert!(error("overlay:\n  skeleton: yes\n").contains("skeleton"));
        assert!(error("clutch:\n  wake: no\n").contains("wake"));
    }

    #[test]
    fn anchors_merge_keys_duplicates_and_tags_are_errors() {
        error("pointer: &p\n  hand: right\nclutch: *p\n");
        error("base: &b {hand: left}\npointer:\n  <<: *b\n");
        error("pointer:\n  hand: right\n  hand: left\n");
        error("pointer:\n  hand: !custom right\n");
    }

    #[test]
    fn later_milestone_keys_name_their_milestone() {
        assert!(error("limits: {memory_mb: 64}\n").contains("M2"));
        assert!(error("providers: []\n").contains("M4"));
        assert!(error("packages: []\n").contains("M5"));
    }

    #[test]
    fn values_out_of_range_are_errors() {
        assert!(error("mapping:\n  box: [[0.8, 0.2], [0.2, 0.8]]\n").contains("mapping.box"));
        assert!(error("mapping:\n  box: [[0.0, 0.0], [1.5, 1.0]]\n").contains("mapping.box"));
        assert!(error("tracker:\n  fps: 0\n").contains("tracker.fps"));
        assert!(error("tracker:\n  idle_fps: 40\n").contains("idle_fps"));
        assert!(error("tracker:\n  command: []\n").contains("tracker.command"));
        assert!(error("pointer:\n  scroll_gain: 0\n").contains("scroll_gain"));
        assert!(error("overlay:\n  outputs: []\n").contains("overlay.outputs"));
        assert!(error("overlay:\n  outputs: some\n").contains("outputs"));
    }
}

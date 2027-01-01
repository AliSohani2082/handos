//! The settings the daemon and the command line read from `handos.yaml`.
//!
//! Parsing is strict: unknown keys, YAML 1.1 booleans (`yes`/`no`), duplicate keys, anchors,
//! merge keys and custom tags are all errors, so a typo is never silently ignored.

use std::{
    collections::BTreeMap,
    fmt, io,
    path::{Path, PathBuf},
    time::Duration,
};

use handos_hands::{Role, one_euro};
use handos_host::Target;
use serde::{Deserialize, Deserializer, de};

use crate::paths;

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
    pub limits: LimitSettings,
    pub permissions: PermissionSettings,
    pub audio: AudioSettings,
    pub providers: BTreeMap<String, ProviderSettings>,
    /// Read in the order written, which is also the order scripts load.
    #[serde(deserialize_with = "ordered_packages")]
    pub packages: Vec<(String, PackageSettings)>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TrackerSettings {
    /// Program and arguments; the daemon appends `--socket`, `--camera`, `--width`,
    /// `--height` and `--fps`. Unset, it is the first of [`TRACKERS`] that is installed.
    pub command: Option<Vec<String>>,
    pub camera: String,
    pub resolution: [u32; 2],
    pub fps: f32,
    pub idle_fps: f32,
    pub filter: Filter,
    pub filter_world: Filter,
}

/// The trackers that come with handOs. They find the same hands; the one around MediaPipe needs Python,
/// eight times the memory and more time.
pub const TRACKERS: [&str; 2] = ["handos-tracker", "handos-tracker-mp"];

impl TrackerSettings {
    /// The program to start, and its first arguments.
    pub fn program(&self) -> Vec<String> {
        self.command.clone().unwrap_or_else(|| {
            let installed = TRACKERS
                .into_iter()
                .find(|name| paths::which(name).is_some());
            vec![installed.unwrap_or(TRACKERS[0]).into()]
        })
    }
}

impl Default for TrackerSettings {
    fn default() -> Self {
        Self {
            command: None,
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

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ControlSettings {
    /// Allow scripts.eval from the user's control socket.
    pub eval: bool,
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self { eval: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LimitSettings {
    pub vm_memory_mib: usize,
    pub turn_soft_ms: f32,
    pub turn_hard_ms: f32,
}

impl Default for LimitSettings {
    fn default() -> Self {
        Self {
            vm_memory_mib: 64,
            turn_soft_ms: 2.0,
            turn_hard_ms: 50.0,
        }
    }
}

macro_rules! permissions {
    ($($field:ident: $family:literal = $default:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
        #[serde(deny_unknown_fields, default)]
        pub struct PermissionSettings {
            $(pub $field: bool,)+
        }

        impl Default for PermissionSettings {
            fn default() -> Self {
                Self { $($field: $default,)+ }
            }
        }

        impl PermissionSettings {
            fn ceilings(self) -> handos_script::Ceilings {
                handos_script::Ceilings::deny(
                    [$(($family, self.$field)),+]
                        .into_iter()
                        .filter_map(|(family, enabled)| (!enabled).then_some(family)),
                )
            }
        }
    };
}

permissions! {
    input_pointer: "input.pointer" = true,
    input_keyboard: "input.keyboard" = true,
    clipboard_read: "clipboard.read" = true,
    clipboard_write: "clipboard.write" = true,
    screen_capture: "screen.capture" = true,
    windows_read: "windows.read" = true,
    windows_focus: "windows.focus" = true,
    audio_record: "audio.record" = true,
    audio_play: "audio.play" = true,
    control: "control" = true,
    net: "net" = true,
    provider: "provider" = true,
    secret: "secret" = true,
    fs_read: "fs.read" = true,
    process_spawn: "process.spawn" = false,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AudioSettings {
    pub max_seconds: u64,
    pub sound: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            max_seconds: 60,
            sound: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderSettings {
    pub command: Vec<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackageSettings {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

fn ordered_packages<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<(String, PackageSettings)>, D::Error> {
    struct Visitor;
    impl<'de> de::Visitor<'de> for Visitor {
        type Value = Vec<(String, PackageSettings)>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a mapping of package names to settings")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut packages = Vec::new();
            while let Some(entry) = map.next_entry()? {
                packages.push(entry);
            }
            Ok(packages)
        }
    }
    d.deserialize_map(Visitor)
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

    pub fn limits(&self) -> handos_script::Limits {
        handos_script::Limits {
            memory: self.limits.vm_memory_mib << 20,
            soft_ms: self.limits.turn_soft_ms,
            hard_ms: self.limits.turn_hard_ms,
        }
    }

    pub fn ceilings(&self) -> handos_script::Ceilings {
        self.permissions.ceilings()
    }

    pub fn services(&self, paths: &crate::paths::Paths) -> handos_services::Config {
        handos_services::Config {
            store_dir: paths.state_dir.join("store"),
            blob_dir: paths.runtime_dir.join("blobs"),
            secrets_file: paths.config_dir.join("secrets.yaml"),
            providers: self
                .providers
                .iter()
                .map(|(name, provider)| {
                    (
                        name.clone(),
                        handos_services::Provider {
                            command: provider.command.clone(),
                            secrets: provider.secrets.clone(),
                        },
                    )
                })
                .collect(),
            audio_max: Duration::from_secs(self.audio.max_seconds),
            sound: self.audio.sound,
        }
    }

    /// The settings scripts read as `h.config`.
    pub fn script_config(&self) -> serde_json::Value {
        let hand = match self.pointer.hand {
            Hand::Left => "left",
            Hand::Right => "right",
        };
        let wake = match self.clutch.wake {
            Wake::Gesture => "gesture",
            Wake::Hotkey => "hotkey",
            Wake::Both => "both",
        };
        serde_json::json!({
            "pointer": { "hand": hand, "scroll_gain": f64::from(self.pointer.scroll_gain) },
            "clutch": { "wake": wake },
        })
    }

    pub fn package(&self, name: &str) -> Option<&PackageSettings> {
        self.packages
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, config)| config)
    }

    fn validate(&self) -> Result<(), String> {
        let t = &self.tracker;
        if (t.command.as_ref()).is_some_and(|command| command.first().is_none_or(String::is_empty))
        {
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
        let limits = self.limits;
        if !(8..=1024).contains(&limits.vm_memory_mib) {
            return Err("limits.vm_memory_mib must be in 8..=1024".into());
        }
        if !(limits.turn_soft_ms > 0.0
            && limits.turn_soft_ms <= limits.turn_hard_ms
            && limits.turn_hard_ms <= 1000.0)
        {
            return Err("limits must have 0 < turn_soft_ms <= turn_hard_ms <= 1000".into());
        }
        if !(1..=3600).contains(&self.audio.max_seconds) {
            return Err("audio.max_seconds must be in 1..=3600".into());
        }
        for (name, provider) in &self.providers {
            if provider.command.first().is_none_or(String::is_empty) {
                return Err(format!("providers.{name}.command must name a program"));
            }
        }
        for (name, package) in &self.packages {
            if !crate::packages::valid_name(name) {
                return Err(format!(
                    "packages: invalid package name {name:?} (use 1–64 lowercase letters, digits or hyphens; init is reserved)"
                ));
            }
            if package.source.is_empty() {
                return Err(format!("packages.{name}.source must not be empty"));
            }
            if let Some(cap) = package
                .allow
                .iter()
                .find(|cap| !handos_script::caps::is_known(cap))
            {
                return Err(format!("packages.{name}.allow: unknown capability {cap:?}"));
            }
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
        assert_eq!(
            parse("tracker: {command: null}").unwrap(),
            Settings::default()
        );
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(&dir.path().join("missing.yaml")).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn defaults_are_the_measured_filters_and_a_tracker_that_is_installed() {
        let s = Settings::default();
        assert_eq!(s.tracker.command, None);
        assert!(TRACKERS.contains(&s.tracker.program()[0].as_str()));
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
        assert_eq!(s.tracker.program(), ["uv", "run", "handos-tracker-mp"]);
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
    fn scripting_settings_keep_package_order_and_defaults() {
        let s = parse("packages: { zed: {source: z}, abe: {source: a, enabled: false} }").unwrap();
        assert_eq!(
            s.packages
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["zed", "abe"]
        );
        assert_eq!(s.limits(), handos_script::Limits::default());
        assert!(s.control.eval);
        assert!(s.ceilings().allows("audio.play"));
        assert!(!s.ceilings().allows("process.spawn:notify-send"));
        assert!(s.package("zed").unwrap().enabled);
        assert!(!s.package("abe").unwrap().enabled);
        assert!(error("limits: {memory_mb: 64}").contains("memory_mb"));
        assert!(error("limits: {vm_memory_mib: 7}").contains("vm_memory_mib"));
        assert!(error("limits: {turn_soft_ms: 5, turn_hard_ms: 1}").contains("turn_hard_ms"));
        assert!(error("audio: {max_seconds: 0}").contains("max_seconds"));
        assert!(error("providers: {stt: {command: []}}").contains("providers.stt.command"));
        assert!(error("packages: {a: {source: x}, a: {source: y}}").contains("duplicate"));
    }

    #[test]
    fn scripts_see_the_pointer_and_clutch_settings() {
        let s = parse("pointer: {hand: left, scroll_gain: -2}\nclutch: {wake: hotkey}").unwrap();
        assert_eq!(
            s.script_config(),
            serde_json::json!({
                "pointer": {"hand": "left", "scroll_gain": -2.0},
                "clutch": {"wake": "hotkey"},
            })
        );
        assert_eq!(
            Settings::default().script_config()["pointer"]["hand"],
            "right"
        );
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

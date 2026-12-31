//! One HandFrame through M1: condition → clutch → pointer, then input and overlay (Task C7).
//!
//! Pure logic over the `Overlay`/`Input` traits, so the daemon, trace replay and tests share it.

use handos_gesture::{
    aim::Aim,
    clutch::{Clutch, Mode},
    mapping::Mapping,
    pointer::{self, Pointer, PointerCmd},
};
use handos_hands::{
    Conditioner, HandState, Hands, Quality, Role,
    features::{Finger, PinchModel, hu_screen, pinch_with},
    one_euro,
    predict::predict,
};
use handos_platform::{
    Button, Desktop, DisplayList, Input, OutputId, OutputInfo, Overlay, PlatformError, Prim, System,
};
use handos_proto::HandFrame;
use handos_render::{Style, skeleton};

use crate::{
    calibration::{BoxSource, Calibration, resolve_box, resolve_pinch},
    layout::{Arrangement, Plane},
    settings::{Settings, Target},
    widget::{PinchView, widget},
};

/// The hand box (palm centre, mirrored image coordinates) until settings (D1) and calibration
/// (D7) supply one: a palm centre rarely gets closer than this to the frame edges.
pub const DEFAULT_BOX: [[f32; 2]; 2] = [[0.15, 0.15], [0.85, 0.85]];
/// Skeletons are drawn where the hand will be when the frame reaches the screen.
const PREDICT_US: u64 = 8_000;
/// Without a hand for this long, the tracker drops to its idle rate.
const IDLE_AFTER_US: u64 = 3_000_000;
/// Faster palms keep the tracker at full rate, in hand units per second.
const FAST_HU_PER_S: f32 = 0.5;
const PALM: [usize; 5] = [0, 5, 9, 13, 17];
const MODE_DOT: [f32; 4] = [0.2, 0.9, 0.4, 0.95];
/// The pseudo-output id of `mapping.target: all-outputs`: the layout's bounding box. Moves to it
/// are resolved to the real output under the point before they reach `Input`.
pub const LAYOUT: OutputId = OutputId(u32::MAX);

#[derive(Clone, Debug)]
pub struct Config {
    pub pointer_hand: Role,
    pub scroll_gain: f32,
    pub mapping_box: [[f32; 2]; 2],
    /// The hand's size on screen: 1.0 draws it as big as it is in the camera picture scaled
    /// to the output's height.
    pub hand_scale: f32,
    /// Camera width over height: keeps the drawn hand in proportion.
    pub camera_aspect: f32,
    pub pinch: PinchModel,
    pub target: Target,
    /// Where the monitors are on the desk (`handos layout`), for the `all-outputs` target.
    /// Without it, `all-outputs` follows the compositor's layout.
    pub arrangement: Option<Arrangement>,
    /// Draw the hand skeletons (`overlay.skeleton`); the mode dot is drawn either way.
    pub skeleton: bool,
    /// The open palm wakes (`clutch.wake` is not `hotkey`).
    pub gesture_wake: bool,
    pub filter: one_euro::Params,
    pub filter_world: one_euro::Params,
    pub style: Style,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pointer_hand: Role::Right,
            scroll_gain: 1.0,
            mapping_box: DEFAULT_BOX,
            hand_scale: 0.6,
            camera_aspect: 4.0 / 3.0,
            pinch: PinchModel::DEFAULT,
            target: Target::ActiveOutput,
            arrangement: None,
            skeleton: true,
            gesture_wake: true,
            filter: one_euro::IMAGE,
            filter_world: one_euro::WORLD,
            style: Style::overlay(),
        }
    }
}

/// Where the configured box and pinch came from, for `handos status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sources {
    pub mapping_box: BoxSource,
    pub pinch_calibrated: bool,
    /// A saved arrangement is in use.
    pub arranged: bool,
}

impl Config {
    /// The pipeline as `handos.yaml`, `calibration.yaml` and `layout.yaml` configure it. An
    /// explicit `mapping.target` wins; otherwise a saved arrangement means `all-outputs`.
    pub fn from_settings(
        settings: &Settings,
        calibration: Option<&Calibration>,
        arrangement: Option<&Arrangement>,
    ) -> (Self, Sources) {
        let target = settings
            .mapping
            .target
            .clone()
            .unwrap_or(if arrangement.is_some() {
                Target::AllOutputs
            } else {
                Target::ActiveOutput
            });
        let arranged = arrangement.is_some() && target == Target::AllOutputs;
        let (mapping_box, box_source) = resolve_box(settings.mapping.hand_box, calibration);
        let (pinch, pinch_calibrated) = resolve_pinch(calibration);
        let config = Self {
            pointer_hand: settings.pointer.hand.into(),
            scroll_gain: settings.pointer.scroll_gain,
            mapping_box,
            hand_scale: settings.mapping.hand_scale,
            camera_aspect: settings.tracker.resolution[0] as f32
                / settings.tracker.resolution[1].max(1) as f32,
            pinch,
            target,
            arrangement: arrangement.cloned(),
            skeleton: settings.overlay.skeleton,
            gesture_wake: settings.clutch.wake.by_gesture(),
            filter: settings.tracker.filter.into(),
            filter_world: settings.tracker.filter_world.into(),
            style: Style::overlay(),
        };
        (
            config,
            Sources {
                mapping_box: box_source,
                pinch_calibrated,
                arranged,
            },
        )
    }
}

/// The tracker rate the pipeline wants (the daemon turns it into a `set` message).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rate {
    Active { fps: u8 },
    Idle,
}

#[derive(Debug)]
pub struct Step {
    pub mode_changed: Option<Mode>,
    pub rate: Rate,
    /// A display list went to the overlay this frame.
    pub drew: bool,
}

pub struct Pipeline {
    config: Config,
    conditioner: Conditioner,
    clutch: Clutch,
    pointer: Pointer,
    target: Option<OutputInfo>,
    drawn: Vec<OutputId>,
    last_hand_us: Option<u64>,
    warned_draw: bool,
    /// Off while calibrating: hands are still conditioned, but the clutch, pointer and drawing
    /// stand still.
    gestures: bool,
    /// The plane `all-outputs` maps onto this frame.
    plane: Option<Plane>,
    /// Aim points for drawing each hand (left, right).
    aims: [Aim; 2],
}

impl Pipeline {
    pub fn new(config: Config) -> Self {
        Self {
            conditioner: Conditioner::new(config.filter, config.filter_world)
                .with_aspect(config.camera_aspect),
            clutch: Clutch::default(),
            pointer: Pointer::new(config.pointer_hand, config.scroll_gain).with_pinch(config.pinch),
            config,
            target: None,
            drawn: Vec::new(),
            last_hand_us: None,
            warned_draw: false,
            gestures: true,
            plane: None,
            aims: [Aim::default(), Aim::default()],
        }
    }

    pub fn mode(&self) -> Mode {
        self.clutch.mode()
    }

    /// Wakes or sleeps from outside the gesture, before any frame (trace replay `--awake`).
    pub fn set_mode(&mut self, mode: Mode, now_us: u64) -> Option<Mode> {
        self.clutch.set_mode(mode, now_us).map(|changed| changed.0)
    }

    /// Wakes or sleeps on a control command. Going to sleep releases buttons and clears the
    /// overlay at once: no frame may come to do it (the tracker can be off while asleep).
    pub fn command(&mut self, mode: Mode, now_us: u64, desktop: &mut dyn Desktop) -> Option<Mode> {
        let changed = self.set_mode(mode, now_us);
        if changed == Some(Mode::Sleep) {
            self.suspend(desktop);
        }
        changed
    }

    pub fn toggle(&mut self, now_us: u64, desktop: &mut dyn Desktop) -> Option<Mode> {
        let next = match self.mode() {
            Mode::Sleep => Mode::Default,
            Mode::Default => Mode::Sleep,
        };
        self.command(next, now_us, desktop)
    }

    /// Turns gestures off for calibration (and back on after it). While off, frames still
    /// condition the hands for the calibration screens, but the mode stays as it was, the
    /// pointer does nothing and the pipeline draws nothing; turning off releases any held
    /// button and clears what the pipeline drew.
    pub fn set_gestures(&mut self, enabled: bool, desktop: &mut dyn Desktop) {
        if self.gestures && !enabled {
            self.suspend(desktop);
        }
        self.gestures = enabled;
    }

    pub fn gestures(&self) -> bool {
        self.gestures
    }

    /// The conditioned hands as of the last frame (calibration reads the pointer hand).
    pub fn hands(&self) -> &Hands {
        self.conditioner.hands()
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// A new target and arrangement (`layout.reload`); takes effect on the next frame.
    pub fn set_layout(&mut self, target: Target, arrangement: Option<Arrangement>) {
        self.config.target = target;
        self.config.arrangement = arrangement;
        self.target = None;
    }

    /// A new hand box (`calibrate.reload`); takes effect on the next frame.
    pub fn set_box(&mut self, mapping_box: [[f32; 2]; 2]) {
        self.config.mapping_box = mapping_box;
    }

    /// A new pinch model (`calibrate.reload`). A pinch in progress is cancelled first.
    pub fn set_pinch(&mut self, model: PinchModel, input: &mut dyn Input) {
        self.config.pinch = model;
        let update = self.pointer.set_pinch(model);
        send(&update.commands, input, None);
    }

    /// The output the pointer maps to: the focused one at wake time, else the first.
    pub fn target(&self) -> Option<&OutputInfo> {
        self.target.as_ref()
    }

    pub fn on_frame(
        &mut self,
        frame: &HandFrame,
        now_us: u64,
        desktop: &mut dyn Desktop,
        focused: &dyn Fn() -> Option<String>,
    ) -> Step {
        let hands = self.conditioner.update(frame, now_us);
        let asleep_without_gesture = self.clutch.mode() == Mode::Sleep && !self.config.gesture_wake;
        let mode_changed = if asleep_without_gesture || !self.gestures {
            None
        } else {
            self.clutch.update(hands, now_us).map(|changed| changed.0)
        };
        let awake = self.clutch.mode() == Mode::Default && self.gestures;
        let outputs = desktop.outputs();
        self.plane = (self.config.target == Target::AllOutputs)
            .then(|| plane_for(self.config.arrangement.as_ref(), &outputs))
            .flatten();
        if awake {
            let woke = mode_changed == Some(Mode::Default);
            let before = self.target.as_ref().map(|t| t.id);
            self.target = select_target(
                &self.config.target,
                self.target.take(),
                &outputs,
                self.plane.as_ref(),
                woke,
                focused,
            );
            if let Some(target) = &self.target
                && (woke || before != Some(target.id))
            {
                tracing::info!(output = target.name, "pointer output");
            }
        }
        let mapping = self
            .target
            .as_ref()
            .and_then(|target| mapping_for(&self.config, target, self.plane.as_ref()));
        let enabled = self.clutch.pointer_enabled(now_us) && self.gestures;
        let update = self.pointer.update(
            hands.get(self.config.pointer_hand),
            mapping,
            now_us,
            enabled,
        );
        send(&update.commands, desktop, self.plane.as_ref());

        let visible: Vec<&HandState> = [hands.left.as_ref(), hands.right.as_ref()]
            .into_iter()
            .flatten()
            .filter(|hand| hand.quality != Quality::Lost)
            .collect();
        let started = *self.last_hand_us.get_or_insert(now_us);
        if !visible.is_empty() {
            self.last_hand_us = Some(now_us);
        }

        // Where each visible hand points: the pointer hand as the pointer sees it, so the cursor
        // sits on the drawn fingertips.
        let aims: Vec<[f32; 2]> = visible
            .iter()
            .map(|hand| {
                let i = handos_hands::identity::index(hand.role);
                let own = self.aims[i].update(hand, &self.config.pinch);
                if hand.role == self.config.pointer_hand {
                    self.pointer.aim().unwrap_or(own)
                } else {
                    own
                }
            })
            .collect();
        let (mut lists, home) = match (awake, &self.target, mapping) {
            (true, Some(target), Some(mapping)) if !visible.is_empty() => display_lists(
                if self.config.skeleton { &visible } else { &[] },
                &visible,
                &aims,
                mapping,
                target,
                self.plane.as_ref(),
                self.config.style,
                now_us,
            ),
            _ => (Vec::new(), None),
        };
        // The wrist-fixed hands in the corners of the output that carries the mode dot.
        if let Some(home) = home
            && let Some(output) = outputs.iter().find(|o| o.id == home)
        {
            let size = [
                output.logical_rect.width as f32,
                output.logical_rect.height as f32,
            ];
            let mut corner = Vec::new();
            for hand in &visible {
                let Some(local) = handos_hands::local::local(&hand.image, hand.aspect, hand.role)
                else {
                    continue;
                };
                let clicks = hand.role == self.config.pointer_hand;
                let pinches = if clicks {
                    self.pointer
                        .pinches()
                        .map(|(strength, active)| PinchView { strength, active })
                } else {
                    [Finger::Index, Finger::Middle].map(|f| PinchView {
                        strength: pinch_with(hand, f, &self.config.pinch).map(|p| p.strength),
                        active: false,
                    })
                };
                corner.extend(widget(&local, hand.role, pinches, clicks, size));
            }
            match lists.iter_mut().find(|(id, _)| *id == home) {
                Some((_, list)) => list.0.extend(corner),
                None => lists.push((home, DisplayList(corner))),
            }
        }
        let mut shown = Vec::new();
        for (output, list) in &lists {
            match desktop.draw(*output, list) {
                Ok(()) => shown.push(*output),
                Err(err) => warn_once(&mut self.warned_draw, &err),
            }
        }
        for id in self.drawn.drain(..).filter(|id| !shown.contains(id)) {
            desktop.clear(id);
        }
        self.drawn.extend(shown.iter().copied());

        let idle = now_us.saturating_sub(self.last_hand_us.unwrap_or(started)) >= IDLE_AFTER_US;
        let fast =
            self.pointer.is_active() || visible.iter().any(|h| palm_speed(h) > FAST_HU_PER_S);
        Step {
            mode_changed,
            rate: rate(idle, fast),
            drew: !shown.is_empty(),
        }
    }

    /// Releases every pressed button. Call on every shutdown path before input goes away.
    pub fn release(&mut self, input: &mut dyn Input) {
        let update = self.pointer.cancel();
        send(&update.commands, input, None);
    }

    /// Releases buttons, then clears the overlay: for tracker loss and shutdown, when no more
    /// frames will come to do it.
    pub fn suspend(&mut self, desktop: &mut dyn Desktop) {
        self.release(desktop);
        for id in self.drawn.drain(..) {
            desktop.clear(id);
        }
    }
}

fn warn_once(warned: &mut bool, err: &PlatformError) {
    if !*warned {
        *warned = true;
        tracing::warn!(%err, "overlay draw failed; drawing continues on the next frame");
    }
}

/// The plane `all-outputs` maps onto: the saved arrangement's connected screens, else the
/// compositor's layout.
pub fn plane_for(arrangement: Option<&Arrangement>, outputs: &[OutputInfo]) -> Option<Plane> {
    arrangement
        .and_then(|a| a.restricted(outputs))
        .and_then(|a| Plane::new(&a, outputs))
        .or_else(|| Plane::new(&Arrangement::from_logical(outputs), outputs))
}

/// The output the pointer maps to this frame. `all-outputs` is the plane's bounding box; a
/// named output is used while connected. Otherwise (and as the fallback) the current output is
/// kept with its geometry refreshed (a mode or scale change must reach the mapping), and the
/// focused output is chosen again only on wake or when the current one has gone.
fn select_target(
    setting: &Target,
    current: Option<OutputInfo>,
    outputs: &[OutputInfo],
    plane: Option<&Plane>,
    woke: bool,
    focused: &dyn Fn() -> Option<String>,
) -> Option<OutputInfo> {
    match setting {
        Target::AllOutputs => {
            if let Some(plane) = plane {
                return Some(OutputInfo {
                    id: LAYOUT,
                    name: "all-outputs".into(),
                    logical_rect: plane.bounds(),
                    scale: 1.0,
                    physical_mm: [0, 0],
                });
            }
        }
        Target::Named(name) => {
            if let Some(output) = outputs.iter().find(|o| o.name == *name) {
                return Some(output.clone());
            }
        }
        Target::ActiveOutput => {}
    }
    let refreshed = current
        .filter(|t| t.id != LAYOUT)
        .and_then(|t| outputs.iter().find(|o| o.id == t.id).cloned());
    match refreshed {
        Some(target) if !woke => Some(target),
        _ => choose_target(outputs, focused().as_deref()),
    }
}

fn choose_target(outputs: &[OutputInfo], focused: Option<&str>) -> Option<OutputInfo> {
    outputs
        .iter()
        .find(|o| Some(o.name.as_str()) == focused)
        .or_else(|| outputs.first())
        .cloned()
}

fn mapping_for(config: &Config, target: &OutputInfo, plane: Option<&Plane>) -> Option<Mapping> {
    let rect = target.logical_rect;
    // A single output maps into its own pixels; the plane pseudo-output into plane pixels.
    let (origin, height) = match plane.filter(|_| target.id == LAYOUT) {
        Some(plane) => ([rect.x as f32, rect.y as f32], plane.typical_height()),
        None => ([0.0; 2], rect.height as f32),
    };
    // The hand's shape: the same pixels per image unit across and down, apart from the
    // camera's aspect ratio (image units are relative to the picture's width and height).
    let unit_y = config.hand_scale * height;
    Mapping::new(
        config.mapping_box[0],
        config.mapping_box[1],
        [unit_y * config.camera_aspect, unit_y],
        target.id.0,
        origin,
        [rect.width as f32, rect.height as f32],
    )
}

fn rate(idle: bool, fast: bool) -> Rate {
    match (idle, fast) {
        (true, _) => Rate::Idle,
        (false, true) => Rate::Active { fps: 30 },
        (false, false) => Rate::Active { fps: 15 },
    }
}

/// Palm speed in hand units per second, from the filter's velocity.
pub fn palm_speed(hand: &HandState) -> f32 {
    let unit = hu_screen(&hand.image);
    if unit <= 1e-6 {
        return 0.0;
    }
    let [vx, vy] = PALM.iter().fold([0.0, 0.0], |[x, y], &i| {
        [x + hand.velocity[i][0], y + hand.velocity[i][1]]
    });
    let n = PALM.len() as f32;
    (vx / n).hypot(vy / n) / unit
}

/// The skeletons of `drawn` (at their aim points `aims`, one per `visible` hand) and the mode
/// dot, per output. Hands keep their shape and may run off an output's edge. On the plane, a
/// hand is drawn on every output it overlaps, each in that output's pixels; the mode dot goes
/// on the output under the first hand's aim point.
#[allow(
    clippy::too_many_arguments,
    reason = "per-frame render inputs; a struct would only be built to be destructured"
)]
fn display_lists(
    drawn: &[&HandState],
    visible: &[&HandState],
    aims: &[[f32; 2]],
    mapping: Mapping,
    target: &OutputInfo,
    plane: Option<&Plane>,
    style: Style,
    now_us: u64,
) -> (Vec<(OutputId, DisplayList)>, Option<OutputId>) {
    let mut list = DisplayList::default();
    for hand in drawn {
        let Some(i) = visible.iter().position(|v| std::ptr::eq(*v, *hand)) else {
            continue;
        };
        let aim = aims[i];
        let points = predict(hand, now_us + PREDICT_US);
        let screen: [[f32; 2]; 21] =
            std::array::from_fn(|j| mapping.point(aim, [points[j][0], points[j][1]]));
        list.extend(skeleton(&screen, style));
    }
    let dot = |width: i32| Prim::Dot {
        at: [width as f32 - 24.0, 24.0],
        radius: 7.0,
        rgba: MODE_DOT,
    };
    match plane.filter(|_| target.id == LAYOUT) {
        Some(plane) => {
            let home = aims
                .first()
                .and_then(|&aim| plane.locate(mapping.position(aim)))
                .map(|(id, _)| id);
            let lists = plane
                .outputs()
                .enumerate()
                .filter_map(|(i, o)| {
                    let mut local = plane.project(i, &list, [0.0; 2]);
                    if Some(o.id) == home {
                        // The mode badge: a coloured dot, not text (NOT Building: text is M3).
                        local.0.push(dot(o.logical_rect.width));
                    }
                    (!local.is_empty()).then_some((o.id, local))
                })
                .collect();
            (lists, home)
        }
        None => {
            list.0.push(dot(target.logical_rect.width));
            (vec![(target.id, list)], Some(target.id))
        }
    }
}

/// Sends gesture commands to `input`. Moves on the plane pseudo-output are resolved to the
/// real output under the point.
fn send(commands: &[PointerCmd], input: &mut dyn Input, plane: Option<&Plane>) {
    for cmd in commands {
        match *cmd {
            PointerCmd::Move { x, y, output } if OutputId(output) == LAYOUT => {
                if let Some((id, [lx, ly])) = plane.and_then(|p| p.locate([x, y])) {
                    input.pointer_abs(id, f64::from(lx), f64::from(ly));
                }
            }
            PointerCmd::Move { x, y, output } => {
                input.pointer_abs(OutputId(output), f64::from(x), f64::from(y));
            }
            PointerCmd::Button { btn, pressed } => input.button(button(btn), pressed),
            // The gesture reports the hand's motion (screen y grows downwards) and scrolling is
            // natural, so content follows the hand; the platform's positive moves content up.
            PointerCmd::Axis { dy } => input.axis(0.0, -f64::from(dy)),
            PointerCmd::AxisStop => input.axis_stop(),
        }
    }
}

fn button(btn: pointer::Button) -> Button {
    match btn {
        pointer::Button::Left => Button::Left,
        pointer::Button::Right => Button::Right,
    }
}

/// A desktop with no outputs, for `--headless` runs: nothing is drawn or sent.
#[derive(Debug, Default)]
pub struct Headless;

impl Overlay for Headless {
    fn outputs(&self) -> Vec<OutputInfo> {
        Vec::new()
    }

    fn draw(&mut self, output: OutputId, _: &DisplayList) -> Result<(), PlatformError> {
        Err(PlatformError::UnknownOutput(output))
    }

    fn clear(&mut self, _: OutputId) {}
}

impl Input for Headless {
    fn pointer_abs(&mut self, _: OutputId, _: f64, _: f64) {}
    fn button(&mut self, _: Button, _: bool) {}
    fn axis(&mut self, _: f64, _: f64) {}
    fn axis_stop(&mut self) {}
}

impl System for Headless {}

#[cfg(test)]
mod tests {
    use handos_platform::{
        Rect,
        fake::{FakeInput, InputCall},
    };

    use super::*;

    fn output(id: u32, name: &str) -> OutputInfo {
        OutputInfo {
            id: OutputId(id),
            name: name.into(),
            logical_rect: Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            scale: 1.0,
            physical_mm: [0, 0],
        }
    }

    #[test]
    fn the_focused_output_wins_then_the_first() {
        let outputs = [output(1, "eDP-1"), output(2, "HDMI-A-1")];
        assert_eq!(
            choose_target(&outputs, Some("HDMI-A-1")).unwrap().id,
            OutputId(2)
        );
        assert_eq!(
            choose_target(&outputs, Some("DP-9")).unwrap().id,
            OutputId(1)
        );
        assert_eq!(choose_target(&outputs, None).unwrap().id, OutputId(1));
        assert!(choose_target(&[], None).is_none());
    }

    #[test]
    fn the_target_keeps_its_id_but_takes_new_geometry() {
        let focused = || Some("HDMI-A-1".to_owned());
        let mut outputs = vec![output(1, "eDP-1"), output(2, "HDMI-A-1")];
        let active = Target::ActiveOutput;
        let target = select_target(&active, None, &outputs, None, true, &focused);
        assert_eq!(target.as_ref().map(|t| t.id), Some(OutputId(2)));
        // The monitor changes mode while awake; focus moves elsewhere but that is not a wake.
        outputs[1].logical_rect.width = 2560;
        let target = select_target(&active, target, &outputs, None, false, &|| {
            Some("eDP-1".to_owned())
        });
        assert_eq!(
            target.as_ref().map(|t| (t.id, t.logical_rect.width)),
            Some((OutputId(2), 2560))
        );
        // Unplugged: fall back to the focused output.
        outputs.remove(1);
        let target = select_target(&active, target, &outputs, None, false, &|| {
            Some("eDP-1".to_owned())
        });
        assert_eq!(target.map(|t| t.id), Some(OutputId(1)));
    }

    #[test]
    fn commands_reach_input_with_natural_scrolling() {
        let mut input = FakeInput::default();
        send(
            &[
                PointerCmd::Move {
                    x: 10.0,
                    y: 20.0,
                    output: 2,
                },
                PointerCmd::Button {
                    btn: pointer::Button::Right,
                    pressed: true,
                },
                // The hand moved down 5 px: the content follows it down, i.e. scrolls up.
                PointerCmd::Axis { dy: 5.0 },
                PointerCmd::AxisStop,
            ],
            &mut input,
            None,
        );
        assert_eq!(
            input.calls,
            [
                InputCall::PointerAbs(OutputId(2), 10.0, 20.0),
                InputCall::Button(Button::Right, true),
                InputCall::Axis(0.0, -5.0),
                InputCall::AxisStop,
            ]
        );
    }

    #[test]
    fn rate_is_idle_without_hands_then_fast_while_moving() {
        assert_eq!(rate(true, true), Rate::Idle);
        assert_eq!(rate(false, true), Rate::Active { fps: 30 });
        assert_eq!(rate(false, false), Rate::Active { fps: 15 });
    }

    #[test]
    fn the_mapping_covers_the_target_output() {
        let map = mapping_for(&Config::default(), &output(3, "DP-1"), None).unwrap();
        assert_eq!(map.output(), 3);
        let [x0, y0] = DEFAULT_BOX[0];
        assert_eq!(map.point([x0, y0], [x0, y0]), [0.0, 0.0]);
        let [x1, y1] = DEFAULT_BOX[1];
        assert_eq!(map.point([x1, y1], [x1, y1]), [1920.0, 1080.0]);
    }

    fn placed(id: u32, name: &str, x: i32, width: i32) -> OutputInfo {
        OutputInfo {
            logical_rect: Rect {
                x,
                y: 0,
                width,
                height: 1080,
            },
            ..output(id, name)
        }
    }

    #[test]
    fn settings_and_calibration_configure_the_pipeline() {
        use crate::calibration::Samples;
        use handos_hands::features::PinchSpace;
        let settings = Settings::parse(
            "pointer: {hand: left, scroll_gain: 2}\noverlay: {skeleton: false}\nclutch: {wake: hotkey}\n",
            std::path::Path::new("handos.yaml"),
        )
        .unwrap();
        let calibration = Calibration::from_samples(
            Samples {
                left: 0.2,
                right: 0.8,
                top: 0.2,
                bottom: 0.7,
                pinch_open: 1.0,
                pinch_closed: 0.1,
                space: PinchSpace::Local,
            },
            0,
        )
        .unwrap();
        let (config, sources) = Config::from_settings(&settings, Some(&calibration), None);
        assert_eq!(config.pointer_hand, Role::Left);
        assert_eq!(config.scroll_gain, 2.0);
        assert!(!config.skeleton && !config.gesture_wake);
        assert_eq!(config.mapping_box, [[0.2, 0.2], [0.8, 0.7]]);
        assert_eq!(config.pinch.open_hu, 1.0);
        assert_eq!(
            sources,
            Sources {
                mapping_box: BoxSource::Calibration,
                pinch_calibrated: true,
                arranged: false,
            }
        );
    }

    #[test]
    fn a_named_target_wins_while_connected() {
        let outputs = [output(1, "eDP-1"), output(2, "HDMI-A-1")];
        let named = Target::Named("HDMI-A-1".into());
        let none = || None;
        let target = select_target(&named, None, &outputs, None, true, &none);
        assert_eq!(target.map(|t| t.id), Some(OutputId(2)));
        let gone = Target::Named("DP-3".into());
        let target = select_target(&gone, None, &outputs, None, true, &none);
        assert_eq!(
            target.map(|t| t.id),
            Some(OutputId(1)),
            "falls back to the first"
        );
    }

    #[test]
    fn all_outputs_maps_into_the_layout_and_moves_land_on_the_right_output() {
        let outputs = [
            placed(1, "eDP-1", 0, 1920),
            placed(2, "HDMI-A-1", 1920, 2560),
        ];
        let plane = plane_for(None, &outputs);
        let target = select_target(
            &Target::AllOutputs,
            None,
            &outputs,
            plane.as_ref(),
            true,
            &|| None,
        )
        .unwrap();
        assert_eq!(target.id, LAYOUT);
        assert_eq!(target.logical_rect.width, 4480);
        let map = mapping_for(&Config::default(), &target, plane.as_ref()).unwrap();
        let [x1, y1] = DEFAULT_BOX[1];
        assert_eq!(map.point([x1, y1], [x1, y1]), [4480.0, 1080.0]);

        let mut input = FakeInput::default();
        let moves = [
            PointerCmd::Move {
                x: 100.0,
                y: 10.0,
                output: LAYOUT.0,
            },
            PointerCmd::Move {
                x: 2000.0,
                y: 20.0,
                output: LAYOUT.0,
            },
            // Past the right edge: the nearest output, its coordinates out of range for the
            // backend to clamp.
            PointerCmd::Move {
                x: 4500.0,
                y: 30.0,
                output: LAYOUT.0,
            },
        ];
        send(&moves, &mut input, plane.as_ref());
        assert_eq!(
            input.calls,
            [
                InputCall::PointerAbs(OutputId(1), 100.0, 10.0),
                InputCall::PointerAbs(OutputId(2), 80.0, 20.0),
                InputCall::PointerAbs(OutputId(2), 2580.0, 30.0),
            ]
        );
    }

    /// A 27" monitor above a 14" laptop on the desk, side by side in the compositor.
    fn desk() -> (Vec<OutputInfo>, Arrangement) {
        use crate::layout::Screen;
        let outputs = vec![
            placed(1, "eDP-1", 0, 1920),
            OutputInfo {
                logical_rect: Rect {
                    x: 1920,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
                ..output(2, "HDMI-A-1")
            },
        ];
        let screen = |name: &str, x, y, width, height| Screen {
            name: name.into(),
            x,
            y,
            width,
            height,
        };
        let arrangement = Arrangement::new(vec![
            screen("HDMI-A-1", 0.0, 0.0, 597.0, 336.0),
            screen("eDP-1", 143.0, 336.0, 310.0, 174.0),
        ]);
        (outputs, arrangement)
    }

    #[test]
    fn moving_the_hand_up_crosses_from_the_laptop_to_the_monitor_above() {
        let (outputs, arrangement) = desk();
        let plane = plane_for(Some(&arrangement), &outputs);
        let target = select_target(
            &Target::AllOutputs,
            None,
            &outputs,
            plane.as_ref(),
            true,
            &|| None,
        )
        .unwrap();
        let map = mapping_for(&Config::default(), &target, plane.as_ref()).unwrap();
        let [x0, y0] = DEFAULT_BOX[0];
        let [x1, y1] = DEFAULT_BOX[1];
        // The palm in the middle of the box horizontally, from the bottom of the box upwards.
        let mut input = FakeInput::default();
        let cx = (x0 + x1) / 2.0;
        let moves: Vec<PointerCmd> = (0..=10)
            .map(|i| {
                let y = y1 - (y1 - y0) * i as f32 / 10.0;
                let [x, y] = map.point([cx, y], [cx, y]);
                PointerCmd::Move {
                    x,
                    y,
                    output: LAYOUT.0,
                }
            })
            .collect();
        send(&moves, &mut input, plane.as_ref());
        let on: Vec<(OutputId, f64, f64)> = input
            .calls
            .iter()
            .map(|c| match *c {
                InputCall::PointerAbs(id, x, y) => (id, x, y),
                _ => panic!("{c:?}"),
            })
            .collect();
        // Starts on the laptop (bottom of the desk), ends at the top of the monitor.
        assert_eq!(on.first().map(|c| c.0), Some(OutputId(1)));
        assert_eq!(on.last().map(|c| c.0), Some(OutputId(2)));
        // One crossing, upwards: laptop first, then only the monitor.
        let first_monitor = on.iter().position(|c| c.0 == OutputId(2)).unwrap();
        assert!(on[first_monitor..].iter().all(|c| c.0 == OutputId(2)));
        // Crossing at the laptop's top edge into the monitor's bottom edge, horizontally where
        // the laptop sits under it (143–453 mm of 597: the middle third of the monitor).
        let (_, mx, my) = on[first_monitor];
        assert!(my > 1440.0 * 0.75, "enters near the monitor's bottom: {my}");
        assert!((600.0..1950.0).contains(&mx), "{mx}");
        let (_, _, ly) = on[first_monitor - 1];
        assert!(ly < 1080.0 * 0.25, "leaves near the laptop's top: {ly}");
    }

    #[test]
    fn a_saved_arrangement_is_the_target_unless_handos_yaml_names_one() {
        let (_, arrangement) = desk();
        let settings = Settings::default();
        let (config, sources) = Config::from_settings(&settings, None, Some(&arrangement));
        assert_eq!(config.target, Target::AllOutputs);
        assert!(sources.arranged);
        let explicit = Settings::parse(
            "mapping: {target: active-output}\n",
            std::path::Path::new("handos.yaml"),
        )
        .unwrap();
        let (config, sources) = Config::from_settings(&explicit, None, Some(&arrangement));
        assert_eq!(config.target, Target::ActiveOutput);
        assert!(!sources.arranged);
        let (config, _) = Config::from_settings(&settings, None, None);
        assert_eq!(config.target, Target::ActiveOutput);
    }

    #[test]
    fn a_hand_low_on_the_desk_is_drawn_on_the_laptop() {
        let (outputs, arrangement) = desk();
        let plane = plane_for(Some(&arrangement), &outputs).unwrap();
        let target = select_target(
            &Target::AllOutputs,
            None,
            &outputs,
            Some(&plane),
            true,
            &|| None,
        )
        .unwrap();
        let map = mapping_for(&Config::default(), &target, Some(&plane)).unwrap();
        // A hand low in the box: on the laptop.
        let mut hand_image = [[0.5, 0.8, 0.0]; 21];
        hand_image[5][0] += 0.02;
        let hand = HandState {
            role: Role::Right,
            track_id: 1,
            quality: Quality::Tracked,
            image: hand_image,
            world: None,
            raw: (hand_image, None),
            velocity: [[0.0; 2]; 21],
            t_capture_us: 0,
            aspect: 4.0 / 3.0,
        };
        let (lists, home) = display_lists(
            &[&hand],
            &[&hand],
            &[[0.5, 0.8]],
            map,
            &target,
            Some(&plane),
            Style::default(),
            0,
        );
        // Low on the desk: drawn on the laptop, which also gets the mode dot.
        let laptop = lists
            .iter()
            .find(|(id, _)| *id == OutputId(1))
            .expect("laptop drawn");
        assert!(matches!(laptop.1.0.last(), Some(Prim::Dot { .. })));
        assert!(lists.iter().all(|(id, _)| *id != OutputId(2)), "{lists:?}");
        assert_eq!(home, Some(OutputId(1)));
    }
}

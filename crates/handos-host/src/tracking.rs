//! Hands and monitors: camera frames go in, hands in world pixels come out.

use handos_gesture::{aim::Aim, mapping::Mapping};
use handos_hands::{
    Conditioner, HandState, Hands, Landmarks, Quality, Role, features::PinchModel, identity::index,
    one_euro, predict::predict,
};
use handos_model::{HandView, P2, snapshot::OutputView};
use handos_platform::{OutputId, OutputInfo};
use handos_proto::HandFrame;
use serde::{Deserialize, Deserializer, de};

use crate::layout::{Arrangement, Plane};

/// The hand box (palm centre, mirrored image coordinates) until settings or a calibration supply
/// one: a palm centre rarely gets closer than this to the edges of the picture.
pub const DEFAULT_BOX: [[f32; 2]; 2] = [[0.15, 0.15], [0.85, 0.85]];
/// The world without a monitor: gestures go on working, there is just nothing to see.
const NOWHERE: [f32; 4] = [0.0, 0.0, 1920.0, 1080.0];
const ROLES: [Role; 2] = [Role::Left, Role::Right];
const TIPS: [usize; 5] = [4, 8, 12, 16, 20];
/// Faster hands keep the tracker at its full rate, in hand units per second. Fingers flick while
/// the palm stands still.
const FAST_PALM: f32 = 0.5;
const FAST_TIP: f32 = 1.0;

/// Where the hands land: `active-output`, `all-outputs` or the name of one.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Target {
    /// The output that had the focus when handOs woke up.
    #[default]
    ActiveOutput,
    /// All of them, as they stand on the desk.
    AllOutputs,
    Named(String),
}

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Ok(match name.as_str() {
            "active-output" => Self::ActiveOutput,
            "all-outputs" => Self::AllOutputs,
            "" => return Err(de::Error::custom("the name of the output is missing")),
            _ => Self::Named(name),
        })
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// The hand whose output counts as the primary one when the hands are over several.
    pub pointer_hand: Role,
    pub mapping_box: [[f32; 2]; 2],
    /// The hand's size on screen: 1.0 draws it as big as it is in the camera picture scaled
    /// to the output's height.
    pub hand_scale: f32,
    /// Camera width over height: keeps the drawn hand in proportion.
    pub camera_aspect: f32,
    pub pinch: PinchModel,
    pub target: Target,
    /// Where the monitors are on the desk (`handos layout`), for [`Target::AllOutputs`]. Without
    /// it, that follows the compositor's layout.
    pub arrangement: Option<Arrangement>,
    /// Draw the hands unless a script says otherwise (`overlay.skeleton`).
    pub skeleton: bool,
    pub filter: one_euro::Params,
    pub filter_world: one_euro::Params,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pointer_hand: Role::Right,
            mapping_box: DEFAULT_BOX,
            hand_scale: 0.6,
            camera_aspect: 4.0 / 3.0,
            pinch: PinchModel::DEFAULT,
            target: Target::ActiveOutput,
            arrangement: None,
            skeleton: true,
            filter: one_euro::IMAGE,
            filter_world: one_euro::WORLD,
        }
    }
}

pub(crate) struct Tracking {
    pub config: Config,
    conditioner: Conditioner,
    aims: [Aim; 2],
    /// Where each hand points in this frame, in the mirrored picture.
    aimed: [P2; 2],
    /// The hands of the last tracked frame, for their speed.
    before: [Option<HandView>; 2],
    before_us: [u64; 2],
    outputs: Vec<OutputInfo>,
    plane: Option<Plane>,
    /// The output a single-output mapping is on.
    target: Option<OutputId>,
    /// The output the hands were over last, with all outputs.
    over: Option<OutputId>,
}

impl Tracking {
    pub fn new(config: Config) -> Self {
        Self {
            conditioner: Conditioner::new(config.filter, config.filter_world)
                .with_aspect(config.camera_aspect),
            aims: Default::default(),
            aimed: [[0.5; 2]; 2],
            before: [None, None],
            before_us: [0; 2],
            outputs: Vec::new(),
            plane: None,
            target: None,
            over: None,
            config,
        }
    }

    pub fn hands(&self) -> &Hands {
        self.conditioner.hands()
    }

    /// Whether the next frames decide something about a hand in view.
    pub fn undecided(&self) -> bool {
        self.conditioner.undecided()
    }

    pub fn plane(&self) -> Option<&Plane> {
        self.plane.as_ref()
    }

    /// New settings; the monitors are looked at again with the next frame.
    pub fn configure(&mut self, config: Config) {
        let old = std::mem::replace(&mut self.config, config);
        let filters = |c: &Config| (c.filter, c.filter_world, c.camera_aspect);
        if filters(&old) != filters(&self.config) {
            self.forget_hands();
        }
        self.outputs.clear();
        self.plane = None;
        self.target = None;
    }

    /// Takes note of the monitors. A single-output mapping stays where it is while its output is
    /// connected; `woke` picks the focused one again.
    pub fn arrange(
        &mut self,
        outputs: Vec<OutputInfo>,
        woke: bool,
        focused: &dyn Fn() -> Option<String>,
    ) {
        if self.outputs != outputs {
            let arrangement = self.config.arrangement.as_ref();
            let arrangement = arrangement.filter(|_| self.config.target == Target::AllOutputs);
            self.plane = Plane::over(arrangement, &outputs);
            self.outputs = outputs;
        }
        let named = match &self.config.target {
            Target::AllOutputs => return,
            Target::Named(name) => self.outputs.iter().find(|o| o.name == *name),
            Target::ActiveOutput => None,
        };
        let current = self.target;
        let kept = || {
            let connected = |id: &OutputId| self.outputs.iter().any(|o| o.id == *id);
            current.filter(|_| !woke).filter(connected)
        };
        let target = named.map(|o| o.id).or_else(kept).or_else(|| {
            let name = focused();
            let output = self
                .outputs
                .iter()
                .find(|o| Some(&o.name) == name.as_ref())
                .or(self.outputs.first())?;
            tracing::info!(output = output.name, "pointer output");
            Some(output.id)
        });
        self.target = target;
    }

    /// The output the hands map onto; `None` with all of them.
    pub fn target(&self) -> Option<&OutputInfo> {
        self.outputs.iter().find(|o| Some(o.id) == self.target)
    }

    /// The part of the world the hand box covers.
    pub fn rect(&self) -> [f32; 4] {
        let Some(plane) = &self.plane else {
            return NOWHERE;
        };
        if self.config.target == Target::AllOutputs {
            let r = plane.bounds();
            return [r.x, r.y, r.width, r.height].map(|v| v as f32);
        }
        self.target
            .and_then(|id| plane.index_of(id))
            .map_or(NOWHERE, |i| plane.rect(i))
    }

    fn mapping(&self) -> Option<Mapping> {
        let [x, y, w, h] = self.rect();
        // On the desk the hand keeps one size, whichever monitor it is over.
        let height = match &self.plane {
            Some(plane) if self.config.target == Target::AllOutputs => plane.typical_height(),
            _ => h,
        };
        let unit = self.config.hand_scale * height;
        let [low, high] = self.config.mapping_box;
        let units = [unit * self.config.camera_aspect, unit];
        Mapping::new(low, high, units, 0, [x, y], [w, h])
    }

    fn view(&self, hand: &HandState, points: &Landmarks, mapping: Mapping) -> HandView {
        let aim = self.aimed[index(hand.role)];
        HandView::new(
            hand,
            points,
            &|p| mapping.point(aim, p),
            mapping.position(aim),
            &self.config.pinch,
        )
    }

    /// Takes in a camera frame.
    pub fn update(&mut self, frame: &HandFrame, now_us: u64) -> [Option<HandView>; 2] {
        self.conditioner.update(frame, now_us);
        for (i, role) in ROLES.into_iter().enumerate() {
            if let Some(hand) = self.conditioner.hands().get(role) {
                self.aimed[i] = self.aims[i].update(hand, &self.config.pinch);
            }
        }
        let Some(mapping) = self.mapping() else {
            return [None, None];
        };
        let hands = self.conditioner.hands();
        let mut views = ROLES.map(|role| {
            let hand = hands.get(role).filter(|h| h.quality != Quality::Lost)?;
            Some((self.view(hand, &hand.image, mapping), hand.t_capture_us))
        });
        for (i, view) in views.iter_mut().enumerate() {
            let Some((view, captured)) = view else {
                self.before[i] = None;
                continue;
            };
            if view.quality == Quality::Tracked {
                let seconds = captured.saturating_sub(self.before_us[i]) as f32 * 1e-6;
                view.track_velocity(self.before[i].as_ref(), seconds);
                self.before[i] = Some(view.clone());
                self.before_us[i] = *captured;
            }
        }
        let views = views.map(|view| view.map(|(view, _)| view));
        self.look_where(&views);
        views
    }

    /// The tracker is gone: whoever comes back is somebody new.
    pub fn forget_hands(&mut self) {
        self.conditioner = Conditioner::new(self.config.filter, self.config.filter_world)
            .with_aspect(self.config.camera_aspect);
        self.aims = Default::default();
        self.before = [None, None];
    }

    fn look_where(&mut self, views: &[Option<HandView>; 2]) {
        let own = views[index(self.config.pointer_hand)].as_ref();
        let hand = own.or_else(|| views.iter().flatten().next());
        if let Some((plane, hand)) = self.plane.as_ref().zip(hand) {
            self.over = plane.locate(hand.aim).map(|(id, _)| id);
        }
    }

    /// The hands where they will be at `at_us`, for drawing.
    pub fn predicted(&self, at_us: u64) -> [Option<HandView>; 2] {
        let Some(mapping) = self.mapping() else {
            return [None, None];
        };
        ROLES.map(|role| {
            let hand = self.conditioner.hands().get(role)?;
            let points = predict(hand, at_us);
            (hand.quality != Quality::Lost).then(|| self.view(hand, &points, mapping))
        })
    }

    /// The output that carries the badge and the messages.
    pub fn home(&self) -> Option<OutputId> {
        let connected = |id: &OutputId| self.outputs.iter().any(|o| o.id == *id);
        let wanted = match self.config.target {
            Target::AllOutputs => self.over,
            _ => self.target,
        };
        wanted
            .filter(connected)
            .or_else(|| self.outputs.first().map(|o| o.id))
    }

    /// Its size in its own logical pixels.
    pub fn home_size(&self) -> Option<P2> {
        let home = self.home()?;
        let output = self.outputs.iter().find(|o| o.id == home)?;
        let r = output.logical_rect;
        Some([r.width as f32, r.height as f32])
    }

    pub fn views(&self) -> Vec<OutputView> {
        let Some(plane) = &self.plane else {
            return vec![OutputView {
                name: String::new(),
                rect: NOWHERE,
                primary: true,
            }];
        };
        let home = self.home();
        plane
            .outputs()
            .enumerate()
            .map(|(i, output)| OutputView {
                name: output.name.clone(),
                rect: plane.rect(i),
                primary: Some(output.id) == home,
            })
            .collect()
    }
}

/// A hand or one of its fingers moves fast enough to need every camera frame.
pub(crate) fn fast(hand: &HandView) -> bool {
    let speed = |v: P2| v[0].hypot(v[1]) / hand.hu;
    speed(hand.palm_velocity) > FAST_PALM
        || TIPS.iter().any(|&i| speed(hand.velocity[i]) > FAST_TIP)
}

#[cfg(test)]
mod tests {
    use handos_hands::synth::SynthHand;
    use handos_platform::Rect;

    use super::*;
    use crate::layout::Screen;

    fn output(id: u32, name: &str, x: i32, width: i32, height: i32) -> OutputInfo {
        OutputInfo {
            id: OutputId(id),
            name: name.into(),
            logical_rect: Rect {
                x,
                y: 0,
                width,
                height,
            },
            scale: 1.0,
            physical_mm: [0, 0],
        }
    }

    fn two() -> Vec<OutputInfo> {
        vec![
            output(1, "eDP-1", 0, 1920, 1080),
            output(2, "HDMI-A-1", 1920, 2560, 1440),
        ]
    }

    fn tracking(target: Target) -> Tracking {
        Tracking::new(Config {
            target,
            ..Config::default()
        })
    }

    fn frame(hands: &[SynthHand], t_us: u64) -> HandFrame {
        let hands = hands
            .iter()
            .enumerate()
            .map(|(i, hand)| hand.packet(i as u32 + 1, 4.0 / 3.0));
        HandFrame {
            t_capture_us: t_us,
            hands: hands.collect(),
            ..HandFrame::default()
        }
    }

    /// A hand counts from its third frame on; these are the first two of them, before `t_us`.
    fn come(t: &mut Tracking, hand: SynthHand, t_us: u64) {
        for before in [66_000, 33_000] {
            let views = t.update(&frame(&[hand], t_us - before), t_us - before);
            assert!(views.iter().all(Option::is_none));
        }
    }

    #[test]
    fn the_focused_output_is_chosen_at_wake_and_kept() {
        let mut t = tracking(Target::ActiveOutput);
        t.arrange(two(), true, &|| Some("HDMI-A-1".into()));
        assert_eq!(t.rect(), [1920.0, 0.0, 2560.0, 1440.0]);
        // The monitor changes its size and the focus moves: neither is a wake.
        let mut outputs = two();
        outputs[1].logical_rect.width = 1920;
        t.arrange(outputs.clone(), false, &|| Some("eDP-1".into()));
        assert_eq!(t.rect(), [1920.0, 0.0, 1920.0, 1440.0]);
        // Unplugged: back to the focused one, then to the first.
        outputs.pop();
        t.arrange(outputs, false, &|| None);
        assert_eq!(t.target().unwrap().name, "eDP-1");
        t.arrange(Vec::new(), false, &|| None);
        assert!(t.target().is_none());
        assert_eq!(t.rect(), NOWHERE);
        assert_eq!(t.views().len(), 1);
    }

    #[test]
    fn a_named_output_wins_while_it_is_connected() {
        let mut t = tracking(Target::Named("HDMI-A-1".into()));
        t.arrange(two(), true, &|| Some("eDP-1".into()));
        assert_eq!(t.target().unwrap().id, OutputId(2));
        let mut t = tracking(Target::Named("DP-3".into()));
        t.arrange(two(), true, &|| None);
        assert_eq!(t.target().unwrap().id, OutputId(1), "falls back");
    }

    #[test]
    fn a_hand_lands_where_it_points_and_keeps_its_shape() {
        let mut t = tracking(Target::ActiveOutput);
        t.arrange(two(), true, &|| None);
        let hand = SynthHand::open(Role::Right, [0.5, 0.5]);
        come(&mut t, hand, 1_000_000);
        let [left, right] = t.update(&frame(&[hand], 1_000_000), 1_010_000);
        assert!(left.is_none());
        let view = right.unwrap();
        // One hand unit is 0.12 picture heights, drawn at 0.6 of the output's height.
        assert!(
            (view.hu / (0.12 * 0.6 * 1080.0) - 1.0).abs() < 0.3,
            "{}",
            view.hu
        );
        assert!((0.0..1920.0).contains(&view.palm[0]) && (0.0..1080.0).contains(&view.palm[1]));
        assert_eq!(view.palm_velocity, [0.0; 2]);

        let moved = SynthHand::open(Role::Right, [0.52, 0.5]);
        let view = t.update(&frame(&[moved], 1_033_000), 1_043_000)[1]
            .clone()
            .unwrap();
        assert!(view.palm_velocity[0] > 100.0, "{:?}", view.palm_velocity);
        assert!(fast(&view));
        let ahead = t.predicted(1_070_000)[1].clone().unwrap();
        assert!(ahead.joints[0][0] > view.joints[0][0]);
    }

    #[test]
    fn on_the_desk_a_raised_hand_reaches_the_monitor_above_the_laptop() {
        let screen = |name: &str, x, y, width, height| Screen {
            name: name.into(),
            x,
            y,
            width,
            height,
        };
        let mut t = Tracking::new(Config {
            target: Target::AllOutputs,
            arrangement: Some(Arrangement::new(vec![
                screen("HDMI-A-1", 0.0, 0.0, 597.0, 336.0),
                screen("eDP-1", 143.0, 336.0, 310.0, 174.0),
            ])),
            ..Config::default()
        });
        t.arrange(two(), true, &|| None);
        assert!(t.target().is_none());
        let mut home = Vec::new();
        for (i, y) in [0.95, 0.9, 0.5, 0.45].into_iter().enumerate() {
            let t_us = 1_000_000 + i as u64 * 300_000;
            let hand = SynthHand::open(Role::Right, [0.5, y]);
            t.update(&frame(&[hand], t_us), t_us + 10_000);
            home.push(t.home().unwrap());
        }
        assert_eq!(home, [OutputId(1), OutputId(1), OutputId(2), OutputId(2)]);
        let primary: Vec<_> = t.views().into_iter().filter(|o| o.primary).collect();
        assert_eq!(primary.len(), 1);
        assert_eq!(primary[0].name, "HDMI-A-1");
    }

    #[test]
    fn a_hand_that_is_gone_has_no_speed_when_it_comes_back() {
        let mut t = tracking(Target::ActiveOutput);
        t.arrange(two(), true, &|| None);
        let at = |x| SynthHand::open(Role::Right, [x, 0.5]);
        come(&mut t, at(0.3), 1_000_000);
        t.update(&frame(&[at(0.3)], 1_000_000), 1_000_000);
        for i in 1..20 {
            let t_us = 1_000_000 + i * 33_000;
            t.update(&frame(&[], t_us), t_us);
        }
        come(&mut t, at(0.7), 2_000_000);
        let view = t.update(&frame(&[at(0.7)], 2_000_000), 2_000_000)[1].clone();
        assert_eq!(view.unwrap().palm_velocity, [0.0; 2]);
    }
}

//! The hands-free calibration screens (Task D7, reworked after first use).
//!
//! [`Flow`] is a pure state machine: fed the pointer hand each frame, it walks seven steps
//! (centre, the four comfortable edges, pinch open, pinch closed) without any key press. Each
//! step waits until the hand is where it should be (past a line drawn on screen, or with the
//! pinch open or closed), then fills a ring while the hand holds still, captures, and moves on.
//! [`Flow::display_list`] draws the guidance on one output; [`identify`] numbers the outputs so
//! the user can pick one.

use handos_gesture::aim::fingertips;
use handos_hands::{
    HandState, Quality, Role,
    features::{Finger, PinchSpace, hu_screen, pinch_distance},
};
use handos_platform::{DisplayList, Prim};
use handos_render::{
    Style, skeleton,
    text::{text, text_centered, text_width, wrap},
};

use crate::calibration::{Calibration, MIN_PINCH_SPAN_HU, Rejected, Samples, mean_stddev};

/// A hand slower than this (hand units per second) counts as still. A hand resting between
/// clicks in `traces/click-good.htrace` measures a median 0.12 and a 75th percentile 0.23.
pub const STILL_HU_PER_S: f32 = 0.3;
/// An edge must lie this far from the centre (image units), so a step cannot capture before the
/// hand has moved; together the two sides exceed the 0.15 minimum box.
const EDGE_X: f32 = 0.12;
const EDGE_Y: f32 = 0.10;
/// The open pinch must be at least this wide (hand units).
const OPEN_MIN_HU: f32 = 0.45;
/// The closed pinch must be under this fraction of the open one.
const CLOSED_FRACTION: f32 = 0.45;
/// "Got it" stays on screen this long before the next step.
const PAUSE_US: u64 = 700_000;

const PALM: [usize; 5] = [0, 5, 9, 13, 17];

/// Palm speed in hand units per second, from the filter's velocity.
fn palm_speed(hand: &HandState) -> f32 {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Centre,
    Left,
    Right,
    Top,
    Bottom,
    PinchOpen,
    PinchClosed,
}

pub const STEPS: [Step; 7] = [
    Step::Centre,
    Step::Left,
    Step::Right,
    Step::Top,
    Step::Bottom,
    Step::PinchOpen,
    Step::PinchClosed,
];

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Self::Centre => "centre",
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::PinchOpen => "pinch_open",
            Self::PinchClosed => "pinch_closed",
        }
    }

    /// What to do, for the screen and the terminal.
    pub fn instruction(self, hand: &str) -> String {
        match self {
            Self::Centre => format!(
                "Rest your elbows as you would while working. Hold your {hand} hand up, palm to the camera, where it is most comfortable, and keep it still."
            ),
            Self::Left => format!(
                "Move your {hand} hand to the LEFT, past the dashed line, as far as is comfortable. Then hold still."
            ),
            Self::Right => format!(
                "Move your {hand} hand to the RIGHT, past the dashed line, as far as is comfortable. Then hold still."
            ),
            Self::Top => format!(
                "Move your {hand} hand UP, past the dashed line, as far as is comfortable. Then hold still."
            ),
            Self::Bottom => format!(
                "Move your {hand} hand DOWN, past the dashed line, as far as is comfortable. Then hold still."
            ),
            Self::PinchOpen => format!(
                "Back to the middle. Spread your {hand} thumb and index finger wide apart, palm to the camera, and hold."
            ),
            Self::PinchClosed => format!(
                "Now pinch your {hand} thumb and index fingertip firmly together, and hold."
            ),
        }
    }
}

/// Where the current step stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    /// The pointer hand is not tracked.
    NoHand,
    /// Tracked, but not yet where the step wants it.
    Move,
    /// In place; `progress` 0..1 of the still hold.
    Hold {
        progress: f32,
    },
    /// Captured; the next step follows shortly.
    Captured,
    Done,
}

impl Status {
    pub fn label(self, hand: &str) -> String {
        match self {
            Self::NoHand => format!("Raise your {hand} hand into view"),
            Self::Move => "Keep going".into(),
            Self::Hold { progress } if progress <= 0.0 => "Hold still".into(),
            Self::Hold { .. } => "Hold still...".into(),
            Self::Captured => "Got it".into(),
            Self::Done => "Calibration saved".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A new step starts (also sent for the first one).
    Step {
        index: usize,
        step: Step,
    },
    Captured {
        step: Step,
        value: f32,
        stddev: f32,
    },
    /// The result failed a check; the named steps run again.
    Retry {
        reason: String,
    },
    Done(Calibration),
}

pub struct Flow {
    role: Role,
    space: PinchSpace,
    hold_us: u64,
    index: usize,
    centre: Option<[f32; 2]>,
    values: [Option<f32>; 7],
    samples: Vec<[f32; 2]>,
    holding_since: Option<u64>,
    captured_at: Option<u64>,
    status: Status,
    done: Option<Calibration>,
    retry: Option<String>,
    started: bool,
    measured_at: u64,
    /// Camera width over height, so the drawn hand keeps its proportions.
    aspect: f32,
}

impl Flow {
    /// `hold_seconds`: how long each position is held and averaged. `measured_at`: Unix seconds
    /// stamped into the result.
    pub fn new(role: Role, space: PinchSpace, hold_seconds: f64, measured_at: u64) -> Self {
        Self {
            role,
            space,
            hold_us: (hold_seconds.clamp(0.1, 10.0) * 1e6) as u64,
            index: 0,
            centre: None,
            values: [None; 7],
            samples: Vec::new(),
            holding_since: None,
            captured_at: None,
            status: Status::NoHand,
            done: None,
            retry: None,
            started: false,
            measured_at,
            aspect: 4.0 / 3.0,
        }
    }

    /// The camera's width over height (`tracker.resolution`), for drawing the hand in proportion.
    pub fn with_camera_aspect(mut self, aspect: f32) -> Self {
        if aspect.is_finite() && aspect > 0.0 {
            self.aspect = aspect;
        }
        self
    }

    pub fn step(&self) -> Option<Step> {
        STEPS
            .get(self.index)
            .copied()
            .filter(|_| self.done.is_none())
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn result(&self) -> Option<&Calibration> {
        self.done.as_ref()
    }

    pub fn hand_name(&self) -> &'static str {
        match self.role {
            Role::Left => "left",
            Role::Right => "right",
        }
    }

    /// The value a step measures and whether the hand is where the step wants it.
    fn measure(&self, step: Step, hand: &HandState) -> Option<([f32; 2], bool)> {
        // The point the cursor follows: between the thumb, index and middle fingertips (the
        // hand is relaxed while edges are measured, so this is the pointer's aim point).
        let palm = fingertips(&hand.image);
        let c = self.centre.unwrap_or(palm);
        Some(match step {
            Step::Centre => (palm, true),
            Step::Left => ([palm[0], 0.0], palm[0] <= c[0] - EDGE_X),
            Step::Right => ([palm[0], 0.0], palm[0] >= c[0] + EDGE_X),
            Step::Top => ([palm[1], 0.0], palm[1] <= c[1] - EDGE_Y),
            Step::Bottom => ([palm[1], 0.0], palm[1] >= c[1] + EDGE_Y),
            Step::PinchOpen => {
                let d = pinch_distance(hand, Finger::Index, self.space)?;
                ([d, 0.0], d >= OPEN_MIN_HU)
            }
            Step::PinchClosed => {
                let d = pinch_distance(hand, Finger::Index, self.space)?;
                let open = self.values[5].unwrap_or(f32::INFINITY);
                let limit = (open * CLOSED_FRACTION).min(open - 2.0 * MIN_PINCH_SPAN_HU);
                ([d, 0.0], d <= limit)
            }
        })
    }

    pub fn update(&mut self, hand: Option<&HandState>, now_us: u64) -> Vec<Event> {
        let mut events = Vec::new();
        if !self.started {
            self.started = true;
            events.push(Event::Step {
                index: 0,
                step: STEPS[0],
            });
        }
        if self.done.is_some() {
            return events;
        }
        if let Some(at) = self.captured_at {
            if now_us.saturating_sub(at) < PAUSE_US {
                return events;
            }
            self.captured_at = None;
            self.advance(&mut events);
            if self.done.is_some() {
                return events;
            }
        }
        let Some(step) = self.step() else {
            return events;
        };
        let hand = hand.filter(|h| h.role == self.role && h.quality == Quality::Tracked);
        let Some(hand) = hand else {
            self.status = Status::NoHand;
            self.reset_hold();
            return events;
        };
        let Some((value, in_place)) = self.measure(step, hand) else {
            self.status = Status::NoHand;
            self.reset_hold();
            return events;
        };
        if !in_place {
            self.status = Status::Move;
            self.reset_hold();
            return events;
        }
        if palm_speed(hand) >= STILL_HU_PER_S {
            self.status = Status::Hold { progress: 0.0 };
            self.reset_hold();
            return events;
        }
        let since = *self.holding_since.get_or_insert(now_us);
        self.samples.push(value);
        let progress = now_us.saturating_sub(since) as f32 / self.hold_us as f32;
        self.status = Status::Hold {
            progress: progress.min(1.0),
        };
        if progress >= 1.0 {
            let xs: Vec<f32> = self.samples.iter().map(|s| s[0]).collect();
            let ys: Vec<f32> = self.samples.iter().map(|s| s[1]).collect();
            let (Some((x, sd)), Some((y, _))) = (mean_stddev(&xs), mean_stddev(&ys)) else {
                return events;
            };
            if step == Step::Centre {
                self.centre = Some([x, y]);
            }
            self.values[self.index] = Some(x);
            self.status = Status::Captured;
            self.captured_at = Some(now_us);
            self.reset_hold();
            events.push(Event::Captured {
                step,
                value: x,
                stddev: sd,
            });
        }
        events
    }

    fn reset_hold(&mut self) {
        self.holding_since = None;
        self.samples.clear();
    }

    fn advance(&mut self, events: &mut Vec<Event>) {
        self.index += 1;
        self.retry = None;
        if self.index < STEPS.len() {
            events.push(Event::Step {
                index: self.index,
                step: STEPS[self.index],
            });
            self.status = Status::NoHand;
            return;
        }
        let v = |i: usize| self.values[i].unwrap_or(f32::NAN);
        let samples = Samples {
            left: v(1),
            right: v(2),
            top: v(3),
            bottom: v(4),
            pinch_open: v(5),
            pinch_closed: v(6),
            space: self.space,
        };
        match Calibration::from_samples(samples, self.measured_at) {
            Ok(calibration) => {
                self.status = Status::Done;
                self.done = Some(calibration);
                events.push(Event::Done(calibration));
            }
            Err(rejected) => {
                let first = match rejected {
                    Rejected::Narrow(_) => 1,
                    Rejected::Short(_) => 3,
                    Rejected::Pinch(_) => 5,
                };
                for value in &mut self.values[first..] {
                    *value = None;
                }
                let reason = rejected.to_string();
                self.retry = Some(reason.clone());
                events.push(Event::Retry { reason });
                self.index = first;
                self.status = Status::NoHand;
                events.push(Event::Step {
                    index: first,
                    step: STEPS[first],
                });
            }
        }
    }

    /// The guidance for an output `size` logical pixels wide and tall, showing `hand`.
    pub fn display_list(&self, hand: Option<&HandState>, size: [f32; 2]) -> DisplayList {
        self.display_list_scaled(hand, size, size[1] / 1080.0)
    }

    /// The guidance on a canvas `size` wide and tall (one output, or the whole desk plane of
    /// `handos layout`), with text and markers scaled by `ui` (1.0 suits a 1080-pixel screen).
    pub fn display_list_scaled(
        &self,
        hand: Option<&HandState>,
        size: [f32; 2],
        ui: f32,
    ) -> DisplayList {
        let [w, h] = size;
        let s = ui.clamp(0.5, 3.0);
        let to_screen = |p: [f32; 2]| [p[0] * w, p[1] * h];
        let mut list = DisplayList::default();
        let hand_name = self.hand_name();
        let hand = hand.filter(|h| h.role == self.role && h.quality != Quality::Lost);
        // The aim point moves over the whole canvas so every reach shows; the hand keeps its
        // shape around it, drawn at the size it has at runtime (0.6 of the screen's height per
        // camera picture height).
        let unit = [0.6 * 1080.0 * s * self.aspect, 0.6 * 1080.0 * s];
        let rigid = |hand: &HandState, p: [f32; 2]| {
            let aim = fingertips(&hand.image);
            let at = to_screen(aim);
            [
                at[0] + unit[0] * (p[0] - aim[0]),
                at[1] + unit[1] * (p[1] - aim[1]),
            ]
        };

        // Edges captured so far.
        let edge = [0.35, 0.85, 1.0, 0.8];
        for (i, value) in self.values.iter().enumerate().take(5).skip(1) {
            if let Some(v) = value {
                let (a, b) = if i <= 2 {
                    ([v * w, 0.0], [v * w, h])
                } else {
                    ([0.0, v * h], [w, v * h])
                };
                list.0.push(line(a, b, 3.0 * s, edge));
            }
        }
        if let Some(c) = self.centre {
            list.0.extend(cross(to_screen(c), 18.0 * s, 3.0 * s, edge));
        }

        let step = self.step();
        let accent = match self.status {
            Status::NoHand => RED,
            Status::Move => ORANGE,
            Status::Hold { .. } => YELLOW,
            Status::Captured | Status::Done => GREEN,
        };

        // The step's marker: where to go.
        if let Some(step) = step {
            let c = self.centre.map_or([w / 2.0, h / 2.0], to_screen);
            let dash = |a: [f32; 2], b: [f32; 2]| dashed(a, b, 18.0 * s, 4.0 * s, ORANGE);
            let arrow_len = 200.0 * s;
            match step {
                // Any comfortable position will do; the ring around the palm is the guide.
                Step::Centre => {}
                Step::Left => {
                    let x = (c[0] - EDGE_X * w).max(0.0);
                    list.0.extend(dash([x, 0.0], [x, h]));
                    // In the lower third, clear of a hand held at chest height.
                    let from = [x - 40.0 * s, h * 0.8];
                    list.0.extend(arrow(
                        from,
                        [(from[0] - arrow_len).max(20.0 * s), from[1]],
                        12.0 * s,
                        ORANGE,
                    ));
                }
                Step::Right => {
                    let x = (c[0] + EDGE_X * w).min(w);
                    list.0.extend(dash([x, 0.0], [x, h]));
                    let from = [x + 40.0 * s, h * 0.8];
                    list.0.extend(arrow(
                        from,
                        [(from[0] + arrow_len).min(w - 20.0 * s), from[1]],
                        12.0 * s,
                        ORANGE,
                    ));
                }
                Step::Top => {
                    let y = (c[1] - EDGE_Y * h).max(0.0);
                    list.0.extend(dash([0.0, y], [w, y]));
                    let from = [w * 0.82, y - 30.0 * s];
                    list.0.extend(arrow(
                        from,
                        [from[0], (from[1] - arrow_len).max(20.0 * s)],
                        12.0 * s,
                        ORANGE,
                    ));
                }
                Step::Bottom => {
                    let y = (c[1] + EDGE_Y * h).min(h);
                    list.0.extend(dash([0.0, y], [w, y]));
                    let from = [w * 0.82, y + 30.0 * s];
                    list.0.extend(arrow(
                        from,
                        [from[0], (from[1] + arrow_len).min(h - 20.0 * s)],
                        12.0 * s,
                        ORANGE,
                    ));
                }
                Step::PinchOpen | Step::PinchClosed => {
                    // The thumb–index gap, coloured by whether it is open or closed enough.
                    if let Some(hand) = hand {
                        let in_place = self.measure(step, hand).is_some_and(|(_, ok)| ok);
                        let a = rigid(hand, [hand.image[4][0], hand.image[4][1]]);
                        let b = rigid(hand, [hand.image[8][0], hand.image[8][1]]);
                        let colour = if in_place { GREEN } else { ORANGE };
                        list.0.push(line(a, b, 8.0 * s, colour));
                        let label = if step == Step::PinchOpen {
                            "OPEN"
                        } else {
                            "PINCH"
                        };
                        list.0.extend(text_centered(
                            label,
                            (a[0] + b[0]) / 2.0,
                            (a[1].min(b[1]) - 70.0 * s).max(10.0),
                            32.0 * s,
                            colour,
                        ));
                    }
                }
            }
        }

        // The hand, in proportion, around its aim point.
        if let Some(hand) = hand {
            let points: [[f32; 2]; 21] =
                std::array::from_fn(|i| rigid(hand, [hand.image[i][0], hand.image[i][1]]));
            let style = Style {
                line_width: 4.0,
                joint_radius: 5.0,
                ..Style::overlay()
            }
            .scaled(s);
            list.extend(skeleton(&points, style));
            let palm = to_screen(fingertips(&hand.image));
            let progress = match self.status {
                Status::Hold { progress } => progress,
                Status::Captured | Status::Done => 1.0,
                _ => 0.0,
            };
            list.0
                .extend(ring(palm, 56.0 * s, progress, 6.0 * s, accent, DIM));
            list.0.push(Prim::Dot {
                at: palm,
                radius: 10.0 * s,
                rgba: accent,
            });
        }

        // The box, once measured.
        if let Some(c) = &self.done {
            let [[l, t], [r, b]] = c.hand_box;
            list.0
                .extend(rect([l * w, t * h], [r * w, b * h], 5.0 * s, GREEN));
        }

        // The text panel.
        let total = STEPS.len();
        let (title, body) = match (step, &self.done) {
            (_, Some(_)) => (
                "CALIBRATION SAVED".to_owned(),
                "Your box and pinch are in use now. The pointer comes back in a moment.".to_owned(),
            ),
            (Some(step), None) => (
                format!("HANDOS CALIBRATION - STEP {} OF {total}", self.index + 1),
                match &self.retry {
                    Some(reason) => format!("Again: {reason}. {}", step.instruction(hand_name)),
                    None => step.instruction(hand_name),
                },
            ),
            (None, None) => (String::new(), String::new()),
        };
        let status = self.status.label(hand_name);
        list.0.extend(panel(
            &title,
            &body,
            &status,
            accent,
            "Ctrl-C in the terminal cancels",
            w,
            s,
        ));
        list
    }
}

const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 0.95];
const LIGHT: [f32; 4] = [0.85, 0.88, 0.92, 0.95];
const GREY: [f32; 4] = [0.6, 0.63, 0.68, 0.9];
const DIM: [f32; 4] = [1.0, 1.0, 1.0, 0.25];
const PANEL: [f32; 4] = [0.05, 0.06, 0.08, 0.82];
const ORANGE: [f32; 4] = [0.98, 0.62, 0.22, 1.0];
const YELLOW: [f32; 4] = [1.0, 0.85, 0.25, 1.0];
const GREEN: [f32; 4] = [0.3, 0.85, 0.45, 1.0];
const RED: [f32; 4] = [0.95, 0.35, 0.32, 1.0];

fn line(a: [f32; 2], b: [f32; 2], width: f32, rgba: [f32; 4]) -> Prim {
    Prim::Line { a, b, width, rgba }
}

fn cross(c: [f32; 2], r: f32, width: f32, rgba: [f32; 4]) -> [Prim; 2] {
    [
        line([c[0] - r, c[1]], [c[0] + r, c[1]], width, rgba),
        line([c[0], c[1] - r], [c[0], c[1] + r], width, rgba),
    ]
}

fn arrow(from: [f32; 2], to: [f32; 2], width: f32, rgba: [f32; 4]) -> [Prim; 3] {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let len = dx.hypot(dy).max(1e-3);
    let (ux, uy) = (dx / len, dy / len);
    let head = len.min(width * 6.0);
    let wing = |sign: f32| {
        [
            to[0] - ux * head - uy * head * 0.6 * sign,
            to[1] - uy * head + ux * head * 0.6 * sign,
        ]
    };
    [
        line(from, to, width, rgba),
        line(to, wing(1.0), width, rgba),
        line(to, wing(-1.0), width, rgba),
    ]
}

fn dashed(a: [f32; 2], b: [f32; 2], dash: f32, width: f32, rgba: [f32; 4]) -> Vec<Prim> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy).max(1e-3);
    let n = (len / (dash * 2.0)).floor().max(1.0) as usize;
    (0..n)
        .map(|i| {
            let t0 = i as f32 * 2.0 * dash / len;
            let t1 = ((i as f32 * 2.0 + 1.0) * dash / len).min(1.0);
            line(
                [a[0] + dx * t0, a[1] + dy * t0],
                [a[0] + dx * t1, a[1] + dy * t1],
                width,
                rgba,
            )
        })
        .collect()
}

/// A ring of dots, the first `progress` of them (clockwise from the top) in `on`.
fn ring(c: [f32; 2], r: f32, progress: f32, dot: f32, on: [f32; 4], off: [f32; 4]) -> Vec<Prim> {
    const N: usize = 32;
    let lit = (progress.clamp(0.0, 1.0) * N as f32).round() as usize;
    (0..N)
        .map(|i| {
            let a = i as f32 / N as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            Prim::Dot {
                at: [c[0] + r * a.cos(), c[1] + r * a.sin()],
                radius: dot,
                rgba: if i < lit { on } else { off },
            }
        })
        .collect()
}

fn rect(a: [f32; 2], b: [f32; 2], width: f32, rgba: [f32; 4]) -> [Prim; 4] {
    [
        line(a, [b[0], a[1]], width, rgba),
        line([b[0], a[1]], b, width, rgba),
        line(b, [a[0], b[1]], width, rgba),
        line([a[0], b[1]], a, width, rgba),
    ]
}

/// A dark band at the top with a title, the wrapped instruction, a status line and a footer.
fn panel(
    title: &str,
    body: &str,
    status: &str,
    accent: [f32; 4],
    footer: &str,
    w: f32,
    s: f32,
) -> Vec<Prim> {
    let (title_size, body_size, small) = (30.0 * s, 24.0 * s, 16.0 * s);
    // Caps-only stroke text needs more air between lines than a normal font.
    let line_gap = 0.85 * body_size;
    let section_gap = 1.4 * body_size;
    let pad = 30.0 * s;
    let width = (w * 0.7).max(400.0 * s).min(w - 40.0 * s);
    let lines = wrap(&body.to_uppercase(), body_size, width - 120.0 * s);
    let body_height =
        lines.len() as f32 * body_size + lines.len().saturating_sub(1) as f32 * line_gap;
    let height = pad
        + title_size
        + section_gap
        + body_height
        + section_gap
        + body_size
        + line_gap
        + small
        + pad;
    let top = 30.0 * s;
    let cx = w / 2.0;
    // A thick line is a band with round ends; make it as tall as the panel.
    let half = (width / 2.0 - height / 2.0).max(0.0);
    let mut out = vec![line(
        [cx - half, top + height / 2.0],
        [cx + half, top + height / 2.0],
        height,
        PANEL,
    )];
    let mut y = top + pad;
    out.extend(text_centered(
        &title.to_uppercase(),
        cx,
        y,
        title_size,
        WHITE,
    ));
    y += title_size + section_gap;
    for l in &lines {
        out.extend(text_centered(l, cx, y, body_size, LIGHT));
        y += body_size + line_gap;
    }
    y += section_gap - line_gap;
    out.extend(text_centered(
        &status.to_uppercase(),
        cx,
        y,
        body_size,
        accent,
    ));
    y += body_size + line_gap;
    out.extend(text_centered(&footer.to_uppercase(), cx, y, small, GREY));
    out
}

/// What screen `i` shows while `handos layout` arranges `arrangement`: a border (green when it
/// is the one being moved), its number, name and size, and at each edge that touches another
/// screen, an arrow naming that screen. This is how the arrangement is checked against the desk.
pub fn layout_preview(
    arrangement: &crate::layout::Arrangement,
    i: usize,
    selected: bool,
    size: [f32; 2],
) -> DisplayList {
    use crate::layout::Side;
    let [w, h] = size;
    let s = (h / 1080.0).clamp(0.5, 3.0);
    let screen = &arrangement.screens[i];
    let mut list = DisplayList::default();
    let border = if selected { GREEN } else { ORANGE };
    let inset = 6.0 * s;
    list.0.extend(rect(
        [inset, inset],
        [w - inset, h - inset],
        (if selected { 12.0 } else { 6.0 }) * s,
        border,
    ));
    let big = 160.0 * s;
    let band = big + 260.0 * s;
    let half = (w * 0.25 - band / 2.0).max(0.0);
    list.0.push(line(
        [w / 2.0 - half, h / 2.0],
        [w / 2.0 + half, h / 2.0],
        band,
        PANEL,
    ));
    let top = h / 2.0 - band / 2.0 + 50.0 * s;
    list.0.extend(text_centered(
        &(i + 1).to_string(),
        w / 2.0,
        top,
        big,
        border,
    ));
    list.0.extend(text_centered(
        &screen.name.to_uppercase(),
        w / 2.0,
        top + big + 30.0 * s,
        40.0 * s,
        WHITE,
    ));
    list.0.extend(text_centered(
        &format!(
            "{:.1} IN - {:.0} X {:.0} MM",
            screen.diagonal_inches(),
            screen.width,
            screen.height
        ),
        w / 2.0,
        top + big + 90.0 * s,
        22.0 * s,
        LIGHT,
    ));
    let neighbours = arrangement.neighbours(i);
    if neighbours.is_empty() && arrangement.screens.len() > 1 {
        list.0.extend(text_centered(
            "NOT TOUCHING ANY OTHER SCREEN",
            w / 2.0,
            top + big + 140.0 * s,
            22.0 * s,
            RED,
        ));
    }
    let size_text = 30.0 * s;
    for (side, j) in neighbours {
        let label = format!(
            "{} {}",
            arrangement.screens[j].name.to_uppercase(),
            side.word().to_uppercase()
        );
        let tw = text_width(&label, size_text);
        let (from, to, text_at) = match side {
            Side::Above => (
                [w / 2.0, 200.0 * s],
                [w / 2.0, 40.0 * s],
                [w / 2.0 - tw / 2.0, 220.0 * s],
            ),
            Side::Below => (
                [w / 2.0, h - 200.0 * s],
                [w / 2.0, h - 40.0 * s],
                [w / 2.0 - tw / 2.0, h - 260.0 * s],
            ),
            Side::Left => (
                [200.0 * s, h / 2.0],
                [40.0 * s, h / 2.0],
                [60.0 * s, h / 2.0 + 60.0 * s],
            ),
            Side::Right => (
                [w - 200.0 * s, h / 2.0],
                [w - 40.0 * s, h / 2.0],
                [w - 60.0 * s - tw, h / 2.0 + 60.0 * s],
            ),
        };
        list.0.extend(arrow(from, to, 14.0 * s, ORANGE));
        list.0.extend(text(&label, text_at, size_text, WHITE));
    }
    list
}

/// What `calibrate.identify` shows on output `number` (1-based): a big number and its name.
pub fn identify(number: usize, name: &str, size: [f32; 2]) -> DisplayList {
    let [w, h] = size;
    let s = (h / 1080.0).clamp(0.5, 3.0);
    let big = (h * 0.35).min(w * 0.4);
    let label = number.to_string();
    let name = name.to_uppercase();
    let mut list = DisplayList::default();
    let band = big + 220.0 * s;
    let half_width = text_width(&label, big).max(text_width(&name, 40.0 * s)) / 2.0 + 120.0 * s;
    let half = (half_width - band / 2.0).max(0.0);
    list.0.push(line(
        [w / 2.0 - half, h / 2.0],
        [w / 2.0 + half, h / 2.0],
        band,
        PANEL,
    ));
    let top = h / 2.0 - big / 2.0 - 50.0 * s;
    list.0
        .extend(text_centered(&label, w / 2.0, top, big, ORANGE));
    list.0.extend(text_centered(
        &name,
        w / 2.0,
        top + big + 40.0 * s,
        40.0 * s,
        WHITE,
    ));
    list.0.extend(text(
        "HANDOS: CHOOSE THIS SCREEN IN THE TERMINAL",
        [24.0 * s, h - 60.0 * s],
        20.0 * s,
        GREY,
    ));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A still right hand with its palm centre at `palm` (image units) and the thumb tip `gap`
    /// image units from the index tip. One hand unit is 0.1 here.
    fn hand(palm: [f32; 2], gap: f32) -> HandState {
        let mut image = [[palm[0], palm[1], 0.0]; 21];
        // hu_screen = |p5 - p17| = 0.1; the palm centre stays at `palm`.
        image[5][0] += 0.05;
        image[17][0] -= 0.05;
        image[4][1] -= gap / 2.0;
        image[8][1] += gap / 2.0;
        HandState {
            role: Role::Right,
            track_id: 1,
            quality: Quality::Tracked,
            image,
            world: None,
            raw: (image, None),
            velocity: [[0.0; 2]; 21],
            t_capture_us: 0,
            aspect: 4.0 / 3.0,
        }
    }

    /// Feeds `hand` at 30 fps for `seconds` from `t`; returns the events and the new time.
    fn hold(flow: &mut Flow, h: &HandState, t: u64, seconds: f64) -> (Vec<Event>, u64) {
        let mut events = Vec::new();
        let mut now = t;
        while now < t + (seconds * 1e6) as u64 {
            events.extend(flow.update(Some(h), now));
            now += 33_333;
        }
        (events, now)
    }

    fn captured(events: &[Event]) -> Vec<Step> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Captured { step, .. } => Some(*step),
                _ => None,
            })
            .collect()
    }

    fn flow() -> Flow {
        Flow::new(Role::Right, PinchSpace::Image, 0.5, 1_763_600_000)
    }

    /// One pose per step. The edge poses keep the open hand's gap: the open step may start
    /// while the last edge pose is still held, and an open hand there is a fair capture.
    fn full_run() -> [HandState; 7] {
        [
            hand([0.5, 0.5], 0.12),
            hand([0.25, 0.5], 0.12),
            hand([0.78, 0.5], 0.12),
            hand([0.5, 0.28], 0.12),
            hand([0.5, 0.72], 0.12),
            hand([0.5, 0.5], 0.12), // open: 1.2 hu
            hand([0.5, 0.5], 0.01), // closed: 0.1 hu
        ]
    }

    #[test]
    fn a_full_hands_free_run_produces_the_calibration() {
        let mut f = flow();
        let mut t = 0;
        let mut all = Vec::new();
        for h in full_run() {
            let (events, now) = hold(&mut f, &h, t, 1.5);
            all.extend(events);
            t = now;
        }
        assert_eq!(captured(&all), STEPS);
        let Some(Event::Done(c)) = all.last() else {
            panic!("no result: {all:?}")
        };
        let expected = [0.25, 0.28, 0.78, 0.72];
        let got = [
            c.hand_box[0][0],
            c.hand_box[0][1],
            c.hand_box[1][0],
            c.hand_box[1][1],
        ];
        assert!(
            got.iter().zip(expected).all(|(g, e)| (g - e).abs() < 1e-4),
            "{got:?}"
        );
        assert!((c.pinch.open_hu - 1.2).abs() < 1e-3);
        assert!((c.pinch.closed_hu - 0.1).abs() < 1e-3);
        assert_eq!(f.status(), Status::Done);
        assert_eq!(f.result(), Some(c));
    }

    #[test]
    fn an_edge_waits_until_the_hand_crosses_the_line() {
        let mut f = flow();
        let (_, t) = hold(&mut f, &hand([0.5, 0.5], 0.1), 0, 1.5);
        assert_eq!(f.step(), Some(Step::Left));
        // Still, but only 0.05 left of the centre: not far enough.
        let (events, t) = hold(&mut f, &hand([0.45, 0.5], 0.1), t, 3.0);
        assert!(captured(&events).is_empty());
        assert_eq!(f.status(), Status::Move);
        let (events, _) = hold(&mut f, &hand([0.3, 0.5], 0.1), t, 1.0);
        assert_eq!(captured(&events), [Step::Left]);
    }

    #[test]
    fn moving_or_losing_the_hand_restarts_the_hold() {
        let mut f = flow();
        let still = hand([0.5, 0.5], 0.1);
        f.update(Some(&still), 0);
        f.update(Some(&still), 300_000);
        assert!(matches!(f.status(), Status::Hold { progress } if progress > 0.5));
        f.update(None, 333_000);
        assert_eq!(f.status(), Status::NoHand);
        let mut moving = still.clone();
        moving.velocity = [[0.2, 0.0]; 21]; // 2 hu/s
        f.update(Some(&moving), 366_000);
        assert_eq!(f.status(), Status::Hold { progress: 0.0 });
        assert!(captured(&f.update(Some(&still), 400_000)).is_empty());
    }

    #[test]
    fn a_half_closed_pinch_is_not_taken_as_closed() {
        let mut f = flow();
        let mut t = 0;
        for h in &full_run()[..6] {
            t = hold(&mut f, h, t, 1.5).1;
        }
        assert_eq!(f.step(), Some(Step::PinchClosed));
        // 0.7 hu is more than 0.45 × 1.2: the fingers are only half closed.
        let (events, _) = hold(&mut f, &hand([0.5, 0.5], 0.07), t, 2.0);
        assert!(captured(&events).is_empty());
        assert_eq!(f.status(), Status::Move);
    }

    #[test]
    fn the_other_hand_is_ignored() {
        let mut f = flow();
        let mut left = hand([0.5, 0.5], 0.1);
        left.role = Role::Left;
        let (events, _) = hold(&mut f, &left, 0, 2.0);
        assert!(captured(&events).is_empty());
        assert_eq!(f.status(), Status::NoHand);
    }

    #[test]
    fn the_screens_fit_the_instance_budget() {
        let mut f = flow();
        let h = hand([0.5, 0.5], 0.1);
        let lists = [
            f.display_list(None, [1280.0, 720.0]),
            f.display_list(Some(&h), [1920.0, 1080.0]),
        ];
        let mut t = 0;
        for step in full_run() {
            t = hold(&mut f, &step, t, 1.5).1;
        }
        let done = f.display_list(Some(&h), [3840.0, 2160.0]);
        let id = identify(2, "HDMI-A-1", [2560.0, 1440.0]);
        for list in lists.iter().chain([&done, &id]) {
            assert!(list.0.len() > 50, "guidance drawn: {}", list.0.len());
            assert!(list.0.len() < 4096, "within the GPU instance budget");
        }
    }
}

//! What handOs itself shows, on top of everything scripts draw: the mode badge, toasts, pinch
//! dots, hold rings, the recording sign and the HUD.

use std::sync::Arc;

use handos_model::{P2, Rgba, command::Level, item::TextAlign, snapshot::OutputView};
use handos_render::{DisplayList, Measure, Panel, Prim, TextRun};

use crate::{
    draw::{ACCENT, alpha, plain},
    geometry::{place, within},
    value::seconds,
};

const PANEL: Rgba = [0.05, 0.06, 0.08, 0.82];
const TEXT: Rgba = [1.0, 1.0, 1.0, 0.95];
const QUIET: Rgba = [0.72, 0.76, 0.82, 1.0];
const AMBER: Rgba = [1.0, 0.72, 0.25, 1.0];
const RED: Rgba = [1.0, 0.33, 0.31, 1.0];

/// Pixels between the panels and the edge of the output.
const MARGIN: f32 = 16.0;
const PAD: P2 = [14.0, 8.0];
/// The coloured dot at the start of a panel, and the room it takes.
const DOT: f32 = 4.0;
const DOT_ROOM: f32 = 16.0;

const BADGE_BRIGHT_S: f32 = 4.0;
const BADGE_FADE_S: f32 = 0.8;
const PINCH_S: f32 = 0.3;
const TOAST_S: f32 = 4.0;
const ERROR_S: f32 = 8.0;
const TOAST_IN_S: f32 = 0.15;
const TOAST_OUT_S: f32 = 0.35;
const TOAST_WIDTH: f32 = 460.0;
const MAX_TOASTS: usize = 4;
const MAX_TOAST_TEXT: usize = 600;
const MAX_PINCHES: usize = 8;

/// What a script has left switched on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    pub pinch_dot: bool,
    pub hold_ring: bool,
    pub hover: bool,
    pub hands: bool,
}

impl Default for Switches {
    fn default() -> Self {
        Self {
            pinch_dot: true,
            hold_ring: true,
            hover: true,
            hands: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Normal,
    Asleep,
    Warning,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Badge {
    pub text: String,
    pub tone: Tone,
}

/// Text that is laid out when it changes, not on every frame.
#[derive(Debug)]
struct Label {
    run: Arc<TextRun>,
    size: Option<P2>,
}

impl Label {
    fn new(text: impl Into<String>, size: f32) -> Self {
        Self::of(TextRun {
            text: text.into(),
            font: None,
            size,
            max_width: None,
            align: TextAlign::Left,
        })
    }

    fn of(run: TextRun) -> Self {
        Self {
            run: Arc::new(run),
            size: None,
        }
    }

    fn wrap(&mut self, width: f32) {
        if self.run.max_width != Some(width) {
            *self = Self::of(TextRun {
                max_width: Some(width),
                ..(*self.run).clone()
            });
        }
    }

    fn size(&mut self, measure: &mut dyn Measure) -> P2 {
        *self
            .size
            .get_or_insert_with(|| measure.measure(&self.run).map(|v| within(v, 0.0, 1e5)))
    }

    fn draw(&self, center: P2, rgba: Rgba, out: &mut DisplayList) {
        out.0.push(Prim::Text {
            run: self.run.clone(),
            center,
            scale: 1.0,
            rotation: 0.0,
            rgba,
        });
    }
}

#[derive(Debug)]
struct Toast {
    text: String,
    level: Level,
    count: u32,
    /// When it appeared, and when it was last repeated.
    since_us: u64,
    renewed_us: u64,
    label: Label,
}

impl Toast {
    fn relabel(&mut self) {
        let text = if self.count > 1 {
            format!("{}  ×{}", self.text, self.count)
        } else {
            self.text.clone()
        };
        self.label = Label::new(text, 15.0);
    }

    fn life(&self) -> f32 {
        if self.level == Level::Error {
            ERROR_S
        } else {
            TOAST_S
        }
    }

    fn opacity(&self, now_us: u64) -> f32 {
        let left = self.life() - seconds(self.renewed_us, now_us);
        let shown = seconds(self.since_us, now_us) / TOAST_IN_S;
        (left / TOAST_OUT_S).min(shown).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Default)]
pub struct Feedback {
    switches: Switches,
    pinches: Vec<(P2, u64)>,
    rings: Vec<(P2, f32)>,
    badge: Option<(Badge, Label)>,
    /// When the badge changed; the first render after a change finds out.
    badge_us: Option<u64>,
    toasts: Vec<Toast>,
    recording: Option<Label>,
    hud: Option<Label>,
    /// Something changed since the last render.
    dirty: bool,
    busy: bool,
}

impl Feedback {
    /// Turns built-in feedback off or back on.
    pub fn switch(&mut self, change: &handos_model::command::Feedback) {
        let on = &mut self.switches;
        on.pinch_dot = change.pinch_dot.unwrap_or(on.pinch_dot);
        on.hold_ring = change.hold_ring.unwrap_or(on.hold_ring);
        on.hover = change.hover.unwrap_or(on.hover);
        on.hands = change.hands.unwrap_or(on.hands);
        self.dirty = true;
    }

    /// All switches back on.
    pub fn reset(&mut self) {
        self.switches = Switches::default();
        self.dirty = true;
    }

    pub fn on(&self) -> Switches {
        self.switches
    }

    /// A pinch began.
    pub fn pinch(&mut self, at: P2, now_us: u64) {
        if let Some(at) = place(at).filter(|_| self.switches.pinch_dot) {
            if self.pinches.len() >= MAX_PINCHES {
                self.pinches.remove(0);
            }
            self.pinches.push((at, now_us));
            self.dirty = true;
        }
    }

    /// The holds counting down right now, each with how far it is (0..=1). Replaces the ones
    /// given before.
    pub fn rings(&mut self, rings: impl Iterator<Item = (P2, f32)>) {
        let before = self.rings.len();
        self.rings.clear();
        self.rings
            .extend(rings.filter_map(|(at, t)| Some((place(at)?, within(t, 0.0, 1.0)))));
        self.dirty |= before + self.rings.len() > 0;
    }

    pub fn badge(&mut self, badge: Badge) {
        if self.badge.as_ref().is_none_or(|(shown, _)| *shown != badge) {
            let label = Label::new(badge.text.clone(), 13.0);
            self.badge = Some((badge, label));
            self.badge_us = None;
            self.dirty = true;
        }
    }

    /// Shows a message for a few seconds. One that is still on screen counts up instead of
    /// appearing twice.
    pub fn toast(&mut self, text: &str, level: Level, now_us: u64) {
        let text = match text.char_indices().nth(MAX_TOAST_TEXT) {
            Some((end, _)) => format!("{}…", &text[..end]),
            None => text.to_owned(),
        };
        self.expire(now_us);
        self.dirty = true;
        let same = |toast: &&mut Toast| toast.text == text && toast.level == level;
        if let Some(toast) = self.toasts.iter_mut().find(same) {
            toast.count = toast.count.saturating_add(1);
            toast.renewed_us = now_us;
            toast.relabel();
            return;
        }
        if self.toasts.len() >= MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            label: Label::new(text.clone(), 15.0),
            text,
            level,
            count: 1,
            since_us: now_us,
            renewed_us: now_us,
        });
    }

    /// The microphone is on. No switch hides this sign.
    pub fn recording(&mut self, on: bool) {
        if self.recording.is_some() != on {
            self.recording = on.then(|| Label::new("mic", 13.0));
            self.dirty = true;
        }
    }

    pub fn hud(&mut self, lines: Option<Vec<String>>) {
        let text = lines.map(|lines| lines.join("\n"));
        let shown = self.hud.as_ref().map(|label| label.run.text.as_str());
        if shown != text.as_deref() {
            self.hud = text.map(|text| {
                Label::of(TextRun {
                    text,
                    font: Some("monospace".into()),
                    size: 13.0,
                    max_width: None,
                    align: TextAlign::Left,
                })
            });
            self.dirty = true;
        }
    }

    pub fn render(
        &mut self,
        outputs: &[OutputView],
        now_us: u64,
        measure: &mut dyn Measure,
        out: &mut DisplayList,
    ) {
        self.expire(now_us);
        self.dirty = false;
        self.busy = !self.pinches.is_empty() || !self.toasts.is_empty() || self.recording.is_some();
        if self.switches.hold_ring {
            for (at, t) in &self.rings {
                ring(*at, *t, out);
            }
        }
        if self.switches.pinch_dot {
            for (at, since) in &self.pinches {
                dot(*at, seconds(*since, now_us) / PINCH_S, out);
            }
        }
        let primary = outputs.iter().find(|output| output.primary);
        let Some(output) = primary.or_else(|| outputs.first()) else {
            return;
        };
        let [x, y, w, _] = output.rect;
        self.draw_hud([x + MARGIN, y + MARGIN], measure, out);
        let left = self.draw_badge([x + w - MARGIN, y + MARGIN], now_us, measure, out);
        self.draw_recording([left, y + MARGIN], now_us, measure, out);
        self.draw_toasts(output, now_us, measure, out);
    }

    /// The next frame will look different.
    pub fn animating(&self) -> bool {
        self.dirty || self.busy
    }

    fn expire(&mut self, now_us: u64) {
        self.pinches
            .retain(|(_, since)| seconds(*since, now_us) < PINCH_S);
        self.toasts
            .retain(|toast| seconds(toast.renewed_us, now_us) < toast.life());
    }

    fn draw_hud(&mut self, [x, y]: P2, measure: &mut dyn Measure, out: &mut DisplayList) {
        let Some(label) = &mut self.hud else { return };
        let [w, h] = label.size(measure);
        let size = [w + 2.0 * PAD[0], h + 2.0 * PAD[1]];
        let center = [x + size[0] / 2.0, y + size[1] / 2.0];
        out.0
            .push(Prim::Rect(plain(center, size, 8.0, alpha(PANEL, 0.95))));
        label.draw(center, TEXT, out);
    }

    /// Draws the badge with its top right corner at `corner`; returns where the next pill ends.
    fn draw_badge(
        &mut self,
        corner: P2,
        now_us: u64,
        measure: &mut dyn Measure,
        out: &mut DisplayList,
    ) -> f32 {
        let Some((badge, label)) = &mut self.badge else {
            return corner[0];
        };
        let since = *self.badge_us.get_or_insert(now_us);
        let faded = ((seconds(since, now_us) - BADGE_BRIGHT_S) / BADGE_FADE_S).clamp(0.0, 1.0);
        self.busy |= faded < 1.0;
        let (dot, faint) = match badge.tone {
            Tone::Normal => (ACCENT, 0.35),
            // Asleep, nothing at all stays on the screen.
            Tone::Asleep => (QUIET, 0.0),
            // Something is wrong for as long as it shows.
            Tone::Warning => (AMBER, 0.75),
        };
        let k = 1.0 + (faint - 1.0) * faded;
        if k <= 0.0 {
            return corner[0];
        }
        let rgba = if badge.tone == Tone::Asleep {
            QUIET
        } else {
            TEXT
        };
        pill(corner, label, dot, rgba, k, measure, out)
    }

    fn draw_recording(
        &mut self,
        corner: P2,
        now_us: u64,
        measure: &mut dyn Measure,
        out: &mut DisplayList,
    ) {
        let Some(label) = &mut self.recording else {
            return;
        };
        // One breath in two seconds; never dark.
        let phase = (now_us % 2_000_000) as f32 / 2_000_000.0 * std::f32::consts::TAU;
        let red = alpha(RED, 0.75 + 0.25 * phase.cos());
        pill(corner, label, red, TEXT, 1.0, measure, out);
    }

    fn draw_toasts(
        &mut self,
        output: &OutputView,
        now_us: u64,
        measure: &mut dyn Measure,
        out: &mut DisplayList,
    ) {
        let [x, y, w, _] = output.rect;
        let width = TOAST_WIDTH
            .min(w - 2.0 * (MARGIN + PAD[0]) - DOT_ROOM)
            .max(40.0);
        let mut top = y + MARGIN;
        for toast in &mut self.toasts {
            let opacity = toast.opacity(now_us);
            toast.label.wrap(width);
            let [tw, th] = toast.label.size(measure);
            let size = [tw + 2.0 * PAD[0] + DOT_ROOM, th + 2.0 * (PAD[1] + 2.0)];
            let center = [x + w / 2.0, top + size[1] / 2.0];
            let color = match toast.level {
                Level::Info => ACCENT,
                Level::Warn => AMBER,
                Level::Error => RED,
            };
            out.0.push(Prim::Rect(Panel {
                border: alpha(color, 0.45 * opacity),
                border_width: 1.0,
                ..plain(center, size, 12.0, alpha(PANEL, opacity))
            }));
            out.0.push(Prim::Dot {
                at: [center[0] - size[0] / 2.0 + PAD[0] + DOT, center[1]],
                radius: DOT,
                rgba: alpha(color, opacity),
            });
            let text = [center[0] + DOT_ROOM / 2.0, center[1]];
            toast.label.draw(text, alpha(TEXT, opacity), out);
            top += size[1] + 8.0;
        }
    }
}

/// A dark capsule with a coloured dot and a word, its top right corner at `corner`. Returns
/// where a neighbour to its left ends.
fn pill(
    corner: P2,
    label: &mut Label,
    dot: Rgba,
    text: Rgba,
    opacity: f32,
    measure: &mut dyn Measure,
    out: &mut DisplayList,
) -> f32 {
    let [w, h] = label.size(measure);
    let size = [w + 2.0 * PAD[0] + DOT_ROOM, h + 2.0 * (PAD[1] - 2.0)];
    let left = corner[0] - size[0];
    let center = [left + size[0] / 2.0, corner[1] + size[1] / 2.0];
    out.0.push(Prim::Rect(plain(
        center,
        size,
        size[1] / 2.0,
        alpha(PANEL, opacity),
    )));
    out.0.push(Prim::Dot {
        at: [left + PAD[0] + DOT, center[1]],
        radius: DOT,
        rgba: alpha(dot, opacity),
    });
    label.draw(
        [center[0] + DOT_ROOM / 2.0, center[1]],
        alpha(text, opacity),
        out,
    );
    left - 8.0
}

/// A ring that closes clockwise around the gesture that is being held.
fn ring(at: P2, progress: f32, out: &mut DisplayList) {
    let around = |rgba, width| Panel {
        border: rgba,
        border_width: width,
        ..plain(at, [56.0; 2], 0.0, [0.0; 4])
    };
    out.0.push(Prim::Ellipse {
        panel: around([0.05, 0.06, 0.08, 0.55], 6.0),
        sweep: 1.0,
    });
    if progress > 0.0 {
        out.0.push(Prim::Ellipse {
            panel: around(ACCENT, 5.0),
            sweep: progress,
        });
    }
}

/// A dot that flies open and is gone.
fn dot(at: P2, t: f32, out: &mut DisplayList) {
    let t = within(t, 0.0, 1.0);
    let open = 1.0 - (1.0 - t).powi(3);
    out.0.push(Prim::Ellipse {
        panel: Panel {
            border: alpha(ACCENT, 1.0 - t),
            border_width: 2.5,
            ..plain(at, [12.0 + 34.0 * open; 2], 0.0, [0.0; 4])
        },
        sweep: 1.0,
    });
    out.0.push(Prim::Dot {
        at,
        radius: 5.0 * (1.0 - t),
        rgba: alpha(TEXT, 1.0 - t),
    });
}

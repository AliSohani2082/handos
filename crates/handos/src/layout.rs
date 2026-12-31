//! The physical arrangement of the monitors (`handos layout`).
//!
//! The compositor's layout says how the *mouse* crosses between outputs, often side by side even
//! when one monitor sits above the other on the desk. handOs drives a virtual pointer per output
//! in that output's own pixels, so it can follow the desk instead: an [`Arrangement`] places
//! every monitor at its real size (millimetres) on a plane, and a [`Plane`] maps that plane to
//! the outputs. Moving the hand up then crosses from the laptop into the monitor above it, where
//! it really is.

use std::{fs, io, path::Path};

use handos_platform::{DisplayList, OutputId, OutputInfo, Prim, Rect};
use serde::Deserialize;

use crate::settings::{ConfigError, parse_yaml};

/// Edges closer than this snap together while arranging.
pub const SNAP_MM: f32 = 25.0;
/// Edges this close count as touching.
const TOUCH_MM: f32 = 1.0;
const MM_PER_INCH: f32 = 25.4;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    /// Connector name, as `wl_output` and Hyprland report it.
    pub name: String,
    /// Top left on the desk plane, and size, in millimetres.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Screen {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn diagonal_inches(&self) -> f32 {
        self.width.hypot(self.height) / MM_PER_INCH
    }

    /// Resizes to `inches` diagonal, keeping the aspect ratio and the top-left corner.
    pub fn set_diagonal(&mut self, inches: f32) {
        let current = self.diagonal_inches();
        if current > 0.0 && inches > 0.0 {
            let k = inches / current;
            self.width *= k;
            self.height *= k;
        }
    }

    fn overlap(&self, other: &Self) -> Option<(f32, f32)> {
        let ox = self.right().min(other.right()) - self.x.max(other.x);
        let oy = self.bottom().min(other.bottom()) - self.y.max(other.y);
        (ox > TOUCH_MM && oy > TOUCH_MM).then_some((ox, oy))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Above,
    Below,
    Left,
    Right,
}

impl Side {
    pub fn word(self) -> &'static str {
        match self {
            Self::Above => "above",
            Self::Below => "below",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// A plausible physical size: monitors and laptop panels are 10–100 inches.
pub fn plausible_mm(mm: [i32; 2], logical: [i32; 2]) -> bool {
    let [w, h] = mm.map(|v| v as f32);
    let diagonal = w.hypot(h) / MM_PER_INCH;
    if !(10.0..=100.0).contains(&diagonal) || logical[0] <= 0 || logical[1] <= 0 {
        return false;
    }
    // The EDID aspect should match the picture's, within 10 %.
    let aspect = w / h;
    let logical_aspect = logical[0] as f32 / logical[1] as f32;
    (aspect / logical_aspect - 1.0).abs() < 0.1
}

/// Width and height in millimetres for a `diagonal` in inches at the logical aspect ratio.
pub fn size_from_diagonal(diagonal: f32, logical: [i32; 2]) -> [f32; 2] {
    let (w, h) = (logical[0].max(1) as f32, logical[1].max(1) as f32);
    let d = w.hypot(h);
    let mm = diagonal * MM_PER_INCH;
    [mm * w / d, mm * h / d]
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arrangement {
    pub version: u32,
    pub screens: Vec<Screen>,
}

impl Arrangement {
    pub fn new(screens: Vec<Screen>) -> Self {
        Self {
            version: 1,
            screens,
        }
    }

    /// The compositor's layout as is (one millimetre per logical pixel): what `all-outputs`
    /// means without a saved arrangement.
    pub fn from_logical(outputs: &[OutputInfo]) -> Self {
        Self::new(
            outputs
                .iter()
                .map(|o| {
                    let r = o.logical_rect;
                    Screen {
                        name: o.name.clone(),
                        x: r.x as f32,
                        y: r.y as f32,
                        width: r.width as f32,
                        height: r.height as f32,
                    }
                })
                .collect(),
        )
    }

    /// A first guess to start editing from: real sizes (`sizes[i]` in mm for `outputs[i]`),
    /// touching where the compositor's outputs touch, on the same sides.
    pub fn guess(outputs: &[OutputInfo], sizes: &[[f32; 2]]) -> Self {
        let logical = Self::from_logical(outputs);
        let n = outputs.len().min(sizes.len());
        let mut placed: Vec<Option<[f32; 2]>> = vec![None; n];
        let mut x_after = 0.0_f32;
        for start in 0..n {
            if placed[start].is_some() {
                continue;
            }
            // Each group that does not touch the others starts to the right of what is placed.
            placed[start] = Some([x_after, 0.0]);
            let mut queue = vec![start];
            while let Some(i) = queue.pop() {
                let Some([ax, ay]) = placed[i] else { continue };
                // Millimetres per logical pixel of screen `i`.
                let mm = sizes[i][0] / outputs[i].logical_rect.width.max(1) as f32;
                let (a, b_of) = (&logical.screens[i], |j: usize| &logical.screens[j]);
                for (side, j) in logical.neighbours(i) {
                    if j >= n || placed[j].is_some() {
                        continue;
                    }
                    let b = b_of(j);
                    let [bw, bh] = sizes[j];
                    let pos = match side {
                        Side::Above => [ax + (b.x - a.x) * mm, ay - bh],
                        Side::Below => [ax + (b.x - a.x) * mm, ay + sizes[i][1]],
                        Side::Left => [ax - bw, ay + (b.y - a.y) * mm],
                        Side::Right => [ax + sizes[i][0], ay + (b.y - a.y) * mm],
                    };
                    placed[j] = Some(pos);
                    queue.push(j);
                }
            }
            x_after = placed
                .iter()
                .zip(sizes)
                .filter_map(|(p, s)| p.map(|p| p[0] + s[0]))
                .fold(x_after, f32::max);
        }
        let mut arrangement = Self::new(
            (0..n)
                .map(|i| {
                    let [x, y] = placed[i].unwrap_or([0.0; 2]);
                    Screen {
                        name: outputs[i].name.clone(),
                        x,
                        y,
                        width: sizes[i][0],
                        height: sizes[i][1],
                    }
                })
                .collect(),
        );
        for i in 0..n {
            arrangement.resolve(i);
        }
        arrangement.normalise();
        arrangement
    }

    pub fn find(&self, name: &str) -> Option<&Screen> {
        self.screens.iter().find(|s| s.name == name)
    }

    /// Only the screens that are connected now, or `None` if none is.
    pub fn restricted(&self, outputs: &[OutputInfo]) -> Option<Self> {
        let screens: Vec<Screen> = self
            .screens
            .iter()
            .filter(|s| outputs.iter().any(|o| o.name == s.name))
            .cloned()
            .collect();
        (!screens.is_empty()).then(|| Self::new(screens))
    }

    /// `[left, top, right, bottom]` of all screens.
    pub fn bounds(&self) -> [f32; 4] {
        self.screens.iter().fold(
            [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
            |[l, t, r, b], s| [l.min(s.x), t.min(s.y), r.max(s.right()), b.max(s.bottom())],
        )
    }

    /// Moves everything so the bounds start at 0, 0.
    pub fn normalise(&mut self) {
        if self.screens.is_empty() {
            return;
        }
        let [l, t, _, _] = self.bounds();
        for s in &mut self.screens {
            s.x -= l;
            s.y -= t;
        }
    }

    pub fn overlaps(&self) -> bool {
        (0..self.screens.len())
            .any(|i| (0..i).any(|j| self.screens[i].overlap(&self.screens[j]).is_some()))
    }

    /// Screens touching screen `i`, and on which side of it they are.
    pub fn neighbours(&self, i: usize) -> Vec<(Side, usize)> {
        let a = &self.screens[i];
        self.screens
            .iter()
            .enumerate()
            .filter(|&(j, _)| j != i)
            .filter_map(|(j, b)| {
                let shared_x = a.right().min(b.right()) - a.x.max(b.x) > TOUCH_MM;
                let shared_y = a.bottom().min(b.bottom()) - a.y.max(b.y) > TOUCH_MM;
                let side = if shared_x && (b.bottom() - a.y).abs() <= TOUCH_MM {
                    Side::Above
                } else if shared_x && (b.y - a.bottom()).abs() <= TOUCH_MM {
                    Side::Below
                } else if shared_y && (b.right() - a.x).abs() <= TOUCH_MM {
                    Side::Left
                } else if shared_y && (b.x - a.right()).abs() <= TOUCH_MM {
                    Side::Right
                } else {
                    return None;
                };
                Some((side, j))
            })
            .collect()
    }

    /// Nudges screen `i` by `dx`, `dy` mm (arrow keys). It goes where it is pushed: pushed into
    /// another screen it stops flush against it, and it only snaps forward, onto an edge it is
    /// approaching, never back to where it came from. Returns the screen it now touches, if the
    /// move made it touch one.
    pub fn move_by(&mut self, i: usize, dx: f32, dy: f32) -> Option<String> {
        let before = self.neighbours(i);
        let s = &mut self.screens[i];
        s.x += dx;
        s.y += dy;
        self.snap_forward(i, dx, dy);
        self.block(i, dx, dy);
        let after = self.neighbours(i);
        after
            .into_iter()
            .find(|n| !before.contains(n))
            .map(|(_, j)| self.screens[j].name.clone())
    }

    /// Drags screen `i` to `x`, `y` (top left, mm), snapping to edges within [`SNAP_MM`] and
    /// keeping clear of the others (the mouse in `handos layout`).
    pub fn drag_to(&mut self, i: usize, x: f32, y: f32) -> Option<String> {
        let s = &mut self.screens[i];
        s.x = x;
        s.y = y;
        let snapped = self.snap(i);
        self.resolve(i);
        snapped
    }

    /// Puts screen `i` on `side` of screen `j`, touching it and centred along it.
    pub fn place(&mut self, i: usize, side: Side, j: usize) {
        if i == j {
            return;
        }
        let b = self.screens[j].clone();
        let s = &mut self.screens[i];
        let centre_x = b.x + (b.width - s.width) / 2.0;
        let centre_y = b.y + (b.height - s.height) / 2.0;
        (s.x, s.y) = match side {
            Side::Above => (centre_x, b.y - s.height),
            Side::Below => (centre_x, b.bottom()),
            Side::Left => (b.x - s.width, centre_y),
            Side::Right => (b.right(), centre_y),
        };
        self.resolve(i);
    }

    /// The screen whose centre is nearest screen `i`'s.
    pub fn nearest(&self, i: usize) -> Option<usize> {
        let centre = |s: &Screen| [s.x + s.width / 2.0, s.y + s.height / 2.0];
        let c = centre(&self.screens[i]);
        (0..self.screens.len())
            .filter(|&j| j != i)
            .min_by(|&a, &b| {
                let d = |j: usize| {
                    let o = centre(&self.screens[j]);
                    (o[0] - c[0]).hypot(o[1] - c[1])
                };
                d(a).total_cmp(&d(b))
            })
    }

    /// The screen at plane point `p` (mm), if any.
    pub fn at(&self, p: [f32; 2]) -> Option<usize> {
        self.screens
            .iter()
            .rposition(|s| p[0] >= s.x && p[0] <= s.right() && p[1] >= s.y && p[1] <= s.bottom())
    }

    /// After a nudge: snaps onto an edge ahead along the direction of motion, if close.
    fn snap_forward(&mut self, i: usize, dx: f32, dy: f32) {
        let a = self.screens[i].clone();
        let ahead = |d: f32, motion: f32| {
            motion != 0.0 && d.signum() == motion.signum() && d.abs() <= SNAP_MM
        };
        let mut best: [Option<f32>; 2] = [None, None];
        for b in self.screens.iter().filter(|b| b.name != a.name) {
            let xs = [
                b.right() - a.x,
                b.x - a.right(),
                b.x - a.x,
                b.right() - a.right(),
            ];
            let ys = [
                b.bottom() - a.y,
                b.y - a.bottom(),
                b.y - a.y,
                b.bottom() - a.bottom(),
            ];
            for d in xs.into_iter().filter(|&d| ahead(d, dx)) {
                if best[0].is_none_or(|e| d.abs() < e.abs()) {
                    best[0] = Some(d);
                }
            }
            for d in ys.into_iter().filter(|&d| ahead(d, dy)) {
                if best[1].is_none_or(|e| d.abs() < e.abs()) {
                    best[1] = Some(d);
                }
            }
        }
        let s = &mut self.screens[i];
        s.x += best[0].unwrap_or(0.0);
        s.y += best[1].unwrap_or(0.0);
    }

    /// After a nudge into another screen: stops flush against it, on the side it came from.
    fn block(&mut self, i: usize, dx: f32, dy: f32) {
        for _ in 0..self.screens.len() {
            let a = self.screens[i].clone();
            let Some(b) = self
                .screens
                .iter()
                .enumerate()
                .find(|&(j, b)| j != i && a.overlap(b).is_some())
                .map(|(_, b)| b.clone())
            else {
                return;
            };
            let s = &mut self.screens[i];
            if dx < 0.0 {
                s.x = b.right();
            } else if dx > 0.0 {
                s.x = b.x - s.width;
            } else if dy < 0.0 {
                s.y = b.bottom();
            } else if dy > 0.0 {
                s.y = b.y - s.height;
            } else {
                self.resolve(i);
                return;
            }
        }
    }

    /// Resizes screen `i` to `inches` diagonal, keeping it clear of the others.
    pub fn resize(&mut self, i: usize, inches: f32) {
        self.screens[i].set_diagonal(inches.clamp(5.0, 120.0));
        self.resolve(i);
        self.snap(i);
        self.resolve(i);
    }

    /// Aligns the edges of screen `i` with any edge of another within [`SNAP_MM`], per axis.
    fn snap(&mut self, i: usize) -> Option<String> {
        let a = self.screens[i].clone();
        let mut best: [Option<(f32, usize)>; 2] = [None, None];
        for (j, b) in self.screens.iter().enumerate().filter(|&(j, _)| j != i) {
            let xs = [
                b.right() - a.x,
                b.x - a.right(),
                b.x - a.x,
                b.right() - a.right(),
                (b.x + b.width / 2.0) - (a.x + a.width / 2.0),
            ];
            let ys = [
                b.bottom() - a.y,
                b.y - a.bottom(),
                b.y - a.y,
                b.bottom() - a.bottom(),
                (b.y + b.height / 2.0) - (a.y + a.height / 2.0),
            ];
            for (axis, deltas) in [xs, ys].into_iter().enumerate() {
                for d in deltas {
                    if d.abs() <= SNAP_MM && best[axis].is_none_or(|(e, _)| d.abs() < e.abs()) {
                        best[axis] = Some((d, j));
                    }
                }
            }
        }
        let s = &mut self.screens[i];
        if let Some((d, _)) = best[0] {
            s.x += d;
        }
        if let Some((d, _)) = best[1] {
            s.y += d;
        }
        best.iter()
            .flatten()
            .next()
            .map(|&(_, j)| self.screens[j].name.clone())
    }

    /// Pushes screen `i` out of any screen it overlaps, along the shorter way out.
    fn resolve(&mut self, i: usize) {
        for _ in 0..8 {
            let a = self.screens[i].clone();
            let hit = self
                .screens
                .iter()
                .enumerate()
                .filter(|&(j, _)| j != i)
                .find_map(|(_, b)| a.overlap(b).map(|o| (b.clone(), o)));
            let Some((b, (ox, oy))) = hit else {
                return;
            };
            let s = &mut self.screens[i];
            let (ax, ay) = (a.x + a.width / 2.0, a.y + a.height / 2.0);
            let (bx, by) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
            if ox < oy {
                s.x += if ax < bx { -ox } else { ox };
            } else {
                s.y += if ay < by { -oy } else { oy };
            }
        }
    }

    /// Logical positions for the compositor that keep this arrangement's neighbours touching,
    /// for outputs of the given logical sizes: `(name, x, y)`, starting at 0, 0.
    pub fn compositor_positions(&self, outputs: &[OutputInfo]) -> Vec<(String, i32, i32)> {
        let size = |name: &str| {
            outputs
                .iter()
                .find(|o| o.name == name)
                .map(|o| [o.logical_rect.width as f32, o.logical_rect.height as f32])
        };
        let n = self.screens.len();
        let mut placed: Vec<Option<[f32; 2]>> = vec![None; n];
        // Logical pixels per millimetre of each screen.
        let density = |i: usize| {
            let s = &self.screens[i];
            size(&s.name).map_or(1.0, |[w, _]| w / s.width.max(1.0))
        };
        let mut queue = Vec::new();
        for start in 0..n {
            if placed[start].is_some() {
                continue;
            }
            // An unconnected group: place it by the first screen's density.
            let k = density(0);
            placed[start] = Some([self.screens[start].x * k, self.screens[start].y * k]);
            queue.push(start);
            while let Some(i) = queue.pop() {
                let Some([ax, ay]) = placed[i] else { continue };
                let a = &self.screens[i];
                let [aw, ah] = size(&a.name).unwrap_or([a.width, a.height]);
                let k = density(i);
                for (side, j) in self.neighbours(i) {
                    if placed[j].is_some() {
                        continue;
                    }
                    let b = &self.screens[j];
                    let [bw, bh] = size(&b.name).unwrap_or([b.width, b.height]);
                    let pos = match side {
                        Side::Above => [ax + (b.x - a.x) * k, ay - bh],
                        Side::Below => [ax + (b.x - a.x) * k, ay + ah],
                        Side::Left => [ax - bw, ay + (b.y - a.y) * k],
                        Side::Right => [ax + aw, ay + (b.y - a.y) * k],
                    };
                    placed[j] = Some(pos);
                    queue.push(j);
                }
            }
        }
        let positions: Vec<[f32; 2]> = placed.into_iter().map(|p| p.unwrap_or([0.0; 2])).collect();
        let min_x = positions.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
        let min_y = positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        self.screens
            .iter()
            .zip(positions)
            .map(|(s, p)| {
                (
                    s.name.clone(),
                    (p[0] - min_x).round() as i32,
                    (p[1] - min_y).round() as i32,
                )
            })
            .collect()
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, ConfigError> {
        let arrangement: Self = parse_yaml(text, path)?;
        let invalid = |message: String| ConfigError::Invalid {
            path: path.to_owned(),
            message,
        };
        if arrangement.version != 1 {
            return Err(invalid(format!(
                "unknown version {}; run `handos layout` again",
                arrangement.version
            )));
        }
        if arrangement.screens.is_empty() {
            return Err(invalid("no screens".into()));
        }
        for s in &arrangement.screens {
            let values = [s.x, s.y, s.width, s.height];
            if !values.iter().all(|v| v.is_finite()) || s.width <= 0.0 || s.height <= 0.0 {
                return Err(invalid(format!("{}: invalid position or size", s.name)));
            }
        }
        if arrangement.overlaps() {
            return Err(invalid("screens overlap".into()));
        }
        Ok(arrangement)
    }

    pub fn to_yaml(&self) -> String {
        let mut out = String::from(
            "# Written by `handos layout`: where the monitors are on the desk, in millimetres.\n\
             version: 1\nscreens:\n",
        );
        for s in &self.screens {
            out.push_str(&format!(
                "  - {{name: \"{}\", x: {:.1}, y: {:.1}, width: {:.1}, height: {:.1}}}\n",
                s.name.replace('"', ""),
                s.x,
                s.y,
                s.width,
                s.height
            ));
        }
        out
    }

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

    /// Writes atomically and durably (see [`crate::paths::write_atomic`]).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        crate::paths::write_atomic(path, &self.to_yaml())
    }
}

/// An arrangement bound to the connected outputs, in "plane pixels": millimetres times the
/// screens' average density, so sizes on the plane are close to logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Plane {
    /// Plane pixels per millimetre.
    k: f32,
    screens: Vec<(OutputInfo, Screen)>,
}

impl Plane {
    /// `None` if no screen of `arrangement` is connected.
    pub fn new(arrangement: &Arrangement, outputs: &[OutputInfo]) -> Option<Self> {
        let screens: Vec<(OutputInfo, Screen)> = arrangement
            .screens
            .iter()
            .filter_map(|s| {
                let o = outputs.iter().find(|o| o.name == s.name)?;
                Some((o.clone(), s.clone()))
            })
            .collect();
        if screens.is_empty() {
            return None;
        }
        let k = screens
            .iter()
            .map(|(o, s)| o.logical_rect.width as f32 / s.width.max(1e-3))
            .sum::<f32>()
            / screens.len() as f32;
        Some(Self { k, screens })
    }

    /// The bounding box in plane pixels.
    pub fn bounds(&self) -> Rect {
        let [l, t, r, b] = self.screens.iter().fold(
            [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
            |[l, t, r, b], (_, s)| [l.min(s.x), t.min(s.y), r.max(s.right()), b.max(s.bottom())],
        );
        Rect {
            x: (l * self.k).round() as i32,
            y: (t * self.k).round() as i32,
            width: ((r - l) * self.k).round() as i32,
            height: ((b - t) * self.k).round() as i32,
        }
    }

    pub fn outputs(&self) -> impl Iterator<Item = &OutputInfo> {
        self.screens.iter().map(|(o, _)| o)
    }

    /// The output under plane point `p` (else the nearest) and `p` in its logical pixels.
    pub fn locate(&self, p: [f32; 2]) -> Option<(OutputId, [f32; 2])> {
        let [x, y] = [p[0] / self.k, p[1] / self.k];
        let distance = |s: &Screen| {
            let dx = (s.x - x).max(x - s.right()).max(0.0);
            let dy = (s.y - y).max(y - s.bottom()).max(0.0);
            dx.hypot(dy)
        };
        let i = (0..self.screens.len()).min_by(|&a, &b| {
            distance(&self.screens[a].1).total_cmp(&distance(&self.screens[b].1))
        })?;
        Some((self.screens[i].0.id, self.to_local(i, p)))
    }

    /// Plane point `p` in the logical pixels of screen `i`.
    pub fn to_local(&self, i: usize, p: [f32; 2]) -> [f32; 2] {
        let (o, s) = &self.screens[i];
        let r = o.logical_rect;
        [
            (p[0] / self.k - s.x) / s.width * r.width as f32,
            (p[1] / self.k - s.y) / s.height * r.height as f32,
        ]
    }

    /// Logical pixels of screen `i` per plane pixel (for line widths and radii).
    pub fn scale(&self, i: usize) -> f32 {
        let (o, s) = &self.screens[i];
        o.logical_rect.width as f32 / s.width / self.k
    }

    pub fn index_of(&self, id: OutputId) -> Option<usize> {
        self.screens.iter().position(|(o, _)| o.id == id)
    }

    /// `list`, drawn in plane pixels relative to `origin`, as screen `i` must draw it: in its
    /// logical pixels, with widths scaled to match. Shapes far off that screen are left out.
    pub fn project(&self, i: usize, list: &DisplayList, origin: [f32; 2]) -> DisplayList {
        let (o, _) = &self.screens[i];
        let (w, h) = (o.logical_rect.width as f32, o.logical_rect.height as f32);
        let k = self.scale(i);
        let at = |p: [f32; 2]| self.to_local(i, [p[0] + origin[0], p[1] + origin[1]]);
        let near = |p: [f32; 2], pad: f32| {
            p[0] >= -pad && p[1] >= -pad && p[0] <= w + pad && p[1] <= h + pad
        };
        list.0
            .iter()
            .filter_map(|prim| match *prim {
                Prim::Line { a, b, width, rgba } => {
                    let (a, b) = (at(a), at(b));
                    let pad = width * k;
                    let outside = (a[0].max(b[0]) < -pad)
                        || (a[1].max(b[1]) < -pad)
                        || (a[0].min(b[0]) > w + pad)
                        || (a[1].min(b[1]) > h + pad);
                    (!outside).then_some(Prim::Line {
                        a,
                        b,
                        width: width * k,
                        rgba,
                    })
                }
                Prim::Dot {
                    at: c,
                    radius,
                    rgba,
                } => {
                    let c = at(c);
                    near(c, radius * k).then_some(Prim::Dot {
                        at: c,
                        radius: radius * k,
                        rgba,
                    })
                }
                // The daemon draws nothing else yet.
                _ => None,
            })
            .collect()
    }

    /// The median screen height in plane pixels: what on-screen text is sized against.
    pub fn typical_height(&self) -> f32 {
        let mut h: Vec<f32> = self
            .screens
            .iter()
            .map(|(_, s)| s.height * self.k)
            .collect();
        h.sort_by(f32::total_cmp);
        h[h.len() / 2]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(id: u32, name: &str, x: i32, y: i32, w: i32, h: i32) -> OutputInfo {
        OutputInfo {
            id: OutputId(id),
            name: name.into(),
            logical_rect: Rect {
                x,
                y,
                width: w,
                height: h,
            },
            scale: 1.0,
            physical_mm: [0, 0],
        }
    }

    fn screen(name: &str, x: f32, y: f32, w: f32, h: f32) -> Screen {
        Screen {
            name: name.into(),
            x,
            y,
            width: w,
            height: h,
        }
    }

    /// The case that motivated this: a 27" monitor above a 14" laptop, while the compositor
    /// has them side by side.
    fn desk() -> (Vec<OutputInfo>, Arrangement) {
        let outputs = vec![
            output(1, "eDP-1", 0, 0, 1920, 1080),
            output(2, "HDMI-A-1", 1920, 0, 2560, 1440),
        ];
        let arrangement = Arrangement::new(vec![
            screen("HDMI-A-1", 0.0, 0.0, 597.0, 336.0),
            screen("eDP-1", 143.0, 336.0, 310.0, 174.0),
        ]);
        (outputs, arrangement)
    }

    #[test]
    fn sizes_come_from_the_edid_when_plausible_else_from_a_diagonal() {
        assert!(plausible_mm([344, 194], [1920, 1080]));
        assert!(!plausible_mm([0, 0], [1920, 1080]), "unknown");
        assert!(
            !plausible_mm([160, 90], [1920, 1080]),
            "a 7-inch 'monitor' is a placeholder"
        );
        assert!(
            !plausible_mm([600, 600], [1920, 1080]),
            "aspect does not match"
        );
        let [w, h] = size_from_diagonal(27.0, [2560, 1440]);
        assert!(
            (w - 597.7).abs() < 1.0 && (h - 336.2).abs() < 1.0,
            "{w} {h}"
        );
    }

    #[test]
    fn neighbours_follow_the_desk_not_the_compositor() {
        let (_, a) = desk();
        assert_eq!(a.neighbours(0), [(Side::Below, 1)]);
        assert_eq!(a.neighbours(1), [(Side::Above, 0)]);
        assert!(!a.overlaps());
    }

    /// As `guess` leaves them on that desk: the laptop left, the monitor to its right.
    fn side_by_side() -> Arrangement {
        Arrangement::new(vec![
            screen("eDP-1", 0.0, 0.0, 340.0, 190.0),
            screen("HDMI-A-1", 340.0, 0.0, 530.0, 290.0),
        ])
    }

    #[test]
    fn arrows_lift_the_monitor_over_the_laptop() {
        let mut a = side_by_side();
        // Up: the monitor really moves (snapping used to pull it straight back).
        for _ in 0..16 {
            a.move_by(1, 0.0, -20.0);
        }
        assert!(a.screens[1].bottom() <= 0.0, "{:?}", a.screens[1]);
        // Left: now above the laptop's row, nothing is in the way.
        for _ in 0..20 {
            a.move_by(1, -20.0, 0.0);
        }
        assert!(a.screens[1].x < 0.0, "{:?}", a.screens[1]);
        // Down: it stops flush on top of the laptop.
        let mut touched = None;
        for _ in 0..20 {
            touched = a.move_by(1, 0.0, 20.0).or(touched);
        }
        assert_eq!(touched.as_deref(), Some("eDP-1"));
        assert!((a.screens[1].bottom() - a.screens[0].y).abs() < 0.01);
        assert_eq!(a.neighbours(0), [(Side::Above, 1)]);
        assert!(!a.overlaps());
    }

    #[test]
    fn pushing_into_a_screen_stops_flush_against_it() {
        let mut a = side_by_side();
        a.move_by(1, -100.0, 0.0);
        assert_eq!(a.screens[1].x, 340.0, "blocked by the laptop");
        assert!(!a.overlaps());
        // Approaching an edge snaps onto it, forward only.
        let mut b = side_by_side();
        b.screens[1].x = 380.0;
        b.move_by(1, -20.0, 0.0);
        assert_eq!(b.screens[1].x, 340.0);
    }

    #[test]
    fn one_key_puts_a_screen_on_any_side_of_another() {
        let mut a = side_by_side();
        a.place(1, Side::Above, 0);
        assert_eq!(a.neighbours(0), [(Side::Above, 1)]);
        // Centred: the laptop's middle under the monitor's middle.
        let mid = |s: &Screen| s.x + s.width / 2.0;
        assert!((mid(&a.screens[0]) - mid(&a.screens[1])).abs() < 0.01);
        a.place(1, Side::Left, 0);
        assert_eq!(a.neighbours(0), [(Side::Left, 1)]);
        assert!(!a.overlaps());
        assert_eq!(a.nearest(1), Some(0));
        assert_eq!(a.at([10.0, 10.0]), Some(0));
    }

    #[test]
    fn dragging_snaps_to_edges_and_never_overlaps() {
        let (_, mut a) = desk();
        // Dropped slightly off: it lines up under the monitor and touches it.
        let snapped = a.drag_to(1, 12.0, 350.0);
        assert_eq!(snapped.as_deref(), Some("HDMI-A-1"));
        assert!(a.screens[1].x.abs() < 0.01 && (a.screens[1].y - 336.0).abs() < 0.01);
        // Dropped into the monitor: pushed out.
        a.drag_to(1, 100.0, 200.0);
        assert!(!a.overlaps());
    }

    #[test]
    fn resizing_keeps_the_aspect_and_clears_the_neighbour() {
        let (_, mut a) = desk();
        let aspect = a.screens[1].width / a.screens[1].height;
        a.resize(1, 17.3);
        assert!((a.screens[1].diagonal_inches() - 17.3).abs() < 0.01);
        assert!((a.screens[1].width / a.screens[1].height - aspect).abs() < 1e-4);
        assert!(!a.overlaps());
    }

    #[test]
    fn the_plane_maps_the_desk_to_each_output() {
        let (outputs, a) = desk();
        let plane = Plane::new(&a, &outputs).unwrap();
        let b = plane.bounds();
        assert_eq!((b.x, b.y), (0, 0));
        // Straight down from the middle of the monitor lands in the middle of the laptop.
        let monitor_bottom = 336.0 * plane.k - 1.0;
        let (id, local) = plane.locate([298.5 * plane.k, monitor_bottom]).unwrap();
        assert_eq!(id, OutputId(2));
        assert!(
            (local[0] - 1280.0).abs() < 1.0 && local[1] > 1430.0,
            "{local:?}"
        );
        let (id, local) = plane.locate([298.5 * plane.k, 337.0 * plane.k]).unwrap();
        assert_eq!(id, OutputId(1));
        assert!(
            (local[0] - 960.0).abs() < 5.0 && local[1] < 10.0,
            "{local:?}"
        );
        // Beside the laptop, below the monitor: the nearest screen takes it.
        let (id, _) = plane.locate([10.0 * plane.k, 500.0 * plane.k]).unwrap();
        assert_eq!(id, OutputId(1));
    }

    #[test]
    fn the_compositor_layout_maps_one_to_one() {
        let (outputs, _) = desk();
        let a = Arrangement::from_logical(&outputs);
        let plane = Plane::new(&a, &outputs).unwrap();
        let (id, [x, y]) = plane.locate([2000.0, 50.0]).unwrap();
        assert_eq!(id, OutputId(2));
        assert!((x - 80.0).abs() < 1e-3 && (y - 50.0).abs() < 1e-3);
        assert!((plane.scale(0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn compositor_positions_put_the_monitor_above_the_laptop() {
        let (outputs, a) = desk();
        let positions = a.compositor_positions(&outputs);
        // The 2560 x 1440 monitor at the top; the laptop under it, 143 mm in from its left.
        assert_eq!(positions[0], ("HDMI-A-1".into(), 0, 0));
        let (name, x, y) = &positions[1];
        assert_eq!(name, "eDP-1");
        assert_eq!(*y, 1440);
        assert!((x - 613).abs() <= 1, "{x}"); // 143 mm × 2560/597 px per mm
    }

    #[test]
    fn a_guess_from_the_compositor_has_real_sizes_and_no_overlap() {
        let (outputs, _) = desk();
        let a = Arrangement::guess(&outputs, &[[310.0, 174.0], [597.0, 336.0]]);
        assert!(!a.overlaps());
        assert_eq!(a.neighbours(0), [(Side::Right, 1)]);
        assert_eq!(a.screens[1].width, 597.0);
    }

    #[test]
    fn the_file_round_trips_strictly() {
        let (outputs, a) = desk();
        let path = Path::new("layout.yaml");
        let read = Arrangement::parse(&a.to_yaml(), path).unwrap();
        assert_eq!(read, a);
        let overlapping = a.to_yaml().replace("y: 336.0", "y: 100.0");
        assert!(Arrangement::parse(&overlapping, path).is_err());
        assert!(Arrangement::parse("version: 1\nscreens: []\n", path).is_err());
        let only_laptop = a.restricted(&outputs[..1]).unwrap();
        assert_eq!(only_laptop.screens.len(), 1);
        assert!(a.restricted(&[]).is_none());
    }
}

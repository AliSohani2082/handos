//! Turns placed items into display-list shapes.

use handos_model::{
    Id, P2, Rgba,
    command::Tether,
    item::{Fit, Kind},
};
use handos_render::{DisplayList, Panel, Prim, Style, skeleton};

use crate::{
    geometry::{Area, add, distance, length, mix, sub, times, turned, within},
    item::{Drawn, Item, Strand},
    value::{blend, seconds},
};

/// The colour of everything handOs itself has to say.
pub(crate) const ACCENT: Rgba = [0.36, 0.78, 1.0, 1.0];
const SHADOW: Rgba = [0.0, 0.0, 0.0, 0.5];
/// How far the hover outline stands off, in pixels.
const MARGIN: f32 = 6.0;
const HOVER_GLOW: f32 = 12.0;
/// A guessed hand is drawn fainter.
const COASTING: f32 = 0.45;
const SNAP_S: f32 = 0.24;

pub(crate) fn alpha(rgba: Rgba, k: f32) -> Rgba {
    [rgba[0], rgba[1], rgba[2], rgba[3] * k]
}

/// A box without a border.
pub(crate) fn plain(center: P2, size: P2, radius: f32, fill: Rgba) -> Panel {
    Panel {
        center,
        size,
        rotation: 0.0,
        radius,
        fill,
        border: [0.0; 4],
        border_width: 0.0,
        glow: 0.0,
    }
}

/// Draws a placed item, with an outline in the accent colour when a hand hovers over it.
pub(crate) fn item(item: &Item, hovered: bool, out: &mut DisplayList) {
    let drawn = &item.drawn;
    if !drawn.shown || drawn.opacity <= 0.0 {
        return;
    }
    let opacity = drawn.opacity;
    if hovered {
        highlight(item, out);
    }
    if let Some(strand) = &item.strand {
        tether(item, strand, out);
    }
    let first = out.0.len();
    match item.kind {
        Kind::Text => text(item, out),
        Kind::Image => image(item, out),
        Kind::Rect | Kind::Ellipse => shape(item, out),
        Kind::Line | Kind::Polyline => {
            lines(
                &drawn.points,
                item.line_width(),
                item.halo(),
                item.border(),
                out,
            );
        }
        Kind::String => string(item, out),
        Kind::Stroke => stroke(item, item.line_width(), item.halo(), item.color.now(), out),
        Kind::Skeleton(_) => hand(item, out),
        Kind::Group => {}
    }
    if opacity < 1.0 {
        for prim in &mut out.0[first..] {
            fade(prim, opacity);
        }
    }
}

/// [`Prim::faded`] in place.
fn fade(prim: &mut Prim, k: f32) {
    match prim {
        Prim::Line { rgba, .. }
        | Prim::Dot { rgba, .. }
        | Prim::Glow { rgba, .. }
        | Prim::Band { rgba, .. }
        | Prim::Text { rgba, .. } => rgba[3] *= k,
        Prim::Rect(panel) | Prim::Ellipse { panel, .. } => {
            panel.fill[3] *= k;
            panel.border[3] *= k;
        }
        Prim::Image { opacity, .. } => *opacity *= k,
    }
}

fn text(item: &Item, out: &mut DisplayList) {
    let Drawn {
        at,
        rotation,
        scale,
        size,
        ..
    } = item.drawn;
    let Some(run) = &item.text.run else { return };
    if item.text.has_background() {
        out.0.push(Prim::Rect(Panel {
            rotation,
            ..plain(at, size, corner(item), item.text.background.now())
        }));
    }
    if run.text.trim().is_empty() || scale <= 0.0 {
        return;
    }
    let rgba = item.color.now();
    let at = add(at, turned([item.text.shift() * scale, 0.0], rotation));
    let mut push = |center, rgba| {
        out.0.push(Prim::Text {
            run: run.clone(),
            center,
            scale,
            rotation,
            rgba,
        });
    };
    if !item.text.has_background() {
        // A dark rim on all sides keeps light letters readable on a light window.
        let reach = (run.size * scale * 0.05).clamp(1.0, 4.0);
        for corner in [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]] {
            push(add(at, times(corner, reach)), alpha(SHADOW, rgba[3]));
        }
    }
    push(at, rgba);
}

fn corner(item: &Item) -> f32 {
    within(item.radius.now() * item.drawn.scale, 0.0, 16_384.0)
}

fn image(item: &Item, out: &mut DisplayList) {
    let Some(image) = &item.image else { return };
    let [w, h] = item.drawn.size;
    if w <= 0.0 || h <= 0.0 || image.width == 0 || image.height == 0 {
        return;
    }
    let mut crop = [0.0, 0.0, 1.0, 1.0];
    if item.fit == Fit::Cover {
        // How much of the picture's width shows when its height is filled, or the other way.
        let wide = (w / h) / (image.width as f32 / image.height as f32);
        let [u, v] = [wide.min(1.0) / 2.0, (1.0 / wide).min(1.0) / 2.0];
        crop = [0.5 - u, 0.5 - v, 0.5 + u, 0.5 + v];
    }
    out.0.push(Prim::Image {
        image: image.clone(),
        center: item.drawn.at,
        size: [w, h],
        rotation: item.drawn.rotation,
        radius: corner(item),
        opacity: 1.0,
        crop,
    });
}

fn shape(item: &Item, out: &mut DisplayList) {
    let panel = Panel {
        center: item.drawn.at,
        size: item.drawn.size,
        rotation: item.drawn.rotation,
        radius: corner(item),
        fill: item.fill(),
        border: item.border(),
        border_width: item.line_width(),
        glow: item.halo(),
    };
    out.0.push(if item.kind == Kind::Ellipse {
        Prim::Ellipse {
            panel,
            sweep: within(item.sweep.now(), 0.0, 1.0),
        }
    } else {
        Prim::Rect(panel)
    });
}

fn lines(path: &[P2], width: f32, glow: f32, rgba: Rgba, out: &mut DisplayList) {
    if rgba[3] <= 0.0 {
        return;
    }
    for pair in path.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        out.0.push(if glow > 0.0 {
            Prim::Glow {
                a,
                b,
                width,
                glow,
                bend: [0.0; 3],
                rgba,
            }
        } else {
            Prim::Line { a, b, width, rgba }
        });
    }
}

fn string(item: &Item, out: &mut DisplayList) {
    let [a, b] = item.drawn.points[..] else {
        return;
    };
    let flash = item.vibration.flash();
    let rgba = item.color.now();
    out.0.push(Prim::Glow {
        a,
        b,
        width: item.line_width() * (1.0 + 0.3 * flash),
        glow: item.halo() * (1.0 + 0.6 * flash),
        bend: item.vibration.bend(),
        rgba: blend(rgba, [1.0, 1.0, 1.0, rgba[3]], 0.75 * flash),
    });
}

fn stroke(item: &Item, width: f32, glow: f32, rgba: Rgba, out: &mut DisplayList) {
    let Drawn {
        at,
        rotation,
        scale,
        ..
    } = item.drawn;
    let samples = item.pen.samples();
    let moved = rotation != 0.0 || scale != 1.0;
    let shown = |p: P2| {
        if moved {
            add(at, turned(times(sub(p, at), scale), rotation))
        } else {
            p
        }
    };
    if let [only] = samples[..] {
        out.0.push(Prim::Dot {
            at: shown(only),
            radius: width / 2.0,
            rgba,
        });
    }
    if glow > 0.0 {
        // Halos of neighbouring samples would add up to a solid bar, so the halo has longer
        // pieces than the line.
        let mut from = samples.first().copied().map(shown);
        for (i, p) in samples.iter().enumerate().skip(1) {
            let p = shown(*p);
            if let Some(a) = from
                && (distance(a, p) >= glow * 2.0 || i + 1 == samples.len())
            {
                out.0.push(Prim::Glow {
                    a,
                    b: p,
                    width,
                    glow,
                    bend: [0.0; 3],
                    rgba: alpha(rgba, 0.6),
                });
                from = Some(p);
            }
        }
    }
    for pair in samples.windows(2) {
        out.0.push(Prim::Line {
            a: shown(pair[0]),
            b: shown(pair[1]),
            width,
            rgba,
        });
    }
    if let (Some(last), Some(tip)) = (samples.last(), item.pen_tip()) {
        out.0.push(Prim::Line {
            a: shown(*last),
            b: shown(tip),
            width,
            rgba,
        });
    }
}

fn hand(item: &Item, out: &mut DisplayList) {
    let Ok(points) = <&[P2; 21]>::try_from(&item.drawn.points[..]) else {
        return;
    };
    let k = if item.drawn.coasting { COASTING } else { 1.0 };
    let (joint_rgba, joint_radius) = item.joints.unwrap_or(([0.0; 4], 0.0));
    let radius = within(joint_radius * item.drawn.scale, 0.0, 256.0);
    let style = Style {
        line_width: item.line_width(),
        joint_radius: radius,
        line_rgba: alpha(item.color.now(), k),
        joint_rgba: alpha(joint_rgba, k),
        outline_rgba: item.outline.map(|rgba| alpha(rgba, k)),
        ..Style::overlay()
    };
    let glow = item.halo();
    if glow > 0.0 {
        let halo = alpha(style.line_rgba, 0.6);
        out.extend(skeleton::CONNECTIONS.iter().map(|&(a, b)| Prim::Glow {
            a: points[a],
            b: points[b],
            width: style.line_width,
            glow,
            bend: [0.0; 3],
            rgba: halo,
        }));
    }
    out.extend(skeleton(points, style).filter(|p| radius > 0.0 || !matches!(p, Prim::Dot { .. })));
}

/// A soft light around the item a pinch would take.
fn highlight(item: &Item, out: &mut DisplayList) {
    let drawn = &item.drawn;
    let soft = alpha(ACCENT, 0.7);
    match item.kind {
        Kind::Line | Kind::Polyline | Kind::String => {
            lines(
                &drawn.points,
                item.line_width() + 4.0,
                HOVER_GLOW,
                soft,
                out,
            );
        }
        Kind::Stroke => stroke(item, item.line_width() + 6.0, 0.0, alpha(ACCENT, 0.5), out),
        Kind::Ellipse => out.0.push(Prim::Ellipse {
            panel: outline(drawn.at, drawn.size, drawn.rotation, 0.0),
            sweep: 1.0,
        }),
        Kind::Group => region(drawn.area, out),
        Kind::Text | Kind::Image | Kind::Rect => {
            let radius = if item.kind == Kind::Text && !item.text.has_background() {
                2.0
            } else {
                corner(item)
            };
            out.0.push(Prim::Rect(outline(
                drawn.at,
                drawn.size,
                drawn.rotation,
                radius,
            )));
        }
        Kind::Skeleton(_) => {}
    }
}

fn outline(center: P2, size: P2, rotation: f32, radius: f32) -> Panel {
    Panel {
        center,
        size: size.map(|side| side + 2.0 * MARGIN),
        rotation,
        radius: radius + MARGIN,
        fill: alpha(ACCENT, 0.1),
        border: alpha(ACCENT, 0.85),
        border_width: 2.0,
        glow: HOVER_GLOW,
    }
}

/// The light around a rectangle: a group under a pinch, or a target that would take an item.
pub(crate) fn region(area: Area, out: &mut DisplayList) {
    let [_, _, w, h] = area.rect();
    out.0
        .push(Prim::Rect(outline(area.center(), [w, h], 0.0, 4.0)));
}

/// The same around a circle.
pub(crate) fn round_region(center: P2, radius: f32, out: &mut DisplayList) {
    out.0.push(Prim::Ellipse {
        panel: outline(center, [radius * 2.0; 2], 0.0, 0.0),
        sweep: 1.0,
    });
}

/// The same along a closed path.
pub(crate) fn path_region(path: &[P2], out: &mut DisplayList) {
    let soft = alpha(ACCENT, 0.7);
    lines(path, 2.0, 0.0, soft, out);
    if let [first, .., last] = path[..] {
        lines(&[last, first], 2.0, 0.0, soft, out);
    }
}

/// The colour a tether takes over from its item.
fn tint(item: &Item) -> Rgba {
    let rgba = match item.kind {
        Kind::Text if item.text.has_background() => item.text.background.now(),
        Kind::Text | Kind::String | Kind::Stroke => item.color.now(),
        Kind::Rect | Kind::Ellipse if item.fill()[3] > 0.0 => item.fill(),
        Kind::Rect | Kind::Ellipse | Kind::Line | Kind::Polyline => item.border(),
        _ => ACCENT,
    };
    alpha([rgba[0], rgba[1], rgba[2], 0.55], item.drawn.opacity)
}

/// The blob on the source and the one on the item.
fn blobs(item: &Item) -> [f32; 2] {
    let size = match item.kind {
        Kind::Line | Kind::Polyline | Kind::String | Kind::Stroke => 0.0,
        Kind::Group => {
            let [_, _, w, h] = item.drawn.area.rect();
            w.min(h)
        }
        _ => item.drawn.size[0].min(item.drawn.size[1]),
    };
    [10.0, (size * 0.45).clamp(6.0, 26.0)]
}

fn tether(item: &Item, strand: &Strand, out: &mut DisplayList) {
    let (a, b) = (item.source(), item.drawn.at);
    let rgba = tint(item);
    let stretch = within(strand.stretch, 0.0, 1.0);
    let [ra, rb] = blobs(item);
    match strand.tether {
        Tether::Slime => out.0.push(Prim::Band {
            a,
            b,
            // It gets thinner as a whole as it is pulled long.
            ra: ra * (1.0 - 0.3 * stretch),
            rb: rb * (1.0 - 0.3 * stretch),
            waist: 0.15 + 0.77 * stretch,
            rgba,
        }),
        Tether::Line => out.0.push(Prim::Line {
            a,
            b,
            width: 2.0,
            rgba,
        }),
        Tether::None => {}
    }
}

/// What is left of a tether for a moment after it came apart: two ends that shrink back.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Snap {
    pub item: Id,
    tether: Tether,
    source: P2,
    /// Moves on with the item.
    pub end: P2,
    blobs: [f32; 2],
    rgba: Rgba,
    start_us: u64,
}

impl Snap {
    /// `None` when nothing was drawn between them.
    pub fn of(item: &Item, now_us: u64) -> Option<Self> {
        let tether = item.strand?.tether;
        (tether != Tether::None && item.drawn.shown).then(|| Self {
            item: item.id,
            tether,
            source: item.source(),
            end: item.drawn.at,
            blobs: blobs(item),
            rgba: tint(item),
            start_us: now_us,
        })
    }

    pub fn over(&self, now_us: u64) -> bool {
        seconds(self.start_us, now_us) >= SNAP_S
    }

    pub fn draw(&self, now_us: u64, out: &mut DisplayList) {
        let t = (seconds(self.start_us, now_us) / SNAP_S).min(1.0);
        let left = (1.0 - t) * (1.0 - t);
        let along = sub(self.end, self.source);
        let across = match length(along) {
            long if long > 1e-3 => times([-along[1], along[0]], 1.0 / long),
            _ => return,
        };
        let wobble = times(across, (t * 26.0).sin() * 9.0 * left);
        let rgba = alpha(self.rgba, 1.0 - t * t);
        let middle = mix(self.source, self.end, 0.5);
        for (root, radius) in [(self.source, self.blobs[0]), (self.end, self.blobs[1])] {
            let tip = add(mix(root, middle, left), wobble);
            out.0.push(match self.tether {
                Tether::Slime => Prim::Band {
                    a: root,
                    b: tip,
                    ra: radius * 0.7 * (0.3 + 0.7 * left),
                    rb: 1.5,
                    waist: 0.3 * left,
                    rgba,
                },
                _ => Prim::Line {
                    a: root,
                    b: tip,
                    width: 2.0,
                    rgba,
                },
            });
        }
    }
}

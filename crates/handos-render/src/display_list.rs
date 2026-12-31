//! What a frame is made of. The scene and the daemon build a list in world pixels; the plane
//! projects it onto each output; the GPU and CPU backends draw it.

use std::sync::Arc;

use handos_model::{
    P2, Rgba,
    item::{ImageData, TextAlign},
};

/// One shape, in logical pixels with the origin at the top left. Colours are straight (not
/// premultiplied) RGBA in 0..=1; angles are radians, clockwise on screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    /// A line with round ends.
    Line {
        a: P2,
        b: P2,
        width: f32,
        rgba: Rgba,
    },
    Dot {
        at: P2,
        radius: f32,
        rgba: Rgba,
    },
    /// A line with a soft halo that reaches `glow` pixels beyond its edge. The line may be bent
    /// like a vibrating string: at fraction `t` from `a` to `b` it is displaced by
    /// `Σ bend[k]·sin((k+1)πt)` pixels, to the right of the direction a → b.
    Glow {
        a: P2,
        b: P2,
        width: f32,
        glow: f32,
        bend: [f32; 3],
        rgba: Rgba,
    },
    /// A band between two discs of radius `ra` and `rb`: the slime tether. `waist` in 0..=1 is
    /// how much of its thickness is gone halfway.
    Band {
        a: P2,
        b: P2,
        ra: f32,
        rb: f32,
        waist: f32,
        rgba: Rgba,
    },
    Rect(Panel),
    Ellipse {
        panel: Panel,
        /// How much of the border is drawn, 0..=1, clockwise from the top. The fill is always
        /// whole.
        sweep: f32,
    },
    Text {
        run: Arc<TextRun>,
        /// The centre of the laid-out block.
        center: P2,
        scale: f32,
        rotation: f32,
        rgba: Rgba,
    },
    Image {
        image: Arc<ImageData>,
        center: P2,
        size: P2,
        rotation: f32,
        /// Corner radius.
        radius: f32,
        opacity: f32,
        /// The part of the image shown: `[u0, v0, u1, v1]` in 0..=1.
        crop: [f32; 4],
    },
}

/// A filled and outlined box: a rounded rectangle, or the ellipse inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub center: P2,
    pub size: P2,
    pub rotation: f32,
    /// Corner radius (rectangles).
    pub radius: f32,
    /// Fully transparent for none.
    pub fill: Rgba,
    pub border: Rgba,
    /// Drawn inside the edge.
    pub border_width: f32,
    /// A halo in the border's colour (the fill's, without a border) this many pixels wide.
    pub glow: f32,
}

/// Text to lay out. Equal runs are shaped once and cached.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: String,
    /// A family name; `None` for the default sans-serif.
    pub font: Option<String>,
    /// Pixels.
    pub size: f32,
    /// Wraps at this width.
    pub max_width: Option<f32>,
    pub align: TextAlign,
}

/// Lays out text to find its size; the text engine implements it for the scene.
pub trait Measure {
    /// Width and height in pixels.
    fn measure(&mut self, run: &TextRun) -> P2;
}

impl Prim {
    /// The same shape after moving every position with `at` and scaling every length by `k`.
    pub fn mapped(&self, at: impl Fn(P2) -> P2, k: f32) -> Self {
        let panel = |p: Panel| Panel {
            center: at(p.center),
            size: p.size.map(|v| v * k),
            radius: p.radius * k,
            border_width: p.border_width * k,
            glow: p.glow * k,
            ..p
        };
        match self.clone() {
            Self::Line { a, b, width, rgba } => Self::Line {
                a: at(a),
                b: at(b),
                width: width * k,
                rgba,
            },
            Self::Dot {
                at: p,
                radius,
                rgba,
            } => Self::Dot {
                at: at(p),
                radius: radius * k,
                rgba,
            },
            Self::Glow {
                a,
                b,
                width,
                glow,
                bend,
                rgba,
            } => Self::Glow {
                a: at(a),
                b: at(b),
                width: width * k,
                glow: glow * k,
                bend: bend.map(|v| v * k),
                rgba,
            },
            Self::Band {
                a,
                b,
                ra,
                rb,
                waist,
                rgba,
            } => Self::Band {
                a: at(a),
                b: at(b),
                ra: ra * k,
                rb: rb * k,
                waist,
                rgba,
            },
            Self::Rect(p) => Self::Rect(panel(p)),
            Self::Ellipse { panel: p, sweep } => Self::Ellipse {
                panel: panel(p),
                sweep,
            },
            Self::Text {
                run,
                center,
                scale,
                rotation,
                rgba,
            } => Self::Text {
                run,
                center: at(center),
                scale: scale * k,
                rotation,
                rgba,
            },
            Self::Image {
                image,
                center,
                size,
                rotation,
                radius,
                opacity,
                crop,
            } => Self::Image {
                image,
                center: at(center),
                size: size.map(|v| v * k),
                rotation,
                radius: radius * k,
                opacity,
                crop,
            },
        }
    }

    /// `[left, top, right, bottom]` of everything it may touch. Text is not laid out here, so
    /// its box is a generous guess.
    pub fn bounds(&self) -> [f32; 4] {
        let around = |p: P2, r: f32| [p[0] - r, p[1] - r, p[0] + r, p[1] + r];
        let segment = |a: P2, b: P2, r: f32| {
            [
                a[0].min(b[0]) - r,
                a[1].min(b[1]) - r,
                a[0].max(b[0]) + r,
                a[1].max(b[1]) + r,
            ]
        };
        match self {
            Self::Line { a, b, width, .. } => segment(*a, *b, width / 2.0 + 1.0),
            Self::Dot { at, radius, .. } => around(*at, radius + 1.0),
            Self::Glow {
                a,
                b,
                width,
                glow,
                bend,
                ..
            } => {
                let bend: f32 = bend.iter().map(|v| v.abs()).sum();
                segment(*a, *b, width / 2.0 + glow.max(0.0) + bend + 1.0)
            }
            Self::Band { a, b, ra, rb, .. } => segment(*a, *b, ra.max(*rb) + 1.0),
            Self::Rect(p) | Self::Ellipse { panel: p, .. } => {
                let reach = p.size[0].hypot(p.size[1]) / 2.0 + p.glow.max(0.0);
                around(p.center, reach + 1.0)
            }
            Self::Text {
                run, center, scale, ..
            } => {
                let longest = run.text.lines().map(|l| l.chars().count()).max();
                let w = run.size * longest.unwrap_or(0) as f32;
                let h = run.size * 1.5 * (run.text.lines().count().max(1) as f32);
                let wrapped = run
                    .max_width
                    .filter(|max| *max > 0.0 && w > *max)
                    .map_or(h, |max| h * (w / max).ceil());
                around(*center, w.hypot(wrapped) / 2.0 * scale + 1.0)
            }
            Self::Image { center, size, .. } => around(*center, size[0].hypot(size[1]) / 2.0 + 1.0),
        }
    }

    /// The same shape with its opacity multiplied by `k`.
    pub fn faded(mut self, k: f32) -> Self {
        match &mut self {
            Self::Line { rgba, .. }
            | Self::Dot { rgba, .. }
            | Self::Glow { rgba, .. }
            | Self::Band { rgba, .. }
            | Self::Text { rgba, .. } => rgba[3] *= k,
            Self::Rect(panel) | Self::Ellipse { panel, .. } => {
                panel.fill[3] *= k;
                panel.border[3] *= k;
            }
            Self::Image { opacity, .. } => *opacity *= k,
        }
        self
    }
}

/// Everything drawn on one output for one frame. An empty list clears the output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayList(pub Vec<Prim>);

impl DisplayList {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromIterator<Prim> for DisplayList {
    fn from_iter<I: IntoIterator<Item = Prim>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl Extend<Prim> for DisplayList {
    fn extend<I: IntoIterator<Item = Prim>>(&mut self, iter: I) {
        self.0.extend(iter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_moves_positions_and_scales_lengths() {
        let glow = Prim::Glow {
            a: [1.0, 2.0],
            b: [3.0, 4.0],
            width: 2.0,
            glow: 10.0,
            bend: [4.0, 0.0, -2.0],
            rgba: [1.0; 4],
        };
        let mapped = glow.mapped(|[x, y]| [x * 2.0 + 5.0, y * 2.0], 2.0);
        assert_eq!(
            mapped,
            Prim::Glow {
                a: [7.0, 4.0],
                b: [11.0, 8.0],
                width: 4.0,
                glow: 20.0,
                bend: [8.0, 0.0, -4.0],
                rgba: [1.0; 4],
            }
        );
        // The halo and the bend are part of what it may touch.
        assert_eq!(mapped.bounds(), [-28.0, -31.0, 46.0, 43.0]);
    }

    #[test]
    fn fading_scales_every_alpha() {
        let panel = Panel {
            center: [0.0; 2],
            size: [10.0, 10.0],
            rotation: 0.0,
            radius: 0.0,
            fill: [1.0, 1.0, 1.0, 0.5],
            border: [1.0; 4],
            border_width: 1.0,
            glow: 0.0,
        };
        let Prim::Rect(faded) = Prim::Rect(panel).faded(0.5) else {
            unreachable!()
        };
        assert_eq!((faded.fill[3], faded.border[3]), (0.25, 0.5));
    }
}

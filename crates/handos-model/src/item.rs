//! Canvas items: what kinds there are and the properties that can be set on them.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use handos_hands::Role;

use crate::{Bool, Id, Num, Owner, P2, Point, Rgba};

/// Layers. Items of equal z draw in creation order.
pub mod z {
    pub const SKELETON: f32 = -100.0;
    pub const ITEM: f32 = 0.0;
    pub const HELD: f32 = 100.0;
    pub const HUD: f32 = 1000.0;
}

/// What an item draws; fixed when it is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Image,
    Rect,
    Ellipse,
    Line,
    Polyline,
    /// A path that grows after its `From` point until the stroke is finished.
    Stroke,
    /// Draws nothing itself; its children move, turn, scale and fade with it.
    Group,
    /// The host creates one per hand under [`Id::skeleton`].
    Skeleton(Role),
    /// A taut line that vibrates when plucked.
    String,
}

/// One property and its value. An item takes the properties its kind understands; the script
/// runtime has already rejected the others.
#[derive(Clone, Debug)]
pub enum Prop {
    // Every kind.
    /// The anchor: the item's centre follows it.
    At(Point),
    /// Added to the anchor, in world pixels.
    Offset([Num; 2]),
    Follow(Follow),
    /// Radians, clockwise on screen, about the item's centre.
    Rotation(Num),
    Scale(Num),
    Opacity(Num),
    Z(Num),
    Visible(Bool),
    Hit(Hit),
    Tags(Vec<String>),
    OnAnchorLost(AnchorLost),

    /// Text; also the bones of a skeleton, a stroke and a string.
    Color(Rgba),
    /// Glow around lines, shapes, strings and skeletons: how many pixels it reaches.
    Glow(Num),
    /// Line width in pixels: strokes, strings and skeletons.
    Width(Num),
    /// Corner radius in pixels: rectangles, images and text backgrounds.
    Radius(Num),
    /// Width and height in pixels: rectangles, ellipses and images (whose natural size is the
    /// default).
    Extent([Num; 2]),
    /// How much of an ellipse's outline is drawn, 0..=1, clockwise from the top. 1 is all of it;
    /// a progress ring binds it to a number.
    Sweep(Num),

    // Text.
    Text(String),
    /// A family name; the default is the system's sans-serif.
    Font(Option<String>),
    /// Font size in pixels.
    Size(Num),
    Background(Option<Rgba>),
    Padding(f32),
    /// Wraps at this width.
    MaxWidth(Option<f32>),
    /// The box is exactly this wide; the text wraps in it, and [`Prop::Align`] says where in it
    /// the text stands.
    BoxWidth(Option<f32>),
    Align(TextAlign),

    // Image.
    Image(Arc<ImageData>),
    Fit(Fit),

    // Rectangles, ellipses, lines and polylines.
    /// Each vertex is an absolute point or an offset from the item's position.
    Points(Vec<Vertex>),
    Fill(Option<Rgba>),
    Stroke(Option<Rgba>),
    StrokeWidth(Num),

    // Strokes and strings.
    /// A stroke's pen, or a string's first end.
    From(Point),
    /// A string's second end.
    To(Point),
    /// How much a stroke's samples are smoothed, 0..=1.
    Smoothing(f32),

    // Skeletons.
    /// Joint colour and radius; `None` draws no joints.
    Joints(Option<(Rgba, f32)>),
    /// The rim that keeps it visible on any background.
    Outline(Option<Rgba>),

    // Groups.
    /// Each child's own `Offset` places it relative to the group's centre.
    Children(Vec<Id>),
}

/// A polyline vertex.
#[derive(Clone, Debug)]
pub enum Vertex {
    At(Point),
    /// Relative to the item's position, turned and scaled with it.
    Offset(P2),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Follow {
    #[default]
    Rigid,
    Spring {
        stiffness: f32,
        damping: f32,
    },
}

impl Follow {
    pub const DEFAULT_STIFFNESS: f32 = 220.0;
    pub const DEFAULT_DAMPING: f32 = 26.0;
}

/// Where an item can be hit by a pinch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Hit {
    /// Its bounds (a line's or string's own shape).
    #[default]
    Bounds,
    /// This many pixels around its centre.
    Radius(f32),
    None,
}

/// What happens while the hand an item is anchored to is lost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnchorLost {
    /// Hidden until the hand returns.
    #[default]
    Hide,
    /// Stays where it was.
    Hold,
    Remove,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// How an image fills its extent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// All of it, keeping its proportions.
    #[default]
    Contain,
    /// Covers the extent, cropping the longer side.
    Cover,
    /// Stretched.
    Fill,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Easing {
    Linear,
    In,
    #[default]
    Out,
    InOut,
}

impl Easing {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "linear" => Self::Linear,
            "in" => Self::In,
            "out" => Self::Out,
            "in_out" => Self::InOut,
            _ => return None,
        })
    }

    /// Cubic easing of `t` in 0..=1.
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::In => t.powi(3),
            Self::Out => 1.0 - (1.0 - t).powi(3),
            Self::InOut if t < 0.5 => 4.0 * t.powi(3),
            Self::InOut => 1.0 - (2.0 - 2.0 * t).powi(3) / 2.0,
        }
    }
}

/// Decoded pixels: an image file or a screenshot. Renderers cache their copy by `id`.
#[derive(Clone)]
pub struct ImageData {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// Pixels to each logical pixel: 2 for a screenshot of an output at scale 2.
    pub scale: f32,
    /// Straight RGBA, 4 bytes per pixel, rows from the top.
    pub rgba: Arc<[u8]>,
}

impl ImageData {
    /// The largest image a script may put on the canvas.
    pub const MAX_PIXELS: u64 = 16_000_000;

    /// `None` when `rgba` does not hold `width × height` pixels.
    pub fn new(width: u32, height: u32, rgba: impl Into<Arc<[u8]>>) -> Option<Self> {
        static IDS: AtomicU64 = AtomicU64::new(1);
        let rgba = rgba.into();
        let bytes = (u64::from(width) * u64::from(height)).checked_mul(4)?;
        (rgba.len() as u64 == bytes).then(|| Self {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            scale: 1.0,
            rgba,
        })
    }
}

/// The `id` stands for the pixels, so that comparing two display lists stays cheap.
impl PartialEq for ImageData {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.scale == other.scale
    }
}

impl std::fmt::Debug for ImageData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImageData({}x{} #{})", self.width, self.height, self.id)
    }
}

#[derive(Clone, Debug)]
pub struct ItemSpec {
    pub id: Id,
    pub kind: Kind,
    pub owner: Owner,
    pub props: Vec<Prop>,
}

/// Particles thrown from a point: sparkles. They animate by themselves and then are gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Burst {
    pub at: P2,
    pub color: Rgba,
    pub count: u16,
    /// Initial speed in pixels per second; each particle gets between half and all of it.
    pub speed: f32,
    /// Seconds until the last one has faded.
    pub life: f32,
    /// Radius in pixels of the largest.
    pub size: f32,
    /// Pixels per second², downwards.
    pub gravity: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easings_start_at_zero_and_end_at_one() {
        for easing in [Easing::Linear, Easing::In, Easing::Out, Easing::InOut] {
            assert_eq!(easing.at(0.0), 0.0, "{easing:?}");
            assert_eq!(easing.at(1.0), 1.0, "{easing:?}");
            assert!(easing.at(0.3) <= easing.at(0.6), "{easing:?}");
        }
        assert_eq!(Easing::InOut.at(0.5), 0.5);
    }

    #[test]
    fn image_data_must_match_its_size() {
        assert!(ImageData::new(2, 2, vec![0; 16]).is_some());
        assert!(ImageData::new(2, 2, vec![0; 15]).is_none());
        assert!(ImageData::new(1 << 31, 1 << 31, Vec::new()).is_none());
    }
}

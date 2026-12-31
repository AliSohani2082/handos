//! Lower the display list to ordered quads in device pixels. Shapes can share whichever texture
//! is already bound. A new batch is needed only for a different bitmap.

use std::{
    ops::Range,
    sync::{Arc, Once},
};

use handos_model::{P2, Rgba};

use crate::{
    DisplayList, Panel, Prim, TextEngine,
    bitmap::{Bitmap, Images},
};

pub(crate) const MAX_INSTANCES: usize = 131_072;
pub(crate) const SEGMENT: u32 = 0;
pub(crate) const STRING: u32 = 1;
pub(crate) const BAND: u32 = 2;
pub(crate) const RECT: u32 = 3;
pub(crate) const ELLIPSE: u32 = 4;
pub(crate) const IMAGE: u32 = 5;
pub(crate) const MASK: u32 = 6;

/// Vertex attributes in the same order as in draw.wgsl. The local x axis runs along a line,
/// or along a box's top edge. Local y points to its right, downwards at zero rotation.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Instance {
    pub bounds: [f32; 4],
    pub center: P2,
    pub axis: P2,
    pub half: P2,
    pub kind: u32,
    pub radius: f32,
    pub color: Rgba,
    pub border: Rgba,
    pub glow: f32,
    pub stroke: f32,
    pub sweep: f32,
    pub waist: f32,
    /// String amplitudes, the band's second radius or image crop coordinates.
    pub extra: [f32; 4],
}

pub(crate) struct Batch {
    pub range: Range<u32>,
    pub bitmap: Option<Arc<Bitmap>>,
}

#[derive(Default)]
pub(crate) struct Frame {
    pub instances: Vec<Instance>,
    pub batches: Vec<Batch>,
    images: Images,
}

impl Frame {
    pub fn prepare(&mut self, list: &DisplayList, scale: f32, text: &mut TextEngine) {
        self.instances.clear();
        self.batches.clear();
        self.images.begin_frame();
        if !scale.is_finite() || scale <= 0.0 {
            return;
        }
        for prim in &list.0 {
            if self.full() {
                break;
            }
            let prim = prim.mapped(|p| p.map(|x| x * scale), scale);
            let mut item = Instance::default();
            let mut texture = None;
            match prim {
                Prim::Line { a, b, width, rgba } => item.segment(a, b, width * 0.5, rgba),
                Prim::Dot { at, radius, rgba } => item.segment(at, at, radius, rgba),
                Prim::Glow {
                    a,
                    b,
                    width,
                    rgba,
                    glow,
                    bend,
                } => {
                    item.segment(a, b, width * 0.5, rgba);
                    item.kind = STRING;
                    item.glow = glow.max(0.0);
                    if item.half[0] > 0.0 {
                        item.extra[..3].copy_from_slice(&bend);
                    }
                }
                Prim::Band {
                    a,
                    b,
                    ra,
                    rb,
                    waist,
                    rgba,
                } => {
                    item.segment(a, b, ra.max(0.0), rgba);
                    item.kind = BAND;
                    item.extra[0] = rb.max(0.0);
                    item.waist = waist.clamp(0.0, 1.0);
                }
                Prim::Rect(panel) => item.panel(panel, RECT, 1.0),
                Prim::Ellipse { panel, sweep } => item.panel(panel, ELLIPSE, sweep),
                Prim::Image {
                    image,
                    center,
                    size,
                    rotation,
                    radius,
                    opacity,
                    crop,
                } => {
                    let crop = crop.map(|v| v.clamp(0.0, 1.0));
                    if !(size[0] > 0.0
                        && size[1] > 0.0
                        && opacity > 0.0
                        && crop[2] > crop[0]
                        && crop[3] > crop[1])
                    {
                        continue;
                    }
                    texture = self.images.get(&image, size, crop);
                    if texture.is_none() {
                        continue;
                    }
                    item.quad(center, size, rotation, radius);
                    item.kind = IMAGE;
                    item.color = [1.0, 1.0, 1.0, opacity];
                    item.extra = crop;
                }
                Prim::Text {
                    run,
                    center,
                    scale,
                    rotation,
                    rgba,
                } => {
                    if rgba[3] <= 0.0 {
                        continue;
                    }
                    let Some(raster) = text.raster(&run, scale) else {
                        continue;
                    };
                    // Draw a mask made for this very size pixel for pixel, whatever rounding
                    // says about the division.
                    let mut k = scale / raster.scale;
                    if (k - 1.0).abs() < 1e-4 {
                        k = 1.0;
                    }
                    let (sin, cos) = rotation.sin_cos();
                    for tile in &raster.tiles {
                        if self.full() {
                            break;
                        }
                        let bitmap = &tile.bitmap;
                        let size = [bitmap.width as f32 * k, bitmap.height as f32 * k];
                        let [x, y] = tile.offset;
                        let mut at = [
                            center[0] + (x * cos - y * sin) * k,
                            center[1] + (x * sin + y * cos) * k,
                        ];
                        // Snap unrotated, native-size masks to the pixel grid for crisp stems.
                        if k == 1.0 && rotation == 0.0 {
                            for i in 0..2 {
                                let half = size[i] * 0.5;
                                at[i] = (at[i] - half).round() + half;
                            }
                        }
                        item.quad(at, size, rotation, 0.0);
                        item.kind = if bitmap.mask { MASK } else { IMAGE };
                        item.color = rgba;
                        item.extra = [0.0, 0.0, 1.0, 1.0];
                        self.push(item, Some(bitmap.clone()));
                    }
                    continue;
                }
            }
            self.push(item, texture);
        }
    }

    fn full(&self) -> bool {
        static WARNING: Once = Once::new();
        if self.instances.len() < MAX_INSTANCES {
            return false;
        }
        WARNING.call_once(|| {
            tracing::warn!("overlay reached {MAX_INSTANCES} instances, truncating frame")
        });
        true
    }

    fn push(&mut self, mut item: Instance, bitmap: Option<Arc<Bitmap>>) {
        if !item.finish() {
            return;
        }
        let start = self.instances.len() as u32;
        self.instances.push(item);
        // Shapes sample nothing, so they join any batch.
        if let Some(last) = self.batches.last_mut()
            && match (&last.bitmap, &bitmap) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => true,
            }
        {
            last.bitmap = last.bitmap.take().or(bitmap);
            last.range.end += 1;
            return;
        }
        self.batches.push(Batch {
            range: start..start + 1,
            bitmap,
        });
    }
}

impl Instance {
    fn segment(&mut self, a: P2, b: P2, radius: f32, rgba: Rgba) {
        self.kind = SEGMENT;
        let (x, y) = (b[0] - a[0], b[1] - a[1]);
        let length = x.hypot(y);
        self.center = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        self.axis = if length > 0.0 {
            [x / length, y / length]
        } else {
            [1.0, 0.0]
        };
        self.half = [length * 0.5, 0.0];
        self.radius = radius;
        self.color = rgba;
    }

    fn quad(&mut self, center: P2, size: P2, rotation: f32, radius: f32) {
        self.center = center;
        let (sin, cos) = rotation.sin_cos();
        self.axis = [cos, sin];
        self.half = size.map(|n| n * 0.5);
        self.radius = radius.min(self.half[0]).min(self.half[1]).max(0.0);
    }

    fn panel(&mut self, panel: Panel, kind: u32, sweep: f32) {
        self.quad(panel.center, panel.size, panel.rotation, panel.radius);
        self.kind = kind;
        self.color = panel.fill;
        self.stroke = panel.border_width.max(0.0);
        if self.stroke > 0.0 && panel.border[3] > 0.0 {
            self.border = panel.border;
        } else {
            self.stroke = 0.0;
        }
        self.sweep = sweep.clamp(0.0, 1.0);
        let (sin, cos) = (self.sweep * std::f32::consts::TAU).sin_cos();
        self.extra = [sin, cos, 0.0, 0.0];
        self.glow = panel.glow.max(0.0);
    }

    /// How far its colour gets beyond `half`, the soft edge included.
    pub fn pad(&self) -> f32 {
        let line = match self.kind {
            BAND => self.radius.max(self.extra[0]),
            STRING => self.radius + self.extra.iter().map(|n| n.abs()).sum::<f32>(),
            SEGMENT => self.radius,
            _ => 0.0,
        };
        line + self.glow + 1.0
    }

    fn finish(&mut self) -> bool {
        let [w, h] = self.half;
        let empty = if self.kind <= BAND {
            self.radius <= 0.0 && (self.kind != BAND || self.extra[0] <= 0.0)
        } else {
            w <= 0.0 || h <= 0.0
        };
        if empty || self.color[3] <= 0.0 && self.border[3] <= 0.0 {
            return false;
        }
        self.color = self.color.map(|n| n.clamp(0.0, 1.0));
        self.border = self.border.map(|n| n.clamp(0.0, 1.0));
        let [cos, sin] = self.axis.map(f32::abs);
        let pad = self.pad();
        let (dx, dy) = (w * cos + h * sin + pad, w * sin + h * cos + pad);
        let [x, y] = self.center;
        self.bounds = [
            (x - dx).floor(),
            (y - dy).floor(),
            (x + dx).ceil(),
            (y + dy).ceil(),
        ];
        // The kind is a small u32 whose bit pattern is also a finite float.
        bytemuck::cast_slice::<Self, f32>(std::slice::from_ref(self))
            .iter()
            .all(|n| n.is_finite())
    }
}

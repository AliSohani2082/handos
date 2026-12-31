//! Software counterpart of draw.wgsl. All distances are in physical pixels, including the
//! one-pixel transition across an edge. The framebuffer holds premultiplied sRGB bytes.

use std::{f32::consts::PI, ops::Range};

use handos_model::{P2, Rgba};

use crate::{
    DisplayList, TextEngine,
    bitmap::Bitmap,
    instance::{BAND, ELLIPSE, Frame, IMAGE, Instance, MASK, STRING},
};

/// Points on a bent string tried for each pixel, the same as in draw.wgsl.
const STRING_STEPS: u32 = 4;

/// Reusable transparent RGBA8 framebuffer, top row first.
pub struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    /// Which part of each row this frame has drawn on.
    inked: Vec<Range<u32>>,
    frame: Frame,
}

impl Canvas {
    /// Dimensions in physical pixels. An invalid or oversized canvas is empty.
    pub fn new(width: u32, height: u32) -> Self {
        let count = u64::from(width) * u64::from(height);
        let (width, height) = if count > 64 * 1024 * 1024 {
            (0, 0)
        } else {
            (width, height)
        };
        Self {
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
            inked: vec![0..0; height as usize],
            frame: Frame::default(),
        }
    }

    /// Clear and draw a frame. Scale is physical pixels per logical pixel.
    pub fn draw(&mut self, list: &DisplayList, scale: f32, text: &mut TextEngine) {
        for (y, inked) in self.inked.iter_mut().enumerate() {
            let row = y * self.width as usize;
            let inked = std::mem::take(inked);
            self.pixels[(row + inked.start as usize) * 4..(row + inked.end as usize) * 4].fill(0);
        }
        if self.pixels.is_empty() {
            return;
        }
        self.frame.prepare(list, scale, text);
        for batch in &self.frame.batches {
            for i in batch.range.clone() {
                let item = &self.frame.instances[i as usize];
                let [left, top, right, bottom] = item.bounds.map(|n| n as u32);
                let right = right.min(self.width);
                let [cos, sin] = item.axis;
                for y in top..bottom.min(self.height) {
                    let dy = y as f32 + 0.5 - item.center[1];
                    let [l, r] = across(item, dy).map(|dx| dx + item.center[0]);
                    let (l, r) = (left.max(l.floor() as u32), right.min(r.ceil() as u32));
                    if l >= r {
                        continue;
                    }
                    let inked = &mut self.inked[y as usize];
                    *inked = if inked.start == inked.end {
                        l..r
                    } else {
                        inked.start.min(l)..inked.end.max(r)
                    };
                    let first = ((y * self.width + l) * 4) as usize;
                    let end = first + ((r - l) * 4) as usize;
                    let row = self.pixels[first..end].as_chunks_mut::<4>().0;
                    for (x, pixel) in (l..r).zip(row) {
                        let dx = x as f32 + 0.5 - item.center[0];
                        let local = [dx * cos + dy * sin, dy * cos - dx * sin];
                        let color = shade(item, local, batch.bitmap.as_deref());
                        if color[3] > 0.0 {
                            for (dst, src) in pixel.iter_mut().zip(color) {
                                *dst =
                                    (src * 255.0 + f32::from(*dst) * (1.0 - color[3]) + 0.5) as u8;
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The columns of each row that were drawn on, for those who copy only what changed.
    pub fn inked(&self) -> &[Range<u32>] {
        &self.inked
    }

    /// Lays the frame over an opaque RGBA8 picture of the same size.
    pub fn over(&self, picture: &mut [u8]) {
        let frame = self.pixels.as_chunks::<4>().0;
        for (below, above) in picture.as_chunks_mut::<4>().0.iter_mut().zip(frame) {
            if above[3] == 0 {
                continue;
            }
            let through = u16::from(255 - above[3]);
            for c in 0..3 {
                let light = (u16::from(below[c]) * through + 127) / 255;
                below[c] = above[c].saturating_add(light as u8);
            }
        }
    }
}

/// Where a row `dy` below the centre of `item` crosses the rotated box around it, from the centre.
/// The upright box of a long slanted line is mostly empty.
fn across(item: &Instance, dy: f32) -> [f32; 2] {
    let [cos, sin] = item.axis;
    let pad = item.pad();
    let [w, h] = item.half.map(|half| half + pad);
    // |dx * k + c| <= half
    let slab = |k: f32, c: f32, half: f32| {
        if k.abs() < 1e-6 {
            [f32::MIN, f32::MAX]
        } else {
            let (a, b) = ((-half - c) / k, (half - c) / k);
            [a.min(b), a.max(b)]
        }
    };
    let ([a, b], [c, d]) = (slab(cos, dy * sin, w), slab(-sin, dy * cos, h));
    [a.max(c), b.min(d)]
}

fn length(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

fn coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn premul([r, g, b, a]: Rgba) -> Rgba {
    [r * a, g * a, b * a, a]
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn halo(d: f32, reach: f32) -> f32 {
    if reach <= 0.0 {
        return 0.0;
    }
    let level = (1.0 - d.max(0.0) / reach).max(0.0);
    0.55 * level * level * level
}

fn shade(i: &Instance, p @ [x, y]: P2, bitmap: Option<&Bitmap>) -> Rgba {
    let [w, h] = i.half;
    if i.kind <= BAND {
        let mut radius = i.radius;
        let mut distance = length((x.abs() - w).max(0.0), y);
        if i.kind == BAND {
            if w > 0.0 {
                let t = (0.5 + 0.5 * x / w).clamp(0.0, 1.0);
                radius =
                    (radius + (i.extra[0] - radius) * t) * (1.0 - i.waist * 4.0 * t * (1.0 - t));
                // The two anchor discs remain round even at a very narrow waist.
                distance = (distance - radius)
                    .min(length(x + w, y) - i.radius)
                    .min(length(x - w, y) - i.extra[0]);
                radius = 0.0;
            } else {
                radius = radius.max(i.extra[0]);
            }
        } else if i.kind == STRING && i.extra != [0.0; 4] {
            let reach = radius + i.glow + 1.0;
            if x.abs() > w + reach
                || y.abs() > i.extra[0].abs() + i.extra[1].abs() + i.extra[2].abs() + reach
            {
                return [0.0; 4];
            }
            distance = string_distance(p, w, i.extra);
        }
        let d = distance - radius;
        let cover = coverage(d);
        if i.kind == STRING {
            let core = mix(i.color, [1.0, 1.0, 1.0, i.color[3]], 0.32);
            return mix(
                premul(i.color).map(|c| c * halo(d, i.glow)),
                premul(core),
                cover,
            );
        }
        return premul(i.color).map(|c| c * cover);
    }

    let d = if i.kind == ELLIPSE {
        ellipse(x.abs(), y.abs(), w, h)
    } else {
        let dx = x.abs() - w + i.radius;
        let dy = y.abs() - h + i.radius;
        length(dx.max(0.0), dy.max(0.0)) + dx.max(dy).min(0.0) - i.radius
    };
    let cover = coverage(d);
    if i.kind >= IMAGE {
        if cover == 0.0 {
            return [0.0; 4];
        }
        let Some(bitmap) = bitmap else {
            return [0.0; 4];
        };
        let [u, v, s, t] = i.extra;
        let uv = [
            u + (s - u) * (0.5 + 0.5 * x / w),
            v + (t - v) * (0.5 + 0.5 * y / h),
        ];
        let texel = sample(bitmap, uv);
        return if i.kind == MASK {
            premul(i.color).map(|c| c * texel[0] * cover)
        } else {
            texel.map(|c| c * i.color[3] * cover)
        };
    }

    let mut surface = premul(i.color);
    let mut light = surface;
    if i.stroke > 0.0 {
        let arc = if i.sweep >= 1.0 {
            1.0
        } else if i.sweep <= 0.0 {
            0.0
        } else {
            // Signed distances from the two rays, with the origin at twelve o'clock.
            let end = -x * i.extra[1] - y * i.extra[0];
            coverage(-if i.sweep <= 0.5 {
                x.min(end)
            } else {
                x.max(end)
            })
        };
        light = premul(i.border).map(|c| c * arc);
        let stroke = light.map(|c| c * coverage(-d - i.stroke));
        for c in 0..4 {
            surface[c] = stroke[c] + surface[c] * (1.0 - stroke[3]);
        }
    }
    mix(light.map(|c| c * halo(d, i.glow)), surface, cover)
}

/// Distance to the bent centre line. Walk along the curve by projecting onto its tangent, and trust
/// a tangent point only once the walk has settled: far from a short, strongly bent string it lies
/// well off the curve and would put a halo where there is no string. One sin/cos pair gives all
/// three harmonics, and clamping the walk to the string's length rounds its ends.
fn string_distance([x, y]: P2, w: f32, [a, b, c, _]: Rgba) -> f32 {
    let rate = PI / (2.0 * w);
    let mut u = x.clamp(-w, w);
    let mut distance = f32::MAX;
    for n in 0..STRING_STEPS {
        let (s, k) = ((u + w) * rate).sin_cos();
        let offset = s * (a + 2.0 * b * k + c * (4.0 * k * k - 1.0));
        distance = distance.min(length(x - u, y - offset));
        if n + 1 == STRING_STEPS {
            break;
        }
        let slope =
            rate * (a * k + 2.0 * b * (2.0 * k * k - 1.0) + 3.0 * c * k * (4.0 * k * k - 3.0));
        let step = ((x - u + slope * (y - offset)) / (1.0 + slope * slope)).clamp(-w - u, w - u);
        if step.abs() < 0.5 {
            return distance.min(length(x - u - step, y - offset - slope * step));
        }
        u += step;
    }
    distance
}

/// Nearest point on an ellipse by projecting from its local centre of curvature. This keeps
/// the inside border a constant width even near the ends of a long, narrow ellipse.
fn ellipse(x: f32, y: f32, w: f32, h: f32) -> f32 {
    if w == h {
        return length(x, y) - w;
    }
    let delta = w * w - h * h;
    let (mut a, mut b) = (
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    );
    for _ in 0..3 {
        let ex = delta * a * a * a / w;
        let ey = -delta * b * b * b / h;
        let ratio = length(w * a - ex, h * b - ey) / length(x - ex, y - ey).max(1e-6);
        a = ((ex + (x - ex) * ratio) / w).clamp(0.0, 1.0);
        b = ((ey + (y - ey) * ratio) / h).clamp(0.0, 1.0);
        let len = length(a, b).max(1e-6);
        a /= len;
        b /= len;
    }
    let distance = length(x - w * a, y - h * b);
    if (x / w) * (x / w) + (y / h) * (y / h) < 1.0 {
        -distance
    } else {
        distance
    }
}

fn sample(bitmap: &Bitmap, [u, v]: P2) -> Rgba {
    let axis = |t: f32, n: u32| {
        let p = (t * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let i = p as u32;
        (i, (i + 1).min(n - 1), p - i as f32)
    };
    let (x, s, dx) = axis(u, bitmap.width);
    let (y, t, dy) = axis(v, bitmap.height);
    let read = |x, y| {
        let i = (y * bitmap.width + x) as usize;
        if bitmap.mask {
            [f32::from(bitmap.pixels[i]) / 255.0; 4]
        } else {
            std::array::from_fn(|c| f32::from(bitmap.pixels[i * 4 + c]) / 255.0)
        }
    };
    mix(
        mix(read(x, y), read(s, y), dx),
        mix(read(x, t), read(s, t), dx),
        dy,
    )
}

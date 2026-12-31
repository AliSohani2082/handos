//! Pixels shared by the software sampler and GPU uploads. Filter in premultiplied sRGB so a
//! transparent pixel's hidden colour cannot bleed into a thumbnail.

use std::{collections::HashMap, sync::Arc};

use handos_model::{P2, item::ImageData};

pub(crate) const KEEP_FRAMES: u64 = 120;
/// The longest side of an image copy: what every Vulkan device can hold in one texture.
const MAX_SIDE: u32 = 4096;
/// Room for the largest single copy, so that any image can be drawn.
const IMAGE_CACHE_BYTES: usize = MAX_SIDE as usize * MAX_SIDE as usize * 4;

pub(crate) struct Bitmap {
    pub width: u32,
    pub height: u32,
    /// One byte of glyph coverage or four bytes of premultiplied RGBA per pixel.
    pub pixels: Vec<u8>,
    pub mask: bool,
}

impl Bitmap {
    pub fn new(width: u32, height: u32, mask: bool) -> Self {
        let channels = if mask { 1 } else { 4 };
        Self {
            width,
            height,
            mask,
            pixels: vec![0; width as usize * height as usize * channels],
        }
    }
}

#[derive(Default)]
pub(crate) struct Images {
    copies: HashMap<(u64, u32, u32), (u64, Arc<Bitmap>)>,
    frame: u64,
    bytes: usize,
}

impl Images {
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.copies.retain(|_, (last, bitmap)| {
            if self.frame.wrapping_sub(*last) > KEEP_FRAMES {
                self.bytes -= bitmap.pixels.len();
                false
            } else {
                true
            }
        });
    }

    pub fn get(
        &mut self,
        image: &ImageData,
        [w, h]: P2,
        [u, v, s, t]: [f32; 4],
    ) -> Option<Arc<Bitmap>> {
        let count = u64::from(image.width) * u64::from(image.height);
        if count == 0 || count > ImageData::MAX_PIXELS || image.rgba.len() as u64 != count * 4 {
            return None;
        }
        // Separate levels on the two axes also handle stretched images. Keep at least one
        // source pixel per output pixel until the next power-of-two reduction.
        let level = |n: u32, fraction: f32, extent: f32| {
            let ratio = (n as f32 * fraction / extent) as u32;
            let shift = ratio.max(1).ilog2();
            (n >> shift).clamp(1, MAX_SIDE)
        };
        let width = level(image.width, s - u, w);
        let height = level(image.height, t - v, h);
        let key = (image.id, width, height);
        if let Some((last, bitmap)) = self.copies.get_mut(&key) {
            *last = self.frame;
            return Some(bitmap.clone());
        }
        let bytes = width as usize * height as usize * 4;
        while self.bytes + bytes > IMAGE_CACHE_BYTES {
            let key = self
                .copies
                .iter()
                .min_by_key(|(_, (last, _))| *last)?
                .0
                .to_owned();
            if let Some((_, old)) = self.copies.remove(&key) {
                self.bytes -= old.pixels.len();
            }
        }
        let bitmap = Arc::new(shrink(image, width, height));
        self.bytes += bytes;
        self.copies.insert(key, (self.frame, bitmap.clone()));
        Some(bitmap)
    }
}

/// Box filter the source directly, without allocating intermediate levels.
fn shrink(image: &ImageData, width: u32, height: u32) -> Bitmap {
    let mut out = Bitmap::new(width, height, false);
    let span = |i: u32, full: u32, reduced: u32| {
        let edge = |x: u32| (u64::from(x) * u64::from(full) / u64::from(reduced)) as usize;
        edge(i)..edge(i + 1)
    };
    for y in 0..height {
        let rows = span(y, image.height, height);
        for x in 0..width {
            let cols = span(x, image.width, width);
            let count = (rows.len() * cols.len()) as u64;
            let mut sum = [0u64; 4];
            for row in rows.clone() {
                let offset = row * image.width as usize;
                let line = &image.rgba[(offset + cols.start) * 4..(offset + cols.end) * 4];
                for p in line.as_chunks::<4>().0 {
                    let alpha = u64::from(p[3]);
                    for c in 0..3 {
                        sum[c] += u64::from(p[c]) * alpha;
                    }
                    sum[3] += alpha * 255;
                }
            }
            let start = ((y * width + x) * 4) as usize;
            let divisor = count * 255;
            out.pixels[start..start + 4]
                .copy_from_slice(&sum.map(|v| ((v + divisor / 2) / divisor) as u8));
        }
    }
    out
}

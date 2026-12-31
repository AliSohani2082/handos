//! Shape in logical pixels once. Only the coverage masks depend on output resolution.

use std::sync::{Arc, LazyLock, Mutex};

use cosmic_text::{
    Align, Attrs, Buffer, Family, FontSystem, LayoutGlyph, Metrics, Shaping, SwashCache,
    SwashContent, SwashImage, fontdb,
};
use handos_model::{P2, item::TextAlign};

use crate::{Measure, TextRun, bitmap::Bitmap};

pub(crate) const PIXEL_BUDGET: usize = 8 * 1024 * 1024;
const MAX_LAYOUTS: usize = 256;
const MAX_RASTERS: usize = 512;

// The scene and every output share font discovery. Cache hits take no lock.
static FONTS: LazyLock<Mutex<Option<FontSystem>>> = LazyLock::new(|| {
    let mut system = FontSystem::new();
    let db = system.db();
    let Some(first) = db.faces().next() else {
        tracing::warn!("no system fonts found, overlay text disabled");
        return Mutex::new(None);
    };
    // cosmic-text defaults to Open Sans, which many Linux distributions do not ship.
    let family = [
        "Open Sans",
        "Noto Sans",
        "DejaVu Sans",
        "Liberation Sans",
        "Arial",
    ]
    .into_iter()
    .find(|name| {
        db.query(&fontdb::Query {
            families: &[Family::Name(name)],
            ..Default::default()
        })
        .is_some()
    })
    .or_else(|| {
        db.faces()
            .flat_map(|f| &f.families)
            .map(|f| f.0.as_str())
            .find(|s| s.contains("Sans"))
    })
    .or_else(|| first.families.first().map(|f| f.0.as_str()))
    .map(str::to_owned);
    if let Some(name) = family {
        system.db_mut().set_sans_serif_family(name);
    }
    Mutex::new(Some(system))
});

/// Finds the system's fonts, which the first text otherwise has to wait for.
pub fn load_fonts() {
    LazyLock::force(&FONTS);
}

/// Caches layouts and up to 8 MiB of rasterised runs. Constructing it does no font I/O.
#[derive(Default)]
pub struct TextEngine {
    layouts: Vec<Layout>,
    rasters: Vec<Raster>,
    bytes: usize,
    clock: u64,
    #[cfg(test)]
    pub(crate) shapes: usize,
    #[cfg(test)]
    pub(crate) paints: usize,
}

struct Layout {
    run: TextRun,
    id: u64,
    used: u64,
    size: P2,
    glyphs: Vec<LayoutGlyph>,
}

pub(crate) struct Raster {
    layout: u64,
    /// The size asked for, from `size_key`.
    key: u32,
    used: u64,
    bytes: usize,
    pub scale: f32,
    pub tiles: Vec<Tile>,
}

pub(crate) struct Tile {
    /// Centre relative to the centre of the text block, in raster pixels.
    pub offset: P2,
    pub bitmap: Arc<Bitmap>,
}

impl Measure for TextEngine {
    fn measure(&mut self, run: &TextRun) -> P2 {
        self.layout(run).map_or([0.0; 2], |i| self.layouts[i].size)
    }
}

impl TextEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// The shaped glyphs in drawing order, for tests of shaping and direction.
    #[cfg(test)]
    pub(crate) fn glyphs(&mut self, run: &TextRun) -> Vec<LayoutGlyph> {
        self.layout(run)
            .map_or_else(Vec::new, |i| self.layouts[i].glyphs.clone())
    }

    /// Bytes of glyph masks held now.
    #[cfg(test)]
    pub(crate) fn pixel_bytes(&self) -> usize {
        self.bytes
    }

    fn layout(&mut self, run: &TextRun) -> Option<usize> {
        self.clock = self.clock.wrapping_add(1);
        if let Some(i) = self.layouts.iter().position(|l| l.run == *run) {
            self.layouts[i].used = self.clock;
            return Some(i);
        }
        if !(0.01..=16384.0).contains(&run.size)
            || run.text.is_empty()
            || run.text.len() > 4096 * 4
            || run.max_width.is_some_and(|w| !w.is_finite() || w <= 0.0)
        {
            return None;
        }
        let mut fonts = FONTS.lock().ok()?;
        let system = fonts.as_mut()?;
        let mut buffer = Buffer::new_empty(Metrics::new(run.size, run.size * 1.3));
        buffer.set_size(run.max_width, None);
        let family = run.font.as_deref().map_or(Family::SansSerif, Family::Name);
        buffer.set_text(
            &run.text,
            &Attrs::new().family(family),
            Shaping::Advanced,
            Some(Align::Left),
        );
        buffer.shape_until_scroll(system, false);
        drop(fonts);
        let mut size = [0.0_f32; 2];
        for line in buffer.layout_runs() {
            size[0] = size[0].max(line.line_w);
            size[1] = line.line_top + line.line_height;
        }
        // max_width is a wrapping limit. Align short lines within the longest actual line.
        let align = match run.align {
            TextAlign::Left => 0.0,
            TextAlign::Center => 0.5,
            TextAlign::Right => 1.0,
        };
        let mut glyphs = Vec::new();
        for line in buffer.layout_runs() {
            for mut glyph in line.glyphs.iter().cloned() {
                glyph.x += (size[0] - line.line_w) * align;
                glyph.y += line.line_y;
                glyphs.push(glyph);
            }
        }
        if self.layouts.len() >= MAX_LAYOUTS {
            let i = self
                .layouts
                .iter()
                .enumerate()
                .min_by_key(|(_, l)| l.used)?
                .0;
            let old = self.layouts.swap_remove(i);
            self.rasters.retain(|r| {
                if r.layout == old.id {
                    self.bytes -= r.bytes;
                    false
                } else {
                    true
                }
            });
        }
        #[cfg(test)]
        {
            self.shapes += 1;
        }
        self.layouts.push(Layout {
            run: run.clone(),
            id: self.clock,
            used: self.clock,
            size,
            glyphs,
        });
        Some(self.layouts.len() - 1)
    }

    pub(crate) fn raster(&mut self, run: &TextRun, scale: f32) -> Option<&Raster> {
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let index = self.layout(run)?;
        let layout = &self.layouts[index];
        let key = size_key(scale * run.size);
        if let Some(i) = self
            .rasters
            .iter()
            .position(|r| r.layout == layout.id && r.key == key)
        {
            self.rasters[i].used = self.clock;
            return self.rasters.get(i);
        }
        let mut fonts = FONTS.lock().ok()?;
        let system = fonts.as_mut()?;
        // A block too large for the whole cache is drawn from a smaller, softer mask, which is
        // better than painting it again every frame only to throw it away.
        let mut pixels = key as f32 / 4.0;
        let mut raster = loop {
            if let Some(raster) = Raster::paint(system, layout, pixels) {
                break raster;
            }
            if pixels <= 1.0 {
                return None;
            }
            pixels = (pixels / 2.0).max(1.0);
        };
        drop(fonts);
        raster.key = key;
        while self.bytes + raster.bytes > PIXEL_BUDGET || self.rasters.len() >= MAX_RASTERS {
            let i = self
                .rasters
                .iter()
                .enumerate()
                .min_by_key(|(_, r)| r.used)?
                .0;
            self.bytes -= self.rasters.swap_remove(i).bytes;
        }
        #[cfg(test)]
        {
            self.paints += 1;
        }
        self.bytes += raster.bytes;
        self.rasters.push(raster);
        self.rasters.last()
    }
}

/// The font size a mask is made at, in quarter pixels. Small text is kept to a quarter so that
/// common fractional output scales stay sharp; large text to whole pixels, where the difference
/// cannot be seen and an animated scale would otherwise fill the cache.
fn size_key(pixels: f32) -> u32 {
    let pixels = pixels.clamp(1.0, 512.0);
    if pixels < 48.0 {
        (pixels * 4.0).round() as u32
    } else {
        pixels.round() as u32 * 4
    }
}

impl Raster {
    /// `None` when the masks would not fit in the cache.
    fn paint(fonts: &mut FontSystem, layout: &Layout, pixels: f32) -> Option<Self> {
        let scale = pixels / layout.run.size;
        let mut raster = Self {
            layout: layout.id,
            used: layout.used,
            key: 0,
            scale,
            bytes: 0,
            tiles: Vec::new(),
        };
        let mut glyphs = Vec::new();
        let mut bounds = [0; 4];
        let mut mask = true;
        let mut swash = SwashCache::new();
        for glyph in &layout.glyphs {
            let physical = glyph.physical((0.0, 0.0), scale);
            let Some(image) = swash.get_image_uncached(fonts, physical.cache_key) else {
                continue;
            };
            let p = image.placement;
            if p.width == 0 || p.height == 0 {
                continue;
            }
            let x = physical.x + p.left;
            let y = physical.y - p.top;
            let right = x + p.width as i32;
            let bottom = y + p.height as i32;
            let mono = image.content == SwashContent::Mask;
            let [l, t, r, b] = bounds;
            let joined = [l.min(x), t.min(y), r.max(right), b.max(bottom)];
            // Long lines and mixed emoji runs need more than one texture. Keep glyphs intact.
            if !glyphs.is_empty()
                && (mask != mono
                    || joined[2] - joined[0] > 2048
                    || joined[3] - joined[1] > 2048
                    || glyphs.len() >= 512)
            {
                raster.tile(&mut glyphs, bounds, mask, layout.size)?;
            }
            bounds = if glyphs.is_empty() {
                [x, y, right, bottom]
            } else {
                joined
            };
            mask = mono;
            glyphs.push((x, y, image));
        }
        if !glyphs.is_empty() {
            raster.tile(&mut glyphs, bounds, mask, layout.size)?;
        }
        Some(raster)
    }

    fn tile(
        &mut self,
        glyphs: &mut Vec<(i32, i32, SwashImage)>,
        [l, t, r, b]: [i32; 4],
        mask: bool,
        size: P2,
    ) -> Option<()> {
        // A transparent texel on all sides lets the linear sampler fade out at the ink edges.
        let width = (r - l + 2) as u32;
        let height = (b - t + 2) as u32;
        let channels = if mask { 1 } else { 4 };
        self.bytes += width as usize * height as usize * channels;
        if self.bytes > PIXEL_BUDGET {
            return None;
        }
        let mut bitmap = Bitmap::new(width, height, mask);
        for (x, y, image) in glyphs.drain(..) {
            let stride = image.placement.width as usize * channels;
            let rows = image.placement.height as usize;
            for (row, data) in image.data.chunks_exact(stride).take(rows).enumerate() {
                let start = ((row + (y - t + 1) as usize) * width as usize + (x - l + 1) as usize)
                    * channels;
                let dst = &mut bitmap.pixels[start..start + stride];
                for (src, out) in data
                    .chunks_exact(channels)
                    .zip(dst.chunks_exact_mut(channels))
                {
                    let alpha = u32::from(src[channels - 1]);
                    for c in 0..channels {
                        let value = if c == channels - 1 {
                            255
                        } else {
                            u32::from(src[c])
                        };
                        out[c] =
                            ((value * alpha + u32::from(out[c]) * (255 - alpha) + 127) / 255) as u8;
                    }
                }
            }
        }
        let offset = [
            ((l + r) as f32 - size[0] * self.scale) * 0.5,
            ((t + b) as f32 - size[1] * self.scale) * 0.5,
        ];
        self.tiles.push(Tile {
            offset,
            bitmap: Arc::new(bitmap),
        });
        Some(())
    }
}

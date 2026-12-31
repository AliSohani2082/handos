//! Capture composited pixels after the overlay unmap reaches the compositor.

use std::{
    sync::{Arc, mpsc},
    time::Duration,
};

use handos_model::item::ImageData;
use handos_platform::{OutputId, PlatformError, Rect, SystemReply};
use x11rb::{
    connection::Connection,
    protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder, Visualtype, Window},
    rust_connection::RustConnection,
};

use crate::{Replies, X11, error};

// Allow two 60 Hz refresh intervals for xfwm4 to remove an unmapped overlay.
const REPAINT: Duration = Duration::from_millis(34);

pub(crate) struct Capture {
    token: u64,
    rect: Rect,
    sync: bool,
}

pub(crate) fn start(
    replies: Replies,
    overlay: Arc<RustConnection>,
) -> Result<mpsc::Sender<Capture>, PlatformError> {
    let (conn, screen) = x11rb::connect(None).map_err(error)?;
    let screen = &conn.setup().roots[screen];
    let root = screen.root;
    let visual = screen
        .allowed_depths
        .iter()
        .flat_map(|d| &d.visuals)
        .find(|v| v.visual_id == screen.root_visual)
        .copied()
        .ok_or_else(|| error("could not find the X11 root visual"))?;
    let (tx, rx) = mpsc::channel::<Capture>();
    std::thread::Builder::new()
        .name("handos-x11-capture".into())
        .spawn(move || {
            while let Ok(request) = rx.recv() {
                let result = (|| {
                    if request.sync {
                        x11rb::wrapper::ConnectionExt::sync(overlay.as_ref()).map_err(error)?;
                    }
                    std::thread::sleep(REPAINT);
                    grab(&conn, root, visual, request.rect)
                })();
                replies.send(request.token, result);
            }
        })
        .map_err(error)?;
    Ok(tx)
}

impl X11 {
    pub(crate) fn capture_region(
        &mut self,
        token: u64,
        output: OutputId,
        rect: Option<Rect>,
    ) -> Result<(), PlatformError> {
        let surface = self
            .outputs
            .iter()
            .find(|s| s.info.id == output)
            .ok_or(PlatformError::UnknownOutput(output))?;
        let output = surface.info.logical_rect;
        let rect = rect.unwrap_or(Rect {
            x: 0,
            y: 0,
            ..output
        });
        let left = rect.x.clamp(0, output.width);
        let top = rect.y.clamp(0, output.height);
        let right = rect.x.saturating_add(rect.width).clamp(0, output.width);
        let bottom = rect.y.saturating_add(rect.height).clamp(0, output.height);
        if left >= right || top >= bottom {
            return Err(error("empty X11 capture region"));
        }
        self.paint()?;
        let sync = self.overlay_clear.take().is_some();
        self.pictures
            .send(Capture {
                token,
                rect: Rect {
                    x: output.x + left,
                    y: output.y + top,
                    width: right - left,
                    height: bottom - top,
                },
                sync,
            })
            .map_err(error)
    }
}

fn grab(
    conn: &RustConnection,
    root: Window,
    visual: Visualtype,
    rect: Rect,
) -> Result<SystemReply, PlatformError> {
    let geometry = conn
        .get_geometry(root)
        .map_err(error)?
        .reply()
        .map_err(error)?;
    let x = rect.x.max(0);
    let y = rect.y.max(0);
    let w = (rect.x + rect.width).min(i32::from(geometry.width)) - x;
    let h = (rect.y + rect.height).min(i32::from(geometry.height)) - y;
    if w <= 0 || h <= 0 || w as u64 * h as u64 > ImageData::MAX_PIXELS {
        return Err(error("invalid X11 capture dimensions"));
    }
    let raw = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            root,
            i16::try_from(x).map_err(error)?,
            i16::try_from(y).map_err(error)?,
            w as u16,
            h as u16,
            u32::MAX,
        )
        .map_err(error)?
        .reply()
        .map_err(error)?;
    let format = conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|f| f.depth == raw.depth)
        .ok_or_else(|| error("unknown X11 capture pixel format"))?;
    let bpp = usize::from(format.bits_per_pixel);
    let pad = usize::from(format.scanline_pad);
    if !matches!(bpp, 8 | 16 | 24 | 32) || pad == 0 {
        return Err(error("unsupported X11 capture pixel format"));
    }
    let stride = (w as usize * bpp).div_ceil(pad) * (pad / 8);
    if raw.data.len() < stride * h as usize {
        return Err(error("short X11 capture"));
    }
    let little = conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
    let masks = [visual.red_mask, visual.green_mask, visual.blue_mask].map(|mask| {
        let shift = mask.trailing_zeros().min(31);
        (mask, shift, u64::from((mask >> shift).max(1)))
    });
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for row in raw.data.chunks_exact(stride).take(h as usize) {
        for pixel in row.chunks_exact(bpp / 8).take(w as usize) {
            let mut word = [0; 4];
            let value = if little {
                word[..pixel.len()].copy_from_slice(pixel);
                u32::from_le_bytes(word)
            } else {
                word[4 - pixel.len()..].copy_from_slice(pixel);
                u32::from_be_bytes(word)
            };
            for (mask, shift, range) in masks {
                rgba.push((u64::from((value & mask) >> shift) * 255 / range) as u8);
            }
            rgba.push(255);
        }
    }
    let image = ImageData::new(w as u32, h as u32, rgba)
        .ok_or_else(|| error("invalid X11 capture pixels"))?;
    Ok(SystemReply::Capture(Arc::new(image)))
}

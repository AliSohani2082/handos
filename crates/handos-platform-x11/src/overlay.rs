//! RandR output lifetimes, click-through surfaces, and damage uploads.

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use handos_platform::{DisplayList, OutputId, OutputInfo, Overlay, PlatformError, Rect};
use handos_render::Canvas;
use x11rb::{
    NONE,
    connection::{Connection, RequestConnection},
    protocol::{
        randr::{Connection as RandrConnection, ConnectionExt as _, Rotation},
        shape::{ConnectionExt as _, SK, SO},
        xproto::{
            ClipOrdering, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux,
            EventMask, Gcontext, ImageFormat, ImageOrder, Pixmap, Rectangle, StackMode, Visibility,
            VisibilityNotifyEvent, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
};

use crate::{X11, error};

const RERAISE: Duration = Duration::from_millis(150);

pub(crate) struct Output {
    pub(crate) info: OutputInfo,
    connector: u32,
    surface: Option<Surface>,
}

struct Surface {
    window: Window,
    /// The pieces of a picture come together here. In the window one could watch them arrive.
    buffer: Pixmap,
    gc: Gcontext,
    /// Copies from the buffer to the window, and of that only what `changed`.
    copier: Gcontext,
    changed: Vec<Rectangle>,
    width: usize,
    mapped: bool,
    raised: bool,
    list: DisplayList,
    /// `list` is newer than what the window shows.
    stale: bool,
    canvas: Canvas,
    previous: Vec<Range<u32>>,
    upload: Vec<u8>,
    shape: Vec<Rectangle>,
}

impl Surface {
    fn new(x: &X11, info: &OutputInfo) -> Result<Self, PlatformError> {
        let rect = info.logical_rect;
        let width = u16::try_from(rect.width).map_err(error)?;
        let height = u16::try_from(rect.height).map_err(error)?;
        let window = x.conn.generate_id().map_err(error)?;
        let buffer = x.conn.generate_id().map_err(error)?;
        let gc = x.conn.generate_id().map_err(error)?;
        let copier = x.conn.generate_id().map_err(error)?;
        x.conn
            .create_window(
                32,
                window,
                x.root,
                rect.x as i16,
                rect.y as i16,
                width,
                height,
                0,
                WindowClass::INPUT_OUTPUT,
                x.visual,
                &CreateWindowAux::new()
                    .background_pixel(0)
                    .border_pixel(0)
                    .colormap(x.colormap)
                    .override_redirect(1)
                    .event_mask(EventMask::VISIBILITY_CHANGE | EventMask::EXPOSURE),
            )
            .map_err(error)?;
        x.conn
            .create_pixmap(32, buffer, window, width, height)
            .map_err(error)?;
        for gc in [gc, copier] {
            x.conn
                .create_gc(gc, window, &CreateGCAux::new().graphics_exposures(0))
                .map_err(error)?;
        }
        x.conn
            .shape_rectangles(
                SO::SET,
                SK::INPUT,
                ClipOrdering::UNSORTED,
                window,
                0,
                0,
                &[],
            )
            .map_err(error)?;
        Ok(Self {
            window,
            buffer,
            gc,
            copier,
            changed: Vec::new(),
            width: width.into(),
            mapped: false,
            raised: false,
            list: DisplayList::default(),
            stale: false,
            canvas: Canvas::new(width.into(), height.into()),
            previous: vec![0..0; height.into()],
            upload: Vec::new(),
            shape: Vec::new(),
        })
    }

    fn set_shape(&mut self, conn: &RustConnection) -> Result<(), PlatformError> {
        self.shape.clear();
        let stride = self.width * 4;
        for (y, inked) in self.canvas.inked().iter().enumerate() {
            if inked.is_empty() {
                continue;
            }
            let row = &self.canvas.pixels()[y * stride..(y + 1) * stride];
            let mut start = None;
            for x in inked.start..=inked.end {
                let ink = x < inked.end && row[x as usize * 4 + 3] != 0;
                match (start, ink) {
                    (None, true) => start = Some(x),
                    (Some(left), false) => {
                        self.shape.push(Rectangle {
                            x: left as i16,
                            y: y as i16,
                            width: (x - left) as u16,
                            height: 1,
                        });
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        let max = conn.maximum_request_bytes().saturating_sub(32) / 8;
        for (i, chunk) in self.shape.chunks(max.max(1)).enumerate() {
            conn.shape_rectangles(
                if i == 0 { SO::SET } else { SO::UNION },
                SK::BOUNDING,
                ClipOrdering::YX_SORTED,
                self.window,
                0,
                0,
                chunk,
            )
            .map_err(error)?;
        }
        if self.shape.is_empty() {
            conn.shape_rectangles(
                SO::SET,
                SK::BOUNDING,
                ClipOrdering::UNSORTED,
                self.window,
                0,
                0,
                &[],
            )
            .map_err(error)?;
        }
        Ok(())
    }

    fn send_damage(&mut self, conn: &RustConnection) -> Result<(), PlatformError> {
        let width = self.width;
        let max = conn.maximum_request_bytes().saturating_sub(32) / 4;
        let little = conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
        let current = self.canvas.inked();
        self.changed.clear();
        let mut y = 0;
        while y < current.len() {
            let span = union(&self.previous[y], &current[y]);
            let mut end = y + 1;
            while end < current.len() && span == union(&self.previous[end], &current[end]) {
                end += 1;
            }
            if !span.is_empty() {
                self.changed.push(Rectangle {
                    x: span.start as i16,
                    y: y as i16,
                    width: (span.end - span.start) as u16,
                    height: (end - y) as u16,
                });
                let pixels = self.canvas.pixels();
                for left in (span.start as usize..span.end as usize).step_by(max.max(1)) {
                    let right = (span.end as usize).min(left + max.max(1));
                    let row_pixels = right - left;
                    let rows = (max / row_pixels).clamp(1, u16::MAX as usize);
                    for top in (y..end).step_by(rows) {
                        let bottom = end.min(top + rows);
                        self.upload.clear();
                        self.upload.reserve((bottom - top) * row_pixels * 4);
                        for row in top..bottom {
                            let start = (row * width + left) * 4;
                            for &[r, g, b, a] in
                                pixels[start..start + row_pixels * 4].as_chunks::<4>().0
                            {
                                self.upload.extend_from_slice(&if little {
                                    [b, g, r, a]
                                } else {
                                    [a, r, g, b]
                                });
                            }
                        }
                        conn.put_image(
                            ImageFormat::Z_PIXMAP,
                            self.buffer,
                            self.gc,
                            row_pixels as u16,
                            (bottom - top) as u16,
                            left as i16,
                            top as i16,
                            0,
                            32,
                            &self.upload,
                        )
                        .map_err(error)?;
                    }
                }
            }
            y = end;
        }
        if let (Some(first), Some(last)) = (self.changed.first(), self.changed.last()) {
            let top = first.y;
            conn.set_clip_rectangles(ClipOrdering::YX_BANDED, self.copier, 0, 0, &self.changed)
                .map_err(error)?;
            conn.copy_area(
                self.buffer,
                self.window,
                self.copier,
                0,
                top,
                0,
                top,
                width as u16,
                (last.y - top) as u16 + last.height,
            )
            .map_err(error)?;
        }
        self.previous.clone_from_slice(current);
        Ok(())
    }
}

fn union(a: &Range<u32>, b: &Range<u32>) -> Range<u32> {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.clone(),
        (_, true) => a.clone(),
        _ => a.start.min(b.start)..a.end.max(b.end),
    }
}

pub(crate) fn query_outputs(
    conn: &RustConnection,
    root: Window,
) -> Result<Vec<(u32, OutputInfo)>, PlatformError> {
    let resources = conn
        .randr_get_screen_resources_current(root)
        .map_err(error)?
        .reply()
        .map_err(error)?;
    let mut current = Vec::new();
    let reports = resources
        .outputs
        .iter()
        .map(|&id| {
            conn.randr_get_output_info(id, resources.config_timestamp)
                .map(|report| (id, report))
                .map_err(error)
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (connector, report) in reports {
        let report = report.reply().map_err(error)?;
        if report.connection != RandrConnection::CONNECTED || report.crtc == NONE {
            continue;
        }
        let name = String::from_utf8_lossy(&report.name).into_owned();
        let crtc = conn
            .randr_get_crtc_info(report.crtc, resources.config_timestamp)
            .map_err(error)?
            .reply()
            .map_err(error)?;
        if crtc.width == 0 || crtc.height == 0 {
            continue;
        }
        let mut physical_mm = [report.mm_width as i32, report.mm_height as i32];
        if (crtc.rotation & (Rotation::ROTATE90 | Rotation::ROTATE270)) != Rotation::default() {
            physical_mm.swap(0, 1);
        }
        current.push((
            connector,
            OutputInfo {
                id: OutputId(0),
                name,
                scale: 1.0,
                physical_mm,
                logical_rect: Rect {
                    x: crtc.x.into(),
                    y: crtc.y.into(),
                    width: crtc.width.into(),
                    height: crtc.height.into(),
                },
            },
        ));
    }
    Ok(current)
}

impl X11 {
    pub(crate) fn update_outputs(
        &mut self,
        mut current: Vec<(u32, OutputInfo)>,
    ) -> Result<(), PlatformError> {
        for (connector, info) in &mut current {
            if let Some(old) = self.outputs.iter().find(|old| old.connector == *connector) {
                info.id = old.info.id;
            } else {
                info.id = OutputId(self.next_output);
                self.next_output = self
                    .next_output
                    .checked_add(1)
                    .ok_or_else(|| error("X11 output IDs exhausted"))?;
            }
        }
        let mut previous = std::mem::take(&mut self.outputs);
        for (connector, info) in current {
            let surface = previous
                .iter()
                .position(|old| {
                    old.connector == connector && old.info.logical_rect == info.logical_rect
                })
                .map(|i| previous.remove(i));
            let surface = match surface {
                Some(old) => old.surface,
                None if self.selected.includes(&info.name) => Some(Surface::new(self, &info)?),
                None => None,
            };
            self.outputs.push(Output {
                info,
                connector,
                surface,
            });
        }
        for old in previous.into_iter().filter_map(|old| old.surface) {
            self.conn.destroy_window(old.window).map_err(error)?;
            self.conn.free_pixmap(old.buffer).map_err(error)?;
            for gc in [old.gc, old.copier] {
                self.conn.free_gc(gc).map_err(error)?;
            }
        }
        Ok(())
    }

    /// Shows what was last drawn. The host calls this once per turn of its loop, because several
    /// pictures may have come since, and painting is what takes the time. It takes half of it at
    /// most: a picture waits for as long as the one before it took.
    pub fn present(&mut self) -> Result<(), PlatformError> {
        let started = Instant::now();
        if !self.pending() || self.rests_until.is_some_and(|due| started < due) {
            return Ok(());
        }
        self.paint()?;
        self.rests_until = Some(started + 2 * started.elapsed());
        Ok(())
    }

    /// Something was drawn and is not on the screen yet.
    pub(crate) fn pending(&self) -> bool {
        let mut surfaces = self.outputs.iter().filter_map(|out| out.surface.as_ref());
        surfaces.any(|surface| surface.stale)
    }

    /// Shows what was last drawn, at once.
    pub(crate) fn paint(&mut self) -> Result<(), PlatformError> {
        for surface in self
            .outputs
            .iter_mut()
            .filter_map(|out| out.surface.as_mut())
            .filter(|surface| surface.stale)
        {
            surface.canvas.draw(&surface.list, 1.0, &mut self.text);
            if !self.compositor {
                surface.set_shape(&self.conn)?;
            }
            if !surface.mapped {
                self.conn.map_window(surface.window).map_err(error)?;
                surface.previous.fill(0..0);
                self.conn
                    .configure_window(
                        surface.window,
                        &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                    )
                    .map_err(error)?;
                surface.raised = false;
                surface.mapped = true;
            }
            surface.send_damage(&self.conn)?;
            surface.stale = false;
        }
        self.conn.flush().map_err(error)
    }

    pub(crate) fn observe_visibility(&mut self, event: VisibilityNotifyEvent) {
        let Some(surface) = self
            .outputs
            .iter_mut()
            .filter_map(|out| out.surface.as_mut())
            .find(|s| s.window == event.window && s.mapped)
        else {
            return;
        };
        if event.state == Visibility::UNOBSCURED {
            // A new occlusion earns one raise. If the other client immediately takes the top
            // again, let it keep it until the stack has settled.
            surface.raised = false;
        } else if !surface.raised {
            let now = Instant::now();
            let due = self
                .last_raise
                .map_or(now, |last| (last + RERAISE).max(now));
            if due == now
                || self
                    .last_raise
                    .is_some_and(|last| now - last >= RERAISE / 2)
            {
                self.raise_after.get_or_insert(due);
            }
        }
    }

    pub(crate) fn observe_stack(&mut self, window: Window, mapped: bool) -> bool {
        let own_window = self
            .outputs
            .iter()
            .filter_map(|out| out.surface.as_ref())
            .any(|surface| surface.window == window);
        if own_window {
            return false;
        }
        let now = Instant::now();
        if mapped || self.last_raise.is_none_or(|last| now - last >= RERAISE / 2) {
            let due = self
                .last_raise
                .map_or(now, |last| (last + RERAISE).max(now));
            self.raise_after.get_or_insert(due);
        }
        true
    }

    pub(crate) fn expose(&mut self, window: Window) -> Result<(), PlatformError> {
        if !self.compositor
            && let Some(surface) = self
                .outputs
                .iter_mut()
                .filter_map(|out| out.surface.as_mut())
                .find(|surface| surface.window == window && surface.mapped)
        {
            surface.send_damage(&self.conn)?;
        }
        Ok(())
    }

    pub(crate) fn compositor_changed(&mut self, running: bool) -> Result<(), PlatformError> {
        if self.compositor == running {
            return Ok(());
        }
        self.compositor = running;
        for surface in self
            .outputs
            .iter_mut()
            .filter_map(|out| out.surface.as_mut())
        {
            if running {
                self.conn
                    .shape_mask(SO::SET, SK::BOUNDING, surface.window, 0, 0, NONE)
                    .map_err(error)?;
            } else {
                surface.set_shape(&self.conn)?;
            }
        }
        Ok(())
    }

    pub(crate) fn raise_overlays(&mut self, now: Instant) -> Result<(), PlatformError> {
        self.raise_after = None;
        self.last_raise = Some(now);
        for surface in self
            .outputs
            .iter_mut()
            .filter_map(|out| out.surface.as_mut())
            .filter(|s| s.mapped)
        {
            surface.raised = true;
            self.conn
                .configure_window(
                    surface.window,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                )
                .map_err(error)?;
        }
        Ok(())
    }
}

impl Overlay for X11 {
    fn outputs(&self) -> Vec<OutputInfo> {
        self.outputs.iter().map(|s| s.info.clone()).collect()
    }

    fn draw(&mut self, output: OutputId, list: &DisplayList) -> Result<(), PlatformError> {
        let out = self
            .outputs
            .iter_mut()
            .find(|s| s.info.id == output)
            .ok_or(PlatformError::UnknownOutput(output))?;
        let Some(surface) = &mut out.surface else {
            return Ok(());
        };
        if list.is_empty() {
            self.clear(output);
        } else if !surface.mapped || surface.list != *list {
            surface.list.0.clone_from(&list.0);
            surface.stale = true;
        }
        Ok(())
    }

    fn clear(&mut self, output: OutputId) {
        let Some(surface) = self
            .outputs
            .iter_mut()
            .find(|s| s.info.id == output)
            .and_then(|out| out.surface.as_mut())
        else {
            return;
        };
        surface.stale = false;
        if surface.mapped {
            if let Err(e) = self.conn.unmap_window(surface.window) {
                tracing::trace!(%e, "could not unmap X11 overlay");
            }
            surface.mapped = false;
            self.overlay_clear = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_clears_previous_ink_and_uploads_current_ink() {
        assert_eq!(union(&(7..12), &(20..25)), 7..25);
        assert_eq!(union(&(7..12), &(0..0)), 7..12);
        assert_eq!(union(&(0..0), &(20..25)), 20..25);
    }

    #[test]
    #[ignore = "needs an X server at 1920 by 1080"]
    fn measure_two_hands_and_four_strings() {
        use handos_platform::Prim;
        use x11rb::wrapper::ConnectionExt as _;

        let mut x = crate::connect(crate::OverlayOutputs::All).unwrap();
        assert_eq!(x.outputs[0].info.logical_rect.width, 1920);
        assert_eq!(x.outputs[0].info.logical_rect.height, 1080);
        let id = x.outputs[0].info.id;
        let mut list = DisplayList::default();
        for left in [280.0, 1420.0] {
            for finger in 0..5 {
                for joint in 0..4 {
                    let p = [left + 30.0 * finger as f32, 740.0 - 26.0 * joint as f32];
                    list.0.push(Prim::Dot {
                        at: p,
                        radius: 5.0,
                        rgba: [0.2, 0.9, 0.8, 0.75],
                    });
                    list.0.push(Prim::Line {
                        a: p,
                        b: [p[0] + 5.0, p[1] + 26.0],
                        width: 4.0,
                        rgba: [0.2, 0.9, 0.8, 0.6],
                    });
                }
            }
        }
        let first_string = list.0.len();
        for i in 0..4 {
            let y = 110.0 * i as f32;
            list.0.push(Prim::Glow {
                a: [350.0, 330.0 + y],
                b: [1495.0, 270.0 + y],
                width: 3.0,
                glow: 8.0,
                bend: [12.0, 8.0, 3.0],
                rgba: [0.3, 0.7, 1.0, 0.8],
            });
        }
        x.draw(id, &list).unwrap();
        x.conn.as_ref().sync().unwrap();
        let surface = x.outputs[0].surface.as_mut().unwrap();
        let mut draw = Duration::ZERO;
        let mut send = Duration::ZERO;
        let mut worst = Duration::ZERO;
        let count = 80;
        for i in 0..count {
            for prim in &mut list.0[first_string..] {
                if let Prim::Glow { bend, .. } = prim {
                    bend[0] = 15.0 * (i as f32 * 0.075).sin();
                }
            }
            let started = Instant::now();
            surface.canvas.draw(&list, 1.0, &mut x.text);
            let drawn = Instant::now();
            surface.send_damage(&x.conn).unwrap();
            x.conn.as_ref().sync().unwrap();
            draw += drawn - started;
            send += drawn.elapsed();
            worst = worst.max(started.elapsed());
        }
        eprintln!(
            "1920×1080 at {count} frames: draw {:?}, send {:?}, total {:?}, slowest {:?}",
            draw / count,
            send / count,
            (draw + send) / count,
            worst
        );
    }
}

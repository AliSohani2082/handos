//! Per-output virtual pointers and a lazy virtual keyboard with a sealed XKB map.

use std::{
    fs::File,
    io::{Seek, Write},
    os::fd::AsFd,
    time::{Duration, Instant},
};

use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Manager,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as Device,
};

use handos_platform::{Button, Input, OutputId, PlatformError};
use smithay_client_toolkit::dispatch2::Dispatch2;
use wayland_client::{
    Connection, QueueHandle,
    globals::{BindError, GlobalList},
    protocol::{wl_keyboard, wl_pointer, wl_seat::WlSeat},
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

use crate::{Wayland, wayland_error};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
/// The source of every scroll. wlroots and Hyprland give it to the axis that was named last, so it
/// has to follow each of them; and two axes with different sources in one frame end wlroots.
const FINGER: wl_pointer::AxisSource = wl_pointer::AxisSource::Finger;

pub(crate) struct Pointers {
    manager: ZwlrVirtualPointerManagerV1,
    start: Instant,
    /// The output the pointer last moved on; buttons and scrolling go to its device.
    last: Option<OutputId>,
    warned_no_seat: bool,
}

#[derive(Default)]
pub(crate) struct OutputPointer(Option<ZwlrVirtualPointerV1>);

impl Drop for OutputPointer {
    fn drop(&mut self) {
        if let Some(pointer) = self.0.take() {
            pointer.destroy();
        }
    }
}

impl Pointers {
    /// Version 2 is required: version 1 maps absolute motion over the whole layout instead of
    /// one output, which breaks the per-output mapping.
    pub(crate) fn bind(
        globals: &GlobalList,
        qh: &QueueHandle<Wayland>,
    ) -> Result<Self, PlatformError> {
        let manager = globals.bind(qh, 2..=2, NoEvents).map_err(|err| match err {
            BindError::UnsupportedVersion => PlatformError::Unsupported(
                "zwlr_virtual_pointer_manager_v1 version 2 (only version 1 is offered)",
            ),
            BindError::NotPresent => PlatformError::Unsupported("zwlr_virtual_pointer_manager_v1"),
        })?;
        Ok(Self {
            manager,
            start: Instant::now(),
            last: None,
            warned_no_seat: false,
        })
    }

    fn now_ms(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }
}

impl Wayland {
    /// The device for `output` (created on first use), or `None` without a seat or output.
    pub(crate) fn pointer_on(&mut self, output: OutputId) -> Option<ZwlrVirtualPointerV1> {
        let seat = self.seat_state.seats().next();
        if seat.is_none() && !self.pointers.warned_no_seat {
            self.pointers.warned_no_seat = true;
            tracing::warn!("no seat yet: pointer events are dropped");
        }
        let seat = seat?;
        let out = self.outputs.iter_mut().find(|o| o.info.id == output)?;
        let pointer = out.pointer.0.get_or_insert_with(|| {
            self.pointers.manager.create_virtual_pointer_with_output(
                Some(&seat),
                Some(&out.wl),
                &self.qh,
                NoEvents,
            )
        });
        Some(pointer.clone())
    }

    /// The device that last moved, so a click lands where the pointer is.
    fn current_pointer(&mut self) -> Option<ZwlrVirtualPointerV1> {
        let output = self
            .pointers
            .last
            .or_else(|| self.outputs.first().map(|o| o.info.id))?;
        self.pointer_on(output)
    }
}

/// Programs ask for the keyboard once there is one. On a computer without any, ours is the first,
/// and what it types before they have noticed is lost.
const NOTICED: Duration = Duration::from_millis(500);

pub(crate) struct Keyboard {
    manager: Option<Manager>,
    device: Option<(WlSeat, Device)>,
    // Keep the sealed file so a replacement seat can use the host's current layout.
    map: Option<(File, u32)>,
}

impl Keyboard {
    pub(crate) fn bind(globals: &GlobalList, qh: &QueueHandle<Wayland>) -> Self {
        Self {
            manager: globals.bind(qh, 1..=1, NoEvents).ok(),
            device: None,
            map: None,
        }
    }

    pub(crate) fn available(&self) -> bool {
        self.manager.is_some()
    }

    pub(crate) fn attach(&mut self, seat: &WlSeat, qh: &QueueHandle<Wayland>) {
        if self.device.is_none()
            && let (Some(manager), Some((file, size))) = (&self.manager, &self.map)
        {
            let device = manager.create_virtual_keyboard(seat, qh, NoEvents);
            device.keymap(wl_keyboard::KeymapFormat::XkbV1.into(), file.as_fd(), *size);
            self.device = Some((seat.clone(), device));
        }
    }

    pub(crate) fn detach(&mut self, seat: &WlSeat) {
        if self
            .device
            .as_ref()
            .is_some_and(|(current, _)| current == seat)
            && let Some((_, device)) = self.device.take()
        {
            device.destroy();
        }
    }
}

impl Input for Wayland {
    fn keymap(&mut self, map: &handos_platform::typing::Keymap) -> Result<Duration, PlatformError> {
        let xkb = map.xkb.as_str();
        if !self.keyboard.available() {
            return Err(PlatformError::Unsupported("a virtual keyboard"));
        }
        let size = u32::try_from(xkb.len())
            .ok()
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| wayland_error("keymap too large"))?;
        let mut file = File::from(
            memfd_create(
                "handos-keymap",
                MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
            )
            .map_err(wayland_error)?,
        );
        file.write_all(xkb.as_bytes())
            .and_then(|()| file.write_all(&[0]))
            .and_then(|()| file.rewind())
            .map_err(wayland_error)?;
        fcntl_add_seals(
            &file,
            SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL,
        )
        .map_err(wayland_error)?;
        if let Some((_, device)) = &self.keyboard.device {
            device.keymap(wl_keyboard::KeymapFormat::XkbV1.into(), file.as_fd(), size);
        }
        self.keyboard.map = Some((file, size));
        let seat = self
            .seat_state
            .seats()
            .next()
            .ok_or(PlatformError::Unsupported("a seat"))?;
        let first = self.keyboard.device.is_none()
            && !self
                .seat_state
                .info(&seat)
                .is_some_and(|info| info.has_keyboard);
        self.keyboard.attach(&seat, &self.qh);
        Ok(if first { NOTICED } else { Duration::ZERO })
    }

    fn key(&mut self, code: u32, pressed: bool) {
        if let Some((_, device)) = &self.keyboard.device {
            let state = if pressed {
                wl_keyboard::KeyState::Pressed
            } else {
                wl_keyboard::KeyState::Released
            };
            device.key(self.pointers.now_ms(), code, state.into());
        }
    }

    fn modifiers(&mut self, depressed: u32) {
        if let Some((_, device)) = &self.keyboard.device {
            device.modifiers(depressed, 0, 0, 0);
        }
    }

    fn flush(&mut self) -> Result<(), PlatformError> {
        Wayland::flush(self)
    }

    fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64) {
        let Some(rect) = self
            .outputs
            .iter()
            .find(|o| o.info.id == output)
            .map(|o| o.info.logical_rect)
        else {
            return;
        };
        let (w, h) = (rect.width.max(1) as u32, rect.height.max(1) as u32);
        let Some(pointer) = self.pointer_on(output) else {
            return;
        };
        let x = x.clamp(0.0, f64::from(w - 1)) as u32;
        let y = y.clamp(0.0, f64::from(h - 1)) as u32;
        pointer.motion_absolute(self.pointers.now_ms(), x, y, w, h);
        pointer.frame();
        self.pointers.last = Some(output);
    }

    fn button(&mut self, btn: Button, pressed: bool) {
        let Some(pointer) = self.current_pointer() else {
            return;
        };
        let code = match btn {
            Button::Left => BTN_LEFT,
            Button::Right => BTN_RIGHT,
            Button::Middle => BTN_MIDDLE,
        };
        let state = if pressed {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        pointer.button(self.pointers.now_ms(), code, state);
        pointer.frame();
    }

    fn axis(&mut self, dx: f64, dy: f64) {
        let Some(pointer) = self.current_pointer() else {
            return;
        };
        // Wayland's sign: positive scrolls right and down, which moves the content left and up.
        for (axis, value) in [
            (wl_pointer::Axis::HorizontalScroll, dx),
            (wl_pointer::Axis::VerticalScroll, dy),
        ] {
            if value != 0.0 {
                pointer.axis(self.pointers.now_ms(), axis, value);
                pointer.axis_source(FINGER);
            }
        }
        pointer.frame();
    }

    fn axis_stop(&mut self) {
        let Some(pointer) = self.current_pointer() else {
            return;
        };
        for axis in [
            wl_pointer::Axis::HorizontalScroll,
            wl_pointer::Axis::VerticalScroll,
        ] {
            pointer.axis_stop(self.pointers.now_ms(), axis);
            pointer.axis_source(FINGER);
        }
        pointer.frame();
    }
}

/// Virtual input objects have no events.
pub(crate) struct NoEvents;

no_events!(
    ZwlrVirtualPointerManagerV1,
    ZwlrVirtualPointerV1,
    Manager,
    Device
);

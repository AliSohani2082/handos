//! Prefer compositor IPC for geometry. Foreign toplevels report focus and titles only.

use std::{os::unix::fs::FileTypeExt, path::PathBuf, sync::Arc};

use crate::{Wayland, hyprland, sway, wayland_error};
use handos_model::command::Window;
use handos_platform::PlatformError;
use smithay_client_toolkit::dispatch2::Dispatch2;
use wayland_client::{
    Connection, QueueHandle, backend::ObjectData, globals::GlobalList, protocol::wl_seat::WlSeat,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{Event, State, ZwlrForeignToplevelHandleV1 as Handle},
    zwlr_foreign_toplevel_manager_v1::{
        Event as ManagerEvent, ZwlrForeignToplevelManagerV1 as Manager,
    },
};

pub(crate) enum Windows {
    Hyprland(PathBuf),
    Sway(PathBuf),
    Foreign(Vec<(Handle, Window)>),
    Missing,
}

struct Foreign;

impl Windows {
    pub(crate) fn bind(globals: &GlobalList, qh: &QueueHandle<Wayland>) -> Self {
        let socket = |path: &PathBuf| path.metadata().is_ok_and(|m| m.file_type().is_socket());
        if let Some(path) = hyprland::socket_path().filter(socket) {
            Self::Hyprland(path)
        } else if let Some(path) = std::env::var_os("SWAYSOCK")
            .map(PathBuf::from)
            .filter(socket)
        {
            Self::Sway(path)
        } else if globals.bind::<Manager, _, _>(qh, 1..=3, Foreign).is_ok() {
            Self::Foreign(Vec::new())
        } else {
            Self::Missing
        }
    }
    pub(crate) fn geometry(&self) -> bool {
        matches!(self, Self::Hyprland(_) | Self::Sway(_))
    }
    pub(crate) fn can_focus(&self, seat: bool) -> bool {
        self.geometry() || seat && matches!(self, Self::Foreign(_))
    }
    pub(crate) fn list(&self) -> Result<Vec<Window>, PlatformError> {
        match self {
            Self::Hyprland(path) => hyprland::windows(path),
            Self::Sway(path) => sway::windows(path),
            Self::Foreign(list) => {
                let mut windows: Vec<_> = list.iter().map(|(_, w)| w.clone()).collect();
                windows.sort_by_key(|w| !w.focused);
                Ok(windows)
            }
            Self::Missing => Err(PlatformError::Unsupported("window queries")),
        }
    }
    pub(crate) fn focus(&self, id: &str, seat: Option<WlSeat>) -> Result<(), PlatformError> {
        match self {
            Self::Hyprland(path) => hyprland::focus(path, id),
            Self::Sway(path) => sway::focus(path, id),
            Self::Foreign(list) => {
                let seat = seat.ok_or(PlatformError::Unsupported("a seat"))?;
                let (handle, _) = list
                    .iter()
                    .find(|(_, w)| w.id == id)
                    .ok_or_else(|| wayland_error("unknown window"))?;
                handle.activate(&seat);
                Ok(())
            }
            Self::Missing => Err(PlatformError::Unsupported("window focus")),
        }
    }
}

impl Dispatch2<Manager, Wayland> for Foreign {
    fn event_created_child(_: u16, qh: &QueueHandle<Wayland>) -> Arc<dyn ObjectData> {
        qh.make_data::<Handle, _>(Foreign)
    }
    fn event(
        &self,
        state: &mut Wayland,
        _: &Manager,
        event: ManagerEvent,
        _: &Connection,
        _: &QueueHandle<Wayland>,
    ) {
        match event {
            ManagerEvent::Toplevel { toplevel } => {
                if let Windows::Foreign(list) = &mut state.windows {
                    // Protocol ids can be reused after a window closes.
                    state.next_window = state.next_window.wrapping_add(1);
                    list.push((
                        toplevel,
                        Window {
                            id: state.next_window.to_string(),
                            ..Window::default()
                        },
                    ));
                }
            }
            ManagerEvent::Finished => state.windows = Windows::Missing,
            _ => (),
        }
    }
}

impl Dispatch2<Handle, Wayland> for Foreign {
    fn event(
        &self,
        state: &mut Wayland,
        handle: &Handle,
        event: Event,
        _: &Connection,
        _: &QueueHandle<Wayland>,
    ) {
        let Windows::Foreign(list) = &mut state.windows else {
            return;
        };
        let Some((_, w)) = list.iter_mut().find(|(h, _)| h == handle) else {
            return;
        };
        match event {
            Event::Title { title } => w.title = title,
            Event::AppId { app_id } => w.app = app_id,
            Event::State { state } => {
                w.focused = state
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|b| u32::from_ne_bytes(*b) == State::Activated as u32)
            }
            Event::OutputEnter { output } => {
                if let Some(out) = state.outputs.iter().find(|o| o.wl == output) {
                    w.output.clone_from(&out.info.name);
                }
            }
            Event::OutputLeave { output } => {
                if state
                    .outputs
                    .iter()
                    .any(|o| o.wl == output && o.info.name == w.output)
                {
                    w.output.clear();
                }
            }
            Event::Closed => {
                list.retain(|(h, _)| h != handle);
                handle.destroy();
            }
            _ => (),
        }
    }
}

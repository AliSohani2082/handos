//! Regular clipboard selection. Prefer ext-data-control and use wlr version 1 as a fallback.

mod transfer;

use std::{
    fs::File,
    os::fd::{AsFd, OwnedFd},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use handos_model::command::Clip;
use handos_platform::{PlatformError, SystemReply};
use smithay_client_toolkit::dispatch2::Dispatch2;
use wayland_client::{
    Connection, Proxy, QueueHandle, backend::ObjectData, globals::GlobalList,
    protocol::wl_seat::WlSeat,
};

use crate::{ReplySender, Wayland, input::NoEvents, wayland_error};

const UNSUPPORTED: PlatformError = PlatformError::Unsupported("the clipboard");

pub(crate) enum Clipboard {
    Ext(ext::Control),
    Wlr(wlr::Control),
    Missing,
}

impl Clipboard {
    pub(crate) fn bind(globals: &GlobalList, qh: &QueueHandle<Wayland>) -> Self {
        if let Ok(manager) = globals.bind(qh, 1..=1, NoEvents) {
            Self::Ext(ext::Control::new(manager))
        } else if let Ok(manager) = globals.bind(qh, 1..=1, NoEvents) {
            Self::Wlr(wlr::Control::new(manager))
        } else {
            Self::Missing
        }
    }

    pub(crate) fn attach(&mut self, seat: &WlSeat, qh: &QueueHandle<Wayland>) {
        match self {
            Self::Ext(c) => c.attach(seat, qh),
            Self::Wlr(c) => c.attach(seat, qh),
            Self::Missing => (),
        }
    }

    pub(crate) fn detach(&mut self, seat: &WlSeat) {
        match self {
            Self::Ext(c) => c.detach(seat),
            Self::Wlr(c) => c.detach(seat),
            Self::Missing => (),
        }
    }

    pub(crate) fn available(&self) -> bool {
        match self {
            Self::Ext(c) => c.device.is_some(),
            Self::Wlr(c) => c.device.is_some(),
            Self::Missing => false,
        }
    }

    pub(crate) fn set(
        &mut self,
        clip: Option<Clip>,
        qh: &QueueHandle<Wayland>,
    ) -> Result<(), PlatformError> {
        match self {
            Self::Ext(c) => c.set(clip, qh),
            Self::Wlr(c) => c.set(clip, qh),
            Self::Missing => Err(UNSUPPORTED),
        }
    }

    pub(crate) fn get(&self, token: u64, replies: ReplySender) -> Result<(), PlatformError> {
        if !self.available() {
            return Err(UNSUPPORTED);
        }
        let own = match self {
            Self::Ext(c) => c.own(),
            Self::Wlr(c) => c.own(),
            Self::Missing => None,
        };
        if own.is_some() {
            replies.send(token, Ok(SystemReply::Clipboard(own)));
            return Ok(());
        }
        let Some((reader, mime)) = (match self {
            Self::Ext(c) => c.receive()?,
            Self::Wlr(c) => c.receive()?,
            Self::Missing => None,
        }) else {
            replies.send(token, Ok(SystemReply::Clipboard(None)));
            return Ok(());
        };
        thread::Builder::new()
            .spawn(move || {
                replies.send(token, transfer::receive(reader, mime));
            })
            .map_err(wayland_error)?;
        Ok(())
    }
}

// An offer precedes its selection event. Keep only the best supported MIME type until we
// learn which selection it belongs to. Primary offers are destroyed without requesting data.
struct Rank(AtomicUsize);
struct DeviceData;
struct SourceData(Arc<Clip>);

// ext and wlr have identical requests and events for the regular selection, but distinct
// generated object types. Keep their lifetime rules and dispatch in one place.
macro_rules! data_control {
    ($variant:ident) => {
        pub(crate) struct Control {
            manager: Manager,
            pub(super) device: Option<(WlSeat, Device)>,
            selection: Option<Offer>,
            // What handOs copied last, until another program copies something. The compositor
            // offers it to handOs as well, but only later.
            own: Option<(Source, Arc<Clip>)>,
        }

        impl Control {
            pub(super) fn new(manager: Manager) -> Self {
                Self {
                    manager,
                    device: None,
                    selection: None,
                    own: None,
                }
            }

            pub(super) fn attach(&mut self, seat: &WlSeat, qh: &QueueHandle<Wayland>) {
                if self.device.is_none() {
                    self.device = Some((
                        seat.clone(),
                        self.manager.get_data_device(seat, qh, DeviceData),
                    ));
                }
            }

            pub(super) fn detach(&mut self, seat: &WlSeat) {
                if self
                    .device
                    .as_ref()
                    .is_some_and(|(current, _)| current == seat)
                {
                    self.clear();
                }
            }

            fn clear(&mut self) {
                self.own = None;
                if let Some(offer) = self.selection.take() {
                    offer.destroy();
                }
                if let Some((_, device)) = self.device.take() {
                    device.destroy();
                }
            }

            pub(super) fn own(&self) -> Option<Clip> {
                self.own.as_ref().map(|(_, clip)| Clip::clone(clip))
            }

            pub(super) fn set(
                &mut self,
                clip: Option<Clip>,
                qh: &QueueHandle<Wayland>,
            ) -> Result<(), PlatformError> {
                let (_, device) = self.device.as_ref().ok_or(UNSUPPORTED)?;
                self.own = clip.map(|clip| {
                    let types = match clip {
                        Clip::Text(_) => transfer::TEXT,
                        Clip::Image(_) => &[transfer::PNG],
                    };
                    let clip = Arc::new(clip);
                    let source = self
                        .manager
                        .create_data_source(qh, SourceData(clip.clone()));
                    for &mime in types {
                        source.offer(mime.into());
                    }
                    (source, clip)
                });
                device.set_selection(self.own.as_ref().map(|(source, _)| source));
                if let Some(replaced) = self.selection.take() {
                    replaced.destroy();
                }
                Ok(())
            }

            pub(super) fn receive(&self) -> Result<Option<(File, &'static str)>, PlatformError> {
                let Some(offer) = &self.selection else {
                    return Ok(None);
                };
                let Some(mime) = offer
                    .data::<Rank>()
                    .and_then(|r| transfer::types().nth(r.0.load(Ordering::Relaxed)))
                else {
                    return Ok(None);
                };
                let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
                    .map_err(wayland_error)?;
                offer.receive(mime.into(), writer.as_fd());
                Ok(Some((reader.into(), mime)))
            }
        }

        impl Dispatch2<Manager, Wayland> for NoEvents {
            fn event(
                &self,
                _: &mut Wayland,
                _: &Manager,
                _: <Manager as Proxy>::Event,
                _: &Connection,
                _: &QueueHandle<Wayland>,
            ) {
            }
        }

        impl Dispatch2<Device, Wayland> for DeviceData {
            fn event_created_child(_: u16, qh: &QueueHandle<Wayland>) -> Arc<dyn ObjectData> {
                qh.make_data::<Offer, _>(Rank(AtomicUsize::new(usize::MAX)))
            }

            fn event(
                &self,
                state: &mut Wayland,
                device: &Device,
                event: DeviceEvent,
                _: &Connection,
                _: &QueueHandle<Wayland>,
            ) {
                let Clipboard::$variant(c) = &mut state.clipboard else {
                    return;
                };
                let active = c.device.as_ref().is_some_and(|(_, d)| d == device);
                match event {
                    DeviceEvent::Selection { id } if active => {
                        if let Some(previous) = std::mem::replace(&mut c.selection, id) {
                            previous.destroy();
                        }
                    }
                    DeviceEvent::PrimarySelection { id: Some(offer) }
                    | DeviceEvent::Selection { id: Some(offer) } => offer.destroy(),
                    DeviceEvent::Finished if active => c.clear(),
                    _ => (),
                }
            }
        }

        impl Dispatch2<Offer, Wayland> for Rank {
            fn event(
                &self,
                _: &mut Wayland,
                _: &Offer,
                event: OfferEvent,
                _: &Connection,
                _: &QueueHandle<Wayland>,
            ) {
                if let OfferEvent::Offer { mime_type } = event
                    && let Some(rank) = transfer::types().position(|t| t == mime_type)
                {
                    self.0.fetch_min(rank, Ordering::Relaxed);
                }
            }
        }

        impl Dispatch2<Source, Wayland> for SourceData {
            fn event(
                &self,
                state: &mut Wayland,
                source: &Source,
                event: SourceEvent,
                _: &Connection,
                _: &QueueHandle<Wayland>,
            ) {
                match event {
                    SourceEvent::Send { mime_type, fd } => self.serve(fd, mime_type),
                    SourceEvent::Cancelled => {
                        if let Clipboard::$variant(c) = &mut state.clipboard {
                            c.own.take_if(|(own, _)| own == source);
                        }
                        source.destroy();
                    }
                    _ => (),
                }
            }
        }
    };
}

impl SourceData {
    fn serve(&self, fd: OwnedFd, mime: String) {
        let clip = self.0.clone();
        let _ = thread::Builder::new().spawn(move || {
            let _ = transfer::send(fd.into(), &clip, &mime);
        });
    }
}

mod ext {
    use super::*;
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1::{Event as DeviceEvent, ExtDataControlDeviceV1 as Device},
        ext_data_control_manager_v1::ExtDataControlManagerV1 as Manager,
        ext_data_control_offer_v1::{Event as OfferEvent, ExtDataControlOfferV1 as Offer},
        ext_data_control_source_v1::{Event as SourceEvent, ExtDataControlSourceV1 as Source},
    };
    data_control!(Ext);
}
mod wlr {
    use super::*;
    use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1::{Event as DeviceEvent, ZwlrDataControlDeviceV1 as Device},
        zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 as Manager,
        zwlr_data_control_offer_v1::{Event as OfferEvent, ZwlrDataControlOfferV1 as Offer},
        zwlr_data_control_source_v1::{Event as SourceEvent, ZwlrDataControlSourceV1 as Source},
    };
    data_control!(Wlr);
}

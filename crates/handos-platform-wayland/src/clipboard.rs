//! Regular clipboard selection. Prefer ext-data-control and use wlr version 1 as a fallback.

mod transfer;

use std::{
    fs::File,
    os::fd::{AsFd, OwnedFd},
    sync::{Arc, Mutex, OnceLock, PoisonError},
    thread,
};

use handos_model::command::Clip;
use handos_platform::{PlatformError, SystemReply, clipboard::wanted};
use smithay_client_toolkit::dispatch2::Dispatch2;
use wayland_client::{
    Connection, Proxy, QueueHandle, backend::ObjectData, globals::GlobalList,
    protocol::wl_seat::WlSeat,
};

use crate::{ReplySender, Wayland, input::NoEvents, wayland_error};

const UNSUPPORTED: PlatformError = PlatformError::Unsupported("the clipboard");
/// A client that offers more than this many formats is not worth listening to.
const MOST: usize = 256;

/// The name of a format and its data.
pub(crate) type Format = (String, Vec<u8>);

/// What handOs offers to other programs.
pub(crate) enum Content {
    Own(Clip),
    /// What was on the clipboard before a paste, just as another program had offered it.
    Kept(Vec<Format>),
}

impl Content {
    fn types(&self) -> Vec<&str> {
        match self {
            Self::Own(Clip::Text(_)) => transfer::TEXT.to_vec(),
            Self::Own(Clip::Image(_)) => vec![transfer::PNG],
            Self::Kept(formats) => formats.iter().map(|(name, _)| name.as_str()).collect(),
        }
    }

    fn read(&self) -> Result<SystemReply, PlatformError> {
        match self {
            Self::Own(clip) => Ok(SystemReply::Clipboard(Some(clip.clone()))),
            Self::Kept(formats) => transfer::types()
                .find_map(|mime| formats.iter().find(|(name, _)| name == mime))
                .map_or(Ok(SystemReply::Clipboard(None)), |(name, bytes)| {
                    transfer::decode(bytes, name)
                }),
        }
    }
}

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
        content: Option<Content>,
        qh: &QueueHandle<Wayland>,
    ) -> Result<(), PlatformError> {
        let content = content.map(Arc::new);
        match self {
            Self::Ext(c) => c.set(content, qh),
            Self::Wlr(c) => c.set(content, qh),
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
        if let Some(own) = own {
            return work(move || replies.send(token, own.read()));
        }
        let Some((reader, mime)) = (match self {
            Self::Ext(c) => c.receive()?,
            Self::Wlr(c) => c.receive()?,
            Self::Missing => None,
        }) else {
            replies.send(token, Ok(SystemReply::Clipboard(None)));
            return Ok(());
        };
        work(move || replies.send(token, transfer::receive(reader, mime)))
    }

    /// Reads everything that is on the clipboard, for [`Self::restore`].
    pub(crate) fn keep(&mut self, token: u64, replies: ReplySender) -> Result<(), PlatformError> {
        if !self.available() {
            return Err(UNSUPPORTED);
        }
        let (unread, kept) = match self {
            Self::Ext(c) => c.keep()?,
            Self::Wlr(c) => c.keep()?,
            Self::Missing => return Err(UNSUPPORTED),
        };
        if unread.is_empty() {
            replies.send(token, Ok(SystemReply::Kept));
            return Ok(());
        }
        work(move || {
            let formats = transfer::keep(unread);
            let reply = if formats.is_empty() {
                Err(wayland_error("the clipboard could not be read"))
            } else {
                let _ = kept.set(Arc::new(Content::Kept(formats)));
                Ok(SystemReply::Kept)
            };
            replies.send(token, reply);
        })
    }

    pub(crate) fn restore(&mut self, qh: &QueueHandle<Wayland>) -> Result<(), PlatformError> {
        match self {
            Self::Ext(c) => c.restore(qh),
            Self::Wlr(c) => c.restore(qh),
            Self::Missing => Err(UNSUPPORTED),
        }
    }

    #[cfg(test)]
    pub(crate) fn kept(&self) -> Vec<Format> {
        let kept = match self {
            Self::Ext(c) => &c.kept,
            Self::Wlr(c) => &c.kept,
            Self::Missing => &None,
        };
        match kept.as_ref().and_then(|slot| slot.get()).map(|c| &**c) {
            Some(Content::Kept(formats)) => formats.clone(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn fetches(&self) -> Option<u64> {
        match self {
            Self::Ext(c) => c.fetches(),
            Self::Wlr(c) => c.fetches(),
            Self::Missing => None,
        }
    }
}

fn work(job: impl FnOnce() + Send + 'static) -> Result<(), PlatformError> {
    let worker = thread::Builder::new().spawn(job);
    worker.map(|_| ()).map_err(wayland_error)
}

// An offer precedes its selection event. Remember its MIME types until we learn which
// selection it belongs to. Primary offers are destroyed without requesting data.
#[derive(Default)]
struct Types(Mutex<Vec<String>>);
struct DeviceData;
struct SourceData(Arc<Content>);

/// The name of a format and where its data comes from.
type Unread = (String, File);
/// Set by a worker as soon as it has read everything.
type Slot = Arc<OnceLock<Arc<Content>>>;

impl Types {
    fn all(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn add(&self, mime: String) {
        let mut types = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if types.len() < MOST {
            types.push(mime);
        }
    }
}

fn pipe() -> Result<(File, OwnedFd), PlatformError> {
    let (reader, writer) =
        rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).map_err(wayland_error)?;
    Ok((reader.into(), writer))
}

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
            own: Option<(Source, Arc<Content>)>,
            // What was on the clipboard before.
            pub(super) kept: Option<Slot>,
            fetches: u64,
        }

        impl Control {
            pub(super) fn new(manager: Manager) -> Self {
                Self {
                    manager,
                    device: None,
                    selection: None,
                    own: None,
                    kept: None,
                    fetches: 0,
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

            pub(super) fn own(&self) -> Option<Arc<Content>> {
                self.own.as_ref().map(|(_, content)| content.clone())
            }

            pub(super) fn fetches(&self) -> Option<u64> {
                self.own.as_ref().map(|_| self.fetches)
            }

            pub(super) fn set(
                &mut self,
                content: Option<Arc<Content>>,
                qh: &QueueHandle<Wayland>,
            ) -> Result<(), PlatformError> {
                let (_, device) = self.device.as_ref().ok_or(UNSUPPORTED)?;
                self.own = content.map(|content| {
                    let source = self
                        .manager
                        .create_data_source(qh, SourceData(content.clone()));
                    for mime in content.types() {
                        source.offer(mime.into());
                    }
                    (source, content)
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
                let types = offer.data::<Types>().map(Types::all).unwrap_or_default();
                let Some(mime) = transfer::types().find(|&mime| types.iter().any(|t| t == mime))
                else {
                    return Ok(None);
                };
                let (reader, writer) = pipe()?;
                offer.receive(mime.into(), writer.as_fd());
                Ok(Some((reader, mime)))
            }

            // The formats that still have to be read, and where to put them.
            pub(super) fn keep(&mut self) -> Result<(Vec<Unread>, Slot), PlatformError> {
                let slot = Slot::default();
                self.kept = Some(slot.clone());
                let mut unread = Vec::new();
                if let Some((_, own)) = &self.own {
                    let _ = slot.set(own.clone());
                } else if let Some(offer) = &self.selection {
                    let types = offer.data::<Types>().map(Types::all).unwrap_or_default();
                    for mime in wanted(types.iter().map(String::as_str)) {
                        let (reader, writer) = pipe()?;
                        offer.receive(mime.into(), writer.as_fd());
                        unread.push((mime.to_owned(), reader));
                    }
                } else {
                    let _ = slot.set(Arc::new(Content::Kept(Vec::new())));
                }
                Ok((unread, slot))
            }

            pub(super) fn restore(
                &mut self,
                qh: &QueueHandle<Wayland>,
            ) -> Result<(), PlatformError> {
                let kept = self.kept.take().and_then(|slot| slot.get().cloned());
                match kept {
                    Some(kept) if self.own.is_some() => {
                        self.set(Some(kept).filter(|kept| !kept.types().is_empty()), qh)
                    }
                    _ => Ok(()),
                }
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
                qh.make_data::<Offer, _>(Types::default())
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

        impl Dispatch2<Offer, Wayland> for Types {
            fn event(
                &self,
                _: &mut Wayland,
                _: &Offer,
                event: OfferEvent,
                _: &Connection,
                _: &QueueHandle<Wayland>,
            ) {
                if let OfferEvent::Offer { mime_type } = event {
                    self.add(mime_type);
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
                let Clipboard::$variant(c) = &mut state.clipboard else {
                    return;
                };
                match event {
                    SourceEvent::Send { mime_type, fd } => {
                        c.fetches += 1;
                        self.serve(fd, mime_type);
                    }
                    SourceEvent::Cancelled => {
                        if c.own.take_if(|(own, _)| own == source).is_some() {
                            c.kept = None;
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
        let content = self.0.clone();
        let _ = work(move || {
            let _ = transfer::send(fd.into(), &content, &mime);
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

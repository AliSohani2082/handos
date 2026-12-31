//! ICCCM selection ownership and INCR transfers on a separate X connection.

use std::{
    collections::HashMap,
    io::Cursor,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use handos_model::{command::Clip, item::ImageData};
use handos_platform::{PlatformError, SystemReply};
use image::{ImageDecoder, ImageEncoder, ImageFormat, ImageReader, codecs::png::PngEncoder};
use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux,
            EventMask, PropMode, Property, SelectionNotifyEvent, SelectionRequestEvent, Window,
            WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use crate::{Atoms, Replies, error};

const LIMIT: usize = 64 * 1024 * 1024;
const CHUNK: usize = 128 * 1024;
const TIMEOUT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(5);

enum Request {
    Get(u64),
    Set(Option<Clip>),
}

pub(crate) struct Clipboard(mpsc::Sender<Request>);

impl Clipboard {
    pub(crate) fn start(replies: Replies) -> Result<Self, PlatformError> {
        let (conn, screen) = x11rb::connect(None).map_err(error)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn).map_err(error)?.reply().map_err(error)?;
        let owner = mailbox(&conn, root)?;
        let (send, receive) = mpsc::channel();
        let mut state = Selection {
            conn,
            root,
            owner,
            atoms,
            offered: None,
            reads: HashMap::new(),
            writes: HashMap::new(),
            replies,
        };
        std::thread::Builder::new()
            .name("handos-x11-clipboard".into())
            .spawn(move || {
                state.run(&receive);
            })
            .map_err(error)?;
        Ok(Self(send))
    }

    pub(crate) fn get(&self, token: u64) -> Result<(), PlatformError> {
        self.0.send(Request::Get(token)).map_err(error)
    }

    pub(crate) fn set(&self, clip: Option<Clip>) -> Result<(), PlatformError> {
        match &clip {
            Some(Clip::Text(text)) if text.len() > LIMIT => {
                return Err(error("clipboard exceeds 64 MiB"));
            }
            Some(Clip::Image(image)) if !valid_image(image) => {
                return Err(error("invalid clipboard pixels"));
            }
            _ => {}
        }
        self.0.send(Request::Set(clip)).map_err(error)
    }
}

fn valid_image(image: &ImageData) -> bool {
    let count = u64::from(image.width) * u64::from(image.height);
    count > 0 && count <= ImageData::MAX_PIXELS && count * 4 == image.rgba.len() as u64
}

fn mailbox(conn: &RustConnection, root: Window) -> Result<Window, PlatformError> {
    let window = conn.generate_id().map_err(error)?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .override_redirect(1)
            .event_mask(EventMask::PROPERTY_CHANGE),
    )
    .map_err(error)?
    .check()
    .map_err(error)?;
    Ok(window)
}

enum Offer {
    Text(Arc<[u8]>, Arc<[u8]>),
    Image {
        image: Arc<ImageData>,
        png: Option<Arc<[u8]>>,
    },
}

impl From<Clip> for Offer {
    fn from(clip: Clip) -> Self {
        match clip {
            Clip::Text(text) => {
                let latin1 = text
                    .chars()
                    .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
                    .collect::<Vec<_>>();
                Self::Text(Arc::from(text.into_bytes()), Arc::from(latin1))
            }
            Clip::Image(image) => Self::Image { image, png: None },
        }
    }
}

impl Offer {
    fn targets(&self, atoms: &Atoms) -> Vec<Atom> {
        let mut list = vec![atoms.TARGETS];
        match self {
            Self::Text(..) => list.extend([
                atoms.UTF8_STRING,
                atoms.TEXT_UTF8,
                atoms.TEXT_PLAIN,
                AtomEnum::STRING.into(),
            ]),
            Self::Image { .. } => list.push(atoms.PNG),
        }
        list
    }

    fn data(&mut self, target: Atom, a: &Atoms) -> Result<Option<Arc<[u8]>>, PlatformError> {
        match self {
            Self::Text(_, latin1) if target == u32::from(AtomEnum::STRING) => {
                Ok(Some(Arc::clone(latin1)))
            }
            Self::Text(utf8, _) if [a.UTF8_STRING, a.TEXT_UTF8, a.TEXT_PLAIN].contains(&target) => {
                Ok(Some(Arc::clone(utf8)))
            }
            Self::Image { image, png } if target == a.PNG => {
                // Claim CLIPBOARD immediately and encode once, only when someone needs PNG.
                if png.is_none() {
                    let mut bytes = Vec::new();
                    PngEncoder::new_with_quality(
                        &mut bytes,
                        image::codecs::png::CompressionType::Fast,
                        image::codecs::png::FilterType::NoFilter,
                    )
                    .write_image(
                        &image.rgba,
                        image.width,
                        image.height,
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(error)?;
                    if bytes.len() > LIMIT {
                        return Err(error("clipboard PNG exceeds 64 MiB"));
                    }
                    *png = Some(Arc::from(bytes));
                }
                Ok(png.clone())
            }
            _ => Ok(None),
        }
    }
}

struct Read {
    token: u64,
    deadline: Instant,
    target: Atom,
    incremental: bool,
    bytes: Vec<u8>,
}

struct Write {
    deadline: Instant,
    target: Atom,
    data: Arc<[u8]>,
    offset: usize,
}

struct Selection {
    conn: RustConnection,
    root: Window,
    owner: Window,
    atoms: Atoms,
    offered: Option<Offer>,
    reads: HashMap<Window, Read>,
    writes: HashMap<(Window, Atom), Write>,
    replies: Replies,
}

impl Selection {
    fn run(&mut self, requests: &mpsc::Receiver<Request>) {
        'connected: loop {
            loop {
                match self.conn.poll_for_event() {
                    Ok(Some(event)) => {
                        if let Err(e) = self.event(event) {
                            tracing::trace!(%e, "X11 clipboard event failed");
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break 'connected,
                }
            }
            let now = Instant::now();
            let expired: Vec<_> = self
                .reads
                .iter()
                .filter(|(_, read)| now >= read.deadline)
                .map(|(&window, _)| window)
                .collect();
            for window in expired {
                self.finish(
                    window,
                    Err(error("clipboard owner did not go on within 1 s")),
                );
            }
            let expired: Vec<_> = self
                .writes
                .iter()
                .filter(|(_, write)| now >= write.deadline)
                .map(|(&key, _)| key)
                .collect();
            for key in expired {
                self.stop_write(key);
            }
            if self.conn.flush().is_err() {
                break;
            }
            match requests.recv_timeout(POLL) {
                Ok(Request::Get(token)) => {
                    if let Err(e) = self.begin(token) {
                        self.replies.send(token, Err(e));
                    }
                }
                Ok(Request::Set(clip)) => {
                    if let Err(e) = self.set(clip) {
                        tracing::trace!(%e, "X11 clipboard ownership failed");
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        for (_, pending) in self.reads.drain() {
            self.replies
                .send(pending.token, Err(error("X11 clipboard connection closed")));
        }
    }

    fn set(&mut self, clip: Option<Clip>) -> Result<(), PlatformError> {
        let offer = clip.map(Offer::from);
        if offer.is_some() {
            self.conn
                .set_selection_owner(self.owner, self.atoms.CLIPBOARD, CURRENT_TIME)
                .map_err(error)?
                .check()
                .map_err(error)?;
        } else if self
            .conn
            .get_selection_owner(self.atoms.CLIPBOARD)
            .map_err(error)?
            .reply()
            .map_err(error)?
            .owner
            != NONE
        {
            self.conn
                .set_selection_owner(NONE, self.atoms.CLIPBOARD, CURRENT_TIME)
                .map_err(error)?
                .check()
                .map_err(error)?;
        }
        self.offered = offer;
        Ok(())
    }

    fn begin(&mut self, token: u64) -> Result<(), PlatformError> {
        let owner = self
            .conn
            .get_selection_owner(self.atoms.CLIPBOARD)
            .map_err(error)?
            .reply()
            .map_err(error)?
            .owner;
        if owner == NONE {
            self.replies.send(token, Ok(SystemReply::Clipboard(None)));
            return Ok(());
        }
        let window = mailbox(&self.conn, self.root)?;
        self.reads.insert(
            window,
            Read {
                token,
                deadline: Instant::now() + TIMEOUT,
                target: self.atoms.TARGETS,
                incremental: false,
                bytes: Vec::new(),
            },
        );
        if let Err(e) = self.convert(window, self.atoms.TARGETS) {
            self.finish(window, Err(e));
        }
        Ok(())
    }

    fn convert(&mut self, window: Window, target: Atom) -> Result<(), PlatformError> {
        self.conn
            .convert_selection(
                window,
                self.atoms.CLIPBOARD,
                target,
                self.atoms.HANDOS_SELECTION,
                CURRENT_TIME,
            )
            .map_err(error)?;
        if let Some(read) = self.reads.get_mut(&window) {
            read.target = target;
            read.incremental = false;
            read.deadline = Instant::now() + TIMEOUT;
        }
        Ok(())
    }

    fn finish(&mut self, window: Window, reply: Result<SystemReply, PlatformError>) {
        if let Some(read) = self.reads.remove(&window) {
            let _ = self.conn.destroy_window(window);
            self.replies.send(read.token, reply);
        }
    }

    fn event(&mut self, event: Event) -> Result<(), PlatformError> {
        match event {
            Event::SelectionClear(event) if event.selection == self.atoms.CLIPBOARD => {
                // A new Set might already have reacquired ownership after this event was queued.
                if self
                    .conn
                    .get_selection_owner(self.atoms.CLIPBOARD)
                    .map_err(error)?
                    .reply()
                    .map_err(error)?
                    .owner
                    != self.owner
                {
                    self.offered = None;
                }
            }
            Event::SelectionRequest(event) if event.selection == self.atoms.CLIPBOARD => {
                self.offer(event)?
            }
            Event::SelectionNotify(event) if event.selection == self.atoms.CLIPBOARD => {
                if let Err(e) = self.selection(event) {
                    self.finish(event.requestor, Err(e));
                }
            }
            Event::PropertyNotify(event) if event.state == Property::DELETE => {
                if let Err(e) = self.write_chunk(event.window, event.atom) {
                    self.stop_write((event.window, event.atom));
                    return Err(e);
                }
            }
            Event::PropertyNotify(event)
                if event.atom == self.atoms.HANDOS_SELECTION
                    && self
                        .reads
                        .get(&event.window)
                        .is_some_and(|read| read.incremental) =>
            {
                if let Err(e) = self.read_property(event.window, true) {
                    self.finish(event.window, Err(e));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn offer(&mut self, req: SelectionRequestEvent) -> Result<(), PlatformError> {
        let property = if req.property == NONE {
            req.target
        } else {
            req.property
        };
        let ok = self.write_property(req.requestor, property, req.target);
        self.conn
            .send_event(
                false,
                req.requestor,
                EventMask::NO_EVENT,
                SelectionNotifyEvent {
                    response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: req.time,
                    requestor: req.requestor,
                    selection: req.selection,
                    target: req.target,
                    property: if matches!(ok, Ok(true)) {
                        property
                    } else {
                        NONE
                    },
                },
            )
            .map_err(error)?;
        ok.map(|_| ())
    }

    fn write_property(
        &mut self,
        window: Window,
        property: Atom,
        target: Atom,
    ) -> Result<bool, PlatformError> {
        let Some(offer) = &mut self.offered else {
            return Ok(false);
        };
        if target == self.atoms.TARGETS {
            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    window,
                    property,
                    AtomEnum::ATOM,
                    &offer.targets(&self.atoms),
                )
                .map_err(error)?;
        } else if let Some(data) = offer.data(target, &self.atoms)? {
            if data.len() > CHUNK {
                self.conn
                    .change_window_attributes(
                        window,
                        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
                    )
                    .map_err(error)?
                    .check()
                    .map_err(error)?;
                self.conn
                    .change_property32(
                        PropMode::REPLACE,
                        window,
                        property,
                        self.atoms.INCR,
                        &[data.len() as u32],
                    )
                    .map_err(error)?;
                self.writes.insert(
                    (window, property),
                    Write {
                        deadline: Instant::now() + TIMEOUT,
                        target,
                        data,
                        offset: 0,
                    },
                );
            } else {
                self.conn
                    .change_property8(PropMode::REPLACE, window, property, target, &data)
                    .map_err(error)?;
            }
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn write_chunk(&mut self, window: Window, property: Atom) -> Result<(), PlatformError> {
        let Some(write) = self.writes.get_mut(&(window, property)) else {
            return Ok(());
        };
        let range = chunk(write.offset, write.data.len());
        self.conn
            .change_property8(
                PropMode::REPLACE,
                window,
                property,
                write.target,
                &write.data[range.clone()],
            )
            .map_err(error)?;
        if range.is_empty() {
            self.stop_write((window, property));
        } else {
            write.offset = range.end;
            write.deadline = Instant::now() + TIMEOUT;
        }
        Ok(())
    }

    fn stop_write(&mut self, key: (Window, Atom)) {
        if self.writes.remove(&key).is_some()
            && !self.writes.keys().any(|(window, _)| *window == key.0)
            && !self.reads.contains_key(&key.0)
            && key.0 != self.owner
        {
            let _ = self.conn.change_window_attributes(
                key.0,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
            );
        }
    }

    fn selection(&mut self, event: SelectionNotifyEvent) -> Result<(), PlatformError> {
        let window = event.requestor;
        let Some(read) = self.reads.get(&window) else {
            return Ok(());
        };
        if event.target != read.target {
            return Ok(());
        }
        if event.property == NONE {
            if read.target == self.atoms.TARGETS {
                return self.convert(window, self.atoms.UTF8_STRING);
            }
            if read.target == self.atoms.UTF8_STRING {
                return self.convert(window, AtomEnum::STRING.into());
            }
            self.finish(window, Ok(SystemReply::Clipboard(None)));
            return Ok(());
        }
        if event.property != self.atoms.HANDOS_SELECTION {
            return Err(error("clipboard owner used an unexpected property"));
        }
        self.read_property(window, false)
    }

    fn read_property(&mut self, window: Window, incremental: bool) -> Result<(), PlatformError> {
        let prop = self
            .conn
            .get_property(
                true,
                window,
                self.atoms.HANDOS_SELECTION,
                AtomEnum::ANY,
                0,
                LIMIT as u32 / 4,
            )
            .map_err(error)?
            .reply()
            .map_err(error)?;
        let Some(read) = self.reads.get_mut(&window) else {
            return Ok(());
        };
        read.deadline = Instant::now() + TIMEOUT;
        if prop.bytes_after > 0 || read.bytes.len() + prop.value.len() > LIMIT {
            return Err(error("clipboard exceeds 64 MiB"));
        }
        if prop.type_ == self.atoms.INCR && !incremental {
            // xclip announces INCR without a length. Enforce the limit on each chunk even
            // when the owner sends no estimate.
            if prop.format != 32
                || prop
                    .value32()
                    .and_then(|mut items| items.next())
                    .is_some_and(|size| size as usize > LIMIT)
            {
                return Err(error("clipboard INCR size is invalid"));
            }
            read.incremental = true;
            return Ok(());
        }
        if prop.type_ == NONE && incremental {
            return Ok(());
        }
        if incremental && !prop.value.is_empty() {
            read.bytes.extend_from_slice(&prop.value);
            return Ok(());
        }
        let bytes = if incremental {
            std::mem::take(&mut read.bytes)
        } else {
            prop.value
        };
        let target = read.target;
        if target == self.atoms.TARGETS {
            let target = [
                self.atoms.UTF8_STRING,
                self.atoms.TEXT_UTF8,
                self.atoms.TEXT_PLAIN,
                self.atoms.PNG,
                AtomEnum::STRING.into(),
            ]
            .into_iter()
            .find(|target| {
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|&a| u32::from_ne_bytes(a) == *target)
            });
            if let Some(target) = target {
                return self.convert(window, target);
            }
            self.finish(window, Ok(SystemReply::Clipboard(None)));
        } else {
            let clip = decode(&self.atoms, target, bytes);
            self.finish(window, clip.map(|clip| SystemReply::Clipboard(Some(clip))));
        }
        Ok(())
    }
}

fn chunk(offset: usize, len: usize) -> std::ops::Range<usize> {
    offset..(offset + CHUNK).min(len)
}

fn decode(atoms: &Atoms, target: Atom, bytes: Vec<u8>) -> Result<Clip, PlatformError> {
    if target == atoms.PNG {
        let decoder = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png)
            .into_decoder()
            .map_err(error)?;
        let (w, h) = decoder.dimensions();
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > ImageData::MAX_PIXELS {
            return Err(error("invalid clipboard dimensions"));
        }
        let rgba = image::DynamicImage::from_decoder(decoder)
            .map_err(error)?
            .into_rgba8();
        let image = ImageData::new(w, h, rgba.into_raw())
            .ok_or_else(|| error("invalid clipboard pixels"))?;
        Ok(Clip::Image(Arc::new(image)))
    } else if target == u32::from(AtomEnum::STRING) {
        Ok(Clip::Text(bytes.into_iter().map(char::from).collect()))
    } else {
        Ok(Clip::Text(String::from_utf8(bytes).map_err(error)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_transfer_ends_with_an_empty_chunk() {
        let len = 2 * CHUNK + 12;
        assert_eq!(chunk(0, len), 0..CHUNK);
        assert_eq!(chunk(CHUNK, len), CHUNK..(2 * CHUNK));
        assert_eq!(chunk(2 * CHUNK, len), (2 * CHUNK)..len);
        assert_eq!(chunk(len, len), len..len);
    }
}

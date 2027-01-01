//! ICCCM selection ownership and INCR transfers on a separate X connection.

use std::{
    collections::{HashMap, VecDeque},
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use handos_model::{command::Clip, item::ImageData};
use handos_platform::{PlatformError, SystemReply, clipboard::wanted};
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
/// For all formats together: a paste waits for them.
const KEEP: Duration = Duration::from_millis(700);
const POLL: Duration = Duration::from_millis(5);
/// A program that offers more than this many formats is not worth listening to.
const MOST: usize = 256;

enum Request {
    Get(u64),
    Set(Option<Clip>),
    Keep(u64),
    Restore,
}

pub(crate) struct Clipboard {
    requests: mpsc::Sender<Request>,
    seen: Arc<Seen>,
}

/// What becomes of what handOs has copied.
#[derive(Default)]
struct Seen {
    fetches: AtomicU64,
    /// Another program has copied something since.
    replaced: AtomicBool,
}

impl Clipboard {
    pub(crate) fn start(replies: Replies) -> Result<Self, PlatformError> {
        let (conn, screen) = x11rb::connect(None).map_err(error)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn).map_err(error)?.reply().map_err(error)?;
        let owner = mailbox(&conn, root)?;
        let (requests, receive) = mpsc::channel();
        let seen = Arc::new(Seen::default());
        let mut state = Selection {
            conn,
            root,
            owner,
            atoms,
            offered: None,
            kept: None,
            seen: Arc::clone(&seen),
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
        Ok(Self { requests, seen })
    }

    pub(crate) fn get(&self, token: u64) -> Result<(), PlatformError> {
        self.requests.send(Request::Get(token)).map_err(error)
    }

    pub(crate) fn keep(&self, token: u64) -> Result<(), PlatformError> {
        self.requests.send(Request::Keep(token)).map_err(error)
    }

    pub(crate) fn restore(&self) -> Result<(), PlatformError> {
        self.requests.send(Request::Restore).map_err(error)
    }

    pub(crate) fn fetches(&self) -> Option<u64> {
        let replaced = self.seen.replaced.load(Ordering::Relaxed);
        (!replaced).then(|| self.seen.fetches.load(Ordering::Relaxed))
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
        self.seen.replaced.store(false, Ordering::Relaxed);
        self.requests.send(Request::Set(clip)).map_err(error)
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

#[derive(Clone)]
enum Offer {
    Text(Arc<[u8]>, Arc<[u8]>),
    Image {
        image: Arc<ImageData>,
        png: Option<Arc<[u8]>>,
    },
    /// What was on the clipboard before a paste, just as its owner had sent it.
    Kept(Arc<[(Atom, Data)]>),
}

/// The content of a property.
#[derive(Clone)]
struct Data {
    kind: Atom,
    /// Of each item: 8, 16 or 32.
    bits: u8,
    bytes: Arc<[u8]>,
}

impl Data {
    /// How many items there are in so many bytes.
    fn items(&self, bytes: usize) -> u32 {
        bytes as u32 / u32::from(self.bits / 8).max(1)
    }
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
            Self::Kept(formats) => list.extend(formats.iter().map(|(target, _)| target)),
        }
        list
    }

    fn data(&mut self, target: Atom, a: &Atoms) -> Result<Option<Data>, PlatformError> {
        let bytes = match self {
            Self::Kept(formats) => {
                let mut formats = formats.iter();
                return Ok(formats.find_map(|(t, data)| (*t == target).then(|| data.clone())));
            }
            Self::Text(_, latin1) if target == u32::from(AtomEnum::STRING) => Arc::clone(latin1),
            Self::Text(utf8, _) if [a.UTF8_STRING, a.TEXT_UTF8, a.TEXT_PLAIN].contains(&target) => {
                Arc::clone(utf8)
            }
            Self::Image { image, png } if target == a.PNG => {
                // Claim CLIPBOARD immediately and encode once, only when someone needs PNG.
                if let Some(png) = png {
                    Arc::clone(png)
                } else {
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
                    Arc::clone(png.insert(Arc::from(bytes)))
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(Data {
            kind: target,
            bits: 8,
            bytes,
        }))
    }
}

struct Read {
    token: u64,
    deadline: Instant,
    target: Atom,
    incremental: bool,
    bytes: Vec<u8>,
    keep: Option<Keep>,
}

/// Reads all formats, one after the other.
struct Keep {
    until: Instant,
    wanted: VecDeque<Atom>,
    formats: Vec<(Atom, Data)>,
}

impl Read {
    /// The owner has gone on, so it has more time.
    fn extend(&mut self) {
        let keep = self.keep.as_ref().map(|keep| keep.until);
        self.deadline = keep.unwrap_or_else(|| Instant::now() + TIMEOUT);
    }
}

struct Write {
    deadline: Instant,
    data: Data,
    offset: usize,
}

struct Selection {
    conn: RustConnection,
    root: Window,
    owner: Window,
    atoms: Atoms,
    offered: Option<Offer>,
    /// What [`Request::Restore`] puts back; `Some(None)` is an empty clipboard.
    kept: Option<Option<Offer>>,
    seen: Arc<Seen>,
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
                self.fail(window, error("clipboard owner did not go on within 1 s"));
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
                    if let Err(e) = self.begin(token, None) {
                        self.replies.send(token, Err(e));
                    }
                }
                Ok(Request::Keep(token)) => {
                    if let Err(e) = self.keep(token) {
                        self.replies.send(token, Err(e));
                    }
                }
                Ok(Request::Set(clip)) => {
                    if let Err(e) = self.set(clip.map(Offer::from)) {
                        tracing::trace!(%e, "X11 clipboard ownership failed");
                    }
                }
                Ok(Request::Restore) => {
                    if let Err(e) = self.restore() {
                        tracing::trace!(%e, "the X11 clipboard was not put back");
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

    fn owner_of(&self, selection: Atom) -> Result<Window, PlatformError> {
        let owner = self.conn.get_selection_owner(selection);
        Ok(owner.map_err(error)?.reply().map_err(error)?.owner)
    }

    fn owner(&self) -> Result<Window, PlatformError> {
        self.owner_of(self.atoms.CLIPBOARD)
    }

    /// Whether what handOs has copied is still there. The desktop's clipboard manager may have
    /// taken it over: XFCE's does that with every picture.
    fn holds(&self) -> Result<bool, PlatformError> {
        let owner = self.owner()?;
        if owner == self.owner || owner == NONE {
            return Ok(owner == self.owner);
        }
        let manager = self.owner_of(self.atoms.CLIPBOARD_MANAGER)?;
        let program = |window| window & !self.conn.setup().resource_id_mask;
        Ok(program(owner) == program(manager))
    }

    fn set(&mut self, offer: Option<Offer>) -> Result<(), PlatformError> {
        if offer.is_some() {
            self.conn
                .set_selection_owner(self.owner, self.atoms.CLIPBOARD, CURRENT_TIME)
                .map_err(error)?
                .check()
                .map_err(error)?;
        } else if self.owner()? != NONE {
            self.conn
                .set_selection_owner(NONE, self.atoms.CLIPBOARD, CURRENT_TIME)
                .map_err(error)?
                .check()
                .map_err(error)?;
        }
        self.offered = offer;
        self.seen.replaced.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// Remembers what is on the clipboard, for [`Self::restore`].
    fn keep(&mut self, token: u64) -> Result<(), PlatformError> {
        self.kept = None;
        let owner = self.owner()?;
        if owner == NONE || owner == self.owner {
            self.kept = Some(self.offered.clone().filter(|_| owner == self.owner));
            self.replies.send(token, Ok(SystemReply::Kept));
            return Ok(());
        }
        let keep = Keep {
            until: Instant::now() + KEEP,
            wanted: VecDeque::new(),
            formats: Vec::new(),
        };
        self.begin(token, Some(keep))
    }

    fn restore(&mut self) -> Result<(), PlatformError> {
        let Some(kept) = self.kept.take() else {
            return Ok(());
        };
        // Otherwise another program has copied something since.
        if self.holds()? {
            self.set(kept)?;
        }
        Ok(())
    }

    fn begin(&mut self, token: u64, keep: Option<Keep>) -> Result<(), PlatformError> {
        if self.owner()? == NONE {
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
                keep,
            },
        );
        if let Err(e) = self.convert(window, self.atoms.TARGETS) {
            self.fail(window, e);
        }
        Ok(())
    }

    /// Asks for the next format to remember, or is done.
    fn next(&mut self, window: Window) -> Result<(), PlatformError> {
        let keep = self.reads.get_mut(&window).and_then(|r| r.keep.as_mut());
        match keep.and_then(|keep| keep.wanted.pop_front()) {
            Some(target) => self.convert(window, target),
            None => {
                self.remember(window);
                Ok(())
            }
        }
    }

    /// Whatever has arrived can be put back later.
    fn remember(&mut self, window: Window) {
        let keep = self.reads.get_mut(&window).and_then(|r| r.keep.take());
        let formats = keep.map_or_else(Vec::new, |keep| keep.formats);
        let reply = if formats.is_empty() {
            Err(error("the clipboard could not be read"))
        } else {
            self.kept = Some(Some(Offer::Kept(formats.into())));
            Ok(SystemReply::Kept)
        };
        self.finish(window, reply);
    }

    /// Reading does not go on. That does not cost the formats that have arrived before.
    fn fail(&mut self, window: Window, why: PlatformError) {
        if self.reads.get(&window).is_some_and(|r| r.keep.is_some()) {
            self.remember(window);
        } else {
            self.finish(window, Err(why));
        }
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
            read.extend();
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
                if !self.holds()? {
                    self.offered = None;
                    self.kept = None;
                    self.seen.replaced.store(true, Ordering::Relaxed);
                }
            }
            Event::SelectionRequest(event) if event.selection == self.atoms.CLIPBOARD => {
                self.offer(event)?
            }
            Event::SelectionNotify(event) if event.selection == self.atoms.CLIPBOARD => {
                if let Err(e) = self.selection(event) {
                    self.fail(event.requestor, e);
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
                    self.fail(event.window, e);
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
        if matches!(ok, Ok(true)) && req.target != self.atoms.TARGETS {
            self.seen.fetches.fetch_add(1, Ordering::Relaxed);
        }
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
            if data.bytes.len() > CHUNK {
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
                        &[data.bytes.len() as u32],
                    )
                    .map_err(error)?;
                self.writes.insert(
                    (window, property),
                    Write {
                        deadline: Instant::now() + TIMEOUT,
                        data,
                        offset: 0,
                    },
                );
            } else {
                self.put(window, property, &data, 0..data.bytes.len())?;
            }
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn put(
        &self,
        window: Window,
        property: Atom,
        data: &Data,
        part: std::ops::Range<usize>,
    ) -> Result<(), PlatformError> {
        self.conn
            .change_property(
                PropMode::REPLACE,
                window,
                property,
                data.kind,
                data.bits,
                data.items(part.len()),
                &data.bytes[part],
            )
            .map_err(error)?;
        Ok(())
    }

    fn write_chunk(&mut self, window: Window, property: Atom) -> Result<(), PlatformError> {
        let Some(write) = self.writes.get(&(window, property)) else {
            return Ok(());
        };
        let range = chunk(write.offset, write.data.bytes.len());
        self.put(window, property, &write.data, range.clone())?;
        if range.is_empty() {
            self.stop_write((window, property));
        } else if let Some(write) = self.writes.get_mut(&(window, property)) {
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
        let Some(read) = self.reads.get_mut(&window) else {
            return Ok(());
        };
        if event.target != read.target {
            return Ok(());
        }
        if event.property == NONE {
            if let Some(keep) = &mut read.keep {
                if read.target == self.atoms.TARGETS {
                    keep.wanted = [self.atoms.UTF8_STRING, AtomEnum::STRING.into()].into();
                }
                return self.next(window);
            }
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
        read.extend();
        let formats = read.keep.iter().flat_map(|keep| &keep.formats);
        let before: usize = formats.map(|(_, data)| data.bytes.len()).sum();
        if prop.bytes_after > 0 || before + read.bytes.len() + prop.value.len() > LIMIT {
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
        if let Some(keep) = &mut read.keep {
            if target == self.atoms.TARGETS {
                keep.wanted = worth_keeping(&self.conn, &bytes)?;
            } else {
                let data = Data {
                    kind: prop.type_,
                    bits: prop.format,
                    bytes: bytes.into(),
                };
                keep.formats.push((target, data));
            }
            return self.next(window);
        }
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

/// The targets a paste remembers, out of the content of the property that lists them.
fn worth_keeping(conn: &RustConnection, list: &[u8]) -> Result<VecDeque<Atom>, PlatformError> {
    let targets = list.as_chunks::<4>().0.iter().take(MOST);
    let targets: Vec<Atom> = targets.map(|&a| Atom::from_ne_bytes(a)).collect();
    let names = targets.iter().map(|&atom| conn.get_atom_name(atom));
    let names: Result<Vec<_>, _> = names.collect();
    let names = names.map_err(error)?.into_iter().map(|cookie| {
        let name = cookie.reply().map(|reply| reply.name).unwrap_or_default();
        String::from_utf8_lossy(&name).into_owned()
    });
    let names: Vec<String> = names.collect();
    let atom = |name: &str| Some(targets[names.iter().position(|n| n == name)?]);
    let wanted = wanted(names.iter().map(String::as_str));
    Ok(wanted.into_iter().filter_map(atom).collect())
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

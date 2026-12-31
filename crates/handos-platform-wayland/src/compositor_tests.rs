//! Exercise the client over a private socket. Never connect to a real desktop.

use std::{
    fs::File,
    io::{Read, Write},
    os::{
        fd::AsFd,
        unix::{fs::FileExt, net::UnixStream},
    },
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use handos_model::{command::Clip, item::ImageData};
use handos_platform::{
    Button, DisplayList, Input, OutputId, Overlay, PlatformError, Rect, System, SystemReply,
    typing::{Keyboard, Step},
};
use wayland_client::Connection;
use wayland_protocols::ext::data_control::v1::server::{
    ext_data_control_device_v1 as device, ext_data_control_manager_v1 as manager,
    ext_data_control_offer_v1 as offer, ext_data_control_source_v1 as source,
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::server::{
    zwp_virtual_keyboard_manager_v1 as keyboards, zwp_virtual_keyboard_v1 as keyboard,
};
use wayland_protocols_wlr::{
    data_control::v1::server::{
        zwlr_data_control_device_v1 as wlr_device, zwlr_data_control_manager_v1 as wlr_manager,
        zwlr_data_control_offer_v1 as wlr_offer,
    },
    layer_shell::v1::server::{zwlr_layer_shell_v1 as shell, zwlr_layer_surface_v1 as layer},
    screencopy::v1::server::{
        zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as copies,
    },
    virtual_pointer::v1::server::{
        zwlr_virtual_pointer_manager_v1 as pointers, zwlr_virtual_pointer_v1 as pointer,
    },
};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
    protocol::{
        wl_buffer, wl_compositor, wl_output, wl_region, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    },
};
use xkbcommon::xkb;

use crate::{
    EventQueue, OverlayOutputs, Wayland,
    clipboard::{Content, Format},
    connect_to,
};

#[derive(Default)]
struct Record {
    input_region: bool,
    added: bool,
    overlay: bool,
    anchor: u32,
    /// The output of each.
    pointers: Vec<u32>,
    motion: Option<(u32, u32, u32, u32, u32)>,
    buttons: Vec<(u32, u32, u32)>,
    /// The axis that was named last.
    axis: usize,
    /// What the next frame brings along each axis: how far, and the source.
    axes: [Option<(f64, u32)>; 2],
    /// Axis, how far, source.
    scrolls: Vec<(usize, f64, u32)>,
    text: String,
    masks: Vec<u32>,
    keys: Vec<(u32, u32)>,
    readers: Vec<File>,
    region: Option<[i32; 4]>,
}

struct Server {
    record: Arc<Mutex<Record>>,
    keys: Option<xkb::State>,
    current: Option<source::ExtDataControlSourceV1>,
    /// Who hears about it.
    devices: Vec<device::ExtDataControlDeviceV1>,
    extra_readers: bool,
    /// The seat has one of its own.
    has_keyboard: bool,
}

enum Command {
    Stop,
    Unplug,
    Seat,
    Program(UnixStream),
}

struct Desktop {
    client: Wayland,
    queue: EventQueue<Wayland>,
    record: Arc<Mutex<Record>>,
    commands: mpsc::Sender<Command>,
    server: Option<thread::JoinHandle<()>>,
    wake: mpsc::Receiver<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    Minimal,
    Readers,
    LateSeat,
    Wlr,
}

impl Desktop {
    fn new(mode: Mode) -> Self {
        let (client, server) = UnixStream::pair().unwrap();
        let record = Arc::new(Mutex::new(Record::default()));
        let observations = record.clone();
        let (commands, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut display = Display::<Server>::new().unwrap();
            let mut handle = display.handle();
            let mut state = Server {
                record: observations,
                keys: None,
                current: None,
                devices: Vec::new(),
                extra_readers: mode == Mode::Readers,
                has_keyboard: mode != Mode::LateSeat,
            };
            handle.create_global::<Server, wl_compositor::WlCompositor, _>(5, ());
            handle.create_global::<Server, wl_shm::WlShm, _>(1, ());
            if mode != Mode::LateSeat {
                handle.create_global::<Server, wl_seat::WlSeat, _>(7, ());
            }
            handle.create_global::<Server, wl_output::WlOutput, _>(4, 1u32);
            let second = handle.create_global::<Server, wl_output::WlOutput, _>(4, 2u32);
            handle.create_global::<Server, shell::ZwlrLayerShellV1, _>(4, ());
            handle.create_global::<Server, pointers::ZwlrVirtualPointerManagerV1, _>(2, ());
            if mode != Mode::Minimal {
                handle.create_global::<Server, keyboards::ZwpVirtualKeyboardManagerV1, _>(1, ());
                handle.create_global::<Server, wlr_manager::ZwlrDataControlManagerV1, _>(2, ());
                if mode != Mode::Wlr {
                    handle.create_global::<Server, manager::ExtDataControlManagerV1, _>(1, ());
                }
                handle.create_global::<Server, copies::ZwlrScreencopyManagerV1, _>(3, ());
            }
            handle.insert_client(server, Arc::new(())).unwrap();
            loop {
                match rx.try_recv() {
                    Ok(Command::Stop) | Err(mpsc::TryRecvError::Disconnected) => break,
                    Ok(Command::Unplug) => handle.disable_global::<Server>(second.clone()),
                    Ok(Command::Seat) => {
                        handle.create_global::<Server, wl_seat::WlSeat, _>(7, ());
                    }
                    Ok(Command::Program(stream)) => {
                        handle.insert_client(stream, Arc::new(())).unwrap();
                    }
                    _ => (),
                }
                display.dispatch_clients(&mut state).unwrap();
                display.flush_clients().unwrap();
                thread::sleep(Duration::from_millis(1));
            }
        });
        Self::connect(client, record, commands, Some(server))
    }
    /// Another program on this desktop.
    fn neighbour(&self) -> Self {
        let (client, server) = UnixStream::pair().unwrap();
        self.commands.send(Command::Program(server)).unwrap();
        Self::connect(client, self.record.clone(), self.commands.clone(), None)
    }
    fn connect(
        stream: UnixStream,
        record: Arc<Mutex<Record>>,
        commands: mpsc::Sender<Command>,
        server: Option<thread::JoinHandle<()>>,
    ) -> Self {
        let (mut client, queue) = connect_to(
            Connection::from_socket(stream).unwrap(),
            OverlayOutputs::All,
        )
        .unwrap();
        let (tx, wake) = mpsc::channel();
        client.set_waker(Arc::new(move || {
            let _ = tx.send(());
        }));
        Self {
            client,
            queue,
            record,
            commands,
            server,
            wake,
        }
    }
    fn sync(&mut self) {
        self.queue.roundtrip(&mut self.client).unwrap();
    }
    fn stop(&mut self) {
        if let Some(server) = self.server.take() {
            let _ = self.commands.send(Command::Stop);
            server.join().unwrap();
        }
    }
    fn answer(&mut self, token: u64) -> Result<SystemReply, PlatformError> {
        self.sync();
        self.sync();
        self.wake.recv_timeout(Duration::from_secs(5)).unwrap();
        let replies = self.client.take_replies();
        assert_eq!(replies.len(), 1);
        let (received, answer) = replies.into_iter().next().unwrap();
        assert_eq!(received, token);
        answer
    }
    fn play(&mut self, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Keymap(map) => {
                    self.client.keymap(&map).unwrap();
                }
                Step::Key { code, pressed } => self.client.key(code, pressed),
                Step::Modifiers(mask) => self.client.modifiers(mask),
                Step::Pause(_) => (),
            }
        }
        self.sync();
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.stop();
    }
}

macro_rules! global {
    ($($ty:ty),*) => {$(
        impl GlobalDispatch<$ty,()> for Server {
            fn bind(_:&mut Server,_:&DisplayHandle,_:&Client,new:New<$ty>,_:&(),init:&mut DataInit<'_,Server>){
                init.init(new,());
            }
        }
    )*};
}
global!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    shell::ZwlrLayerShellV1,
    pointers::ZwlrVirtualPointerManagerV1,
    keyboards::ZwpVirtualKeyboardManagerV1,
    manager::ExtDataControlManagerV1,
    wlr_manager::ZwlrDataControlManagerV1,
    copies::ZwlrScreencopyManagerV1
);

impl GlobalDispatch<wl_seat::WlSeat, ()> for Server {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        new: New<wl_seat::WlSeat>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        let seat = init.init(new, ());
        if state.has_keyboard {
            seat.capabilities(wl_seat::Capability::Keyboard);
        }
    }
}

impl GlobalDispatch<wl_output::WlOutput, u32> for Server {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        new: New<wl_output::WlOutput>,
        number: &u32,
        init: &mut DataInit<'_, Self>,
    ) {
        let output = init.init(new, *number);
        output.geometry(
            (*number as i32 - 1) * 800,
            0,
            300,
            200,
            wl_output::Subpixel::Unknown,
            "test".into(),
            "panel".into(),
            wl_output::Transform::Normal,
        );
        output.name(format!("DP-{number}"));
        output.mode(wl_output::Mode::Current, 1600, 1200, 60000);
        output.scale(2);
        output.done();
    }
}

macro_rules! requests {
    ($ty:ty,$data:ty,|$s:ident,$c:ident,$o:ident,$r:ident,$d:ident,$dh:ident,$init:ident| $body:block) => {
        impl Dispatch<$ty,$data> for Server {
            fn request($s:&mut Self,$c:&Client,$o:&$ty,$r:<$ty as Resource>::Request,
                $d:&$data,$dh:&DisplayHandle,$init:&mut DataInit<'_,Self>) $body
        }
    };
}

requests!(wl_output::WlOutput, u32, |_s, _c, _o, _r, _d, _dh, _i| {});
requests!(wl_seat::WlSeat, (), |_s, _c, _o, _r, _d, _dh, _i| {});
requests!(
    wl_compositor::WlCompositor,
    (),
    |_s, _c, _o, r, _d, _dh, i| {
        match r {
            wl_compositor::Request::CreateSurface { id } => {
                i.init(id, ());
            }
            wl_compositor::Request::CreateRegion { id } => {
                i.init(id, ());
            }
            _ => (),
        }
    }
);
requests!(wl_region::WlRegion, (), |s, _c, _o, r, _d, _dh, _i| {
    if matches!(r, wl_region::Request::Add { .. }) {
        s.record.lock().unwrap().added = true;
    }
});
requests!(wl_surface::WlSurface, (), |s, _c, _o, r, _d, _dh, _i| {
    if let wl_surface::Request::SetInputRegion { region } = r {
        s.record.lock().unwrap().input_region = region.is_some();
    }
});
requests!(shell::ZwlrLayerShellV1, (), |s, _c, _o, r, _d, _dh, i| {
    if let shell::Request::GetLayerSurface { id, layer, .. } = r {
        i.init(id, ());
        s.record.lock().unwrap().overlay = layer == WEnum::Value(shell::Layer::Overlay);
    }
});
requests!(
    layer::ZwlrLayerSurfaceV1,
    (),
    |s, _c, _o, r, _d, _dh, _i| {
        if let layer::Request::SetAnchor { anchor } = r {
            s.record.lock().unwrap().anchor = anchor.into();
        }
    }
);
requests!(
    pointers::ZwlrVirtualPointerManagerV1,
    (),
    |s, _c, _o, r, _d, _dh, i| {
        if let pointers::Request::CreateVirtualPointerWithOutput { id, output, .. } = r {
            let output = *output.unwrap().data::<u32>().unwrap();
            s.record.lock().unwrap().pointers.push(output);
            i.init(id, output);
        }
    }
);
requests!(
    pointer::ZwlrVirtualPointerV1,
    u32,
    |s, _c, _o, r, d, _dh, _i| {
        let mut record = s.record.lock().unwrap();
        match r {
            pointer::Request::MotionAbsolute {
                x,
                y,
                x_extent,
                y_extent,
                ..
            } => record.motion = Some((*d, x, y, x_extent, y_extent)),
            pointer::Request::Button { button, state, .. } => {
                record.buttons.push((*d, button, state.into()))
            }
            // As in wlroots and Hyprland: a source counts for the axis that was named last.
            pointer::Request::Axis { axis, value, .. } => {
                record.axis = u32::from(axis) as usize;
                let axis = record.axis;
                record.axes[axis] = Some((value, 0));
            }
            pointer::Request::AxisStop { axis, .. } => {
                record.axis = u32::from(axis) as usize;
                let axis = record.axis;
                record.axes[axis] = Some((0.0, 0));
            }
            pointer::Request::AxisSource { axis_source } => {
                let axis = record.axis;
                if let Some((_, source)) = &mut record.axes[axis] {
                    *source = axis_source.into();
                }
            }
            pointer::Request::Frame => {
                for axis in 0..2 {
                    if let Some((by, source)) = record.axes[axis].take() {
                        record.scrolls.push((axis, by, source));
                    }
                }
            }
            _ => (),
        }
    }
);
requests!(
    keyboards::ZwpVirtualKeyboardManagerV1,
    (),
    |_s, _c, _o, r, _d, _dh, i| {
        if let keyboards::Request::CreateVirtualKeyboard { id, .. } = r {
            i.init(id, ());
        }
    }
);
requests!(
    keyboard::ZwpVirtualKeyboardV1,
    (),
    |s, _c, _o, r, _d, _dh, _i| {
        match r {
            keyboard::Request::Keymap { fd, size, format } => {
                assert_eq!(format, 1);
                let mut bytes = vec![0; size as usize];
                File::from(fd).read_exact_at(&mut bytes, 0).unwrap();
                assert_eq!(bytes.pop(), Some(0));
                let map = xkb::Keymap::new_from_string(
                    &xkb::Context::new(0),
                    String::from_utf8(bytes).unwrap(),
                    1,
                    0,
                )
                .unwrap();
                s.keys = Some(xkb::State::new(&map));
            }
            keyboard::Request::Key { key, state, .. } => {
                let mut record = s.record.lock().unwrap();
                record.keys.push((key, state));
                if state == 1 {
                    record
                        .text
                        .push_str(&s.keys.as_ref().unwrap().key_get_utf8((key + 8).into()));
                }
            }
            keyboard::Request::Modifiers { mods_depressed, .. } => {
                s.record.lock().unwrap().masks.push(mods_depressed);
                s.keys
                    .as_mut()
                    .unwrap()
                    .update_mask(mods_depressed, 0, 0, 0, 0, 0);
            }
            _ => (),
        }
    }
);

requests!(
    wlr_manager::ZwlrDataControlManagerV1,
    (),
    |_s, c, _o, r, _d, dh, i| {
        if let wlr_manager::Request::GetDataDevice { id, .. } = r {
            let device = i.init(id, ());
            let offer = c
                .create_resource::<wlr_offer::ZwlrDataControlOfferV1, _, Server>(dh, 1, ())
                .unwrap();
            device.data_offer(&offer);
            offer.offer("UTF8_STRING".into());
            device.selection(Some(&offer));
        }
    }
);
requests!(
    wlr_device::ZwlrDataControlDeviceV1,
    (),
    |_s, _c, _o, _r, _d, _dh, _i| {}
);
requests!(
    wlr_offer::ZwlrDataControlOfferV1,
    (),
    |_s, _c, _o, r, _d, _dh, _i| {
        if let wlr_offer::Request::Receive { mime_type, fd } = r {
            assert_eq!(mime_type, "UTF8_STRING");
            File::from(fd).write_all(b"fallback").unwrap();
        }
    }
);

type Types = Mutex<Vec<String>>;
requests!(
    manager::ExtDataControlManagerV1,
    (),
    |s, _c, _o, r, _d, _dh, i| {
        match r {
            manager::Request::CreateDataSource { id } => {
                i.init(id, Types::default());
            }
            manager::Request::GetDataDevice { id, .. } => {
                let device = i.init(id, ());
                device.selection(None);
                s.devices.push(device);
            }
            _ => (),
        }
    }
);
requests!(
    source::ExtDataControlSourceV1,
    Types,
    |_s, _c, _o, r, d, _dh, _i| {
        if let source::Request::Offer { mime_type } = r {
            d.lock().unwrap().push(mime_type);
        }
    }
);
requests!(
    device::ExtDataControlDeviceV1,
    (),
    |s, _c, _o, r, _d, dh, _i| {
        if let device::Request::SetSelection { source } = r {
            if let Some(old) = s.current.take() {
                old.cancelled();
            }
            for device in s.devices.iter().filter(|device| device.is_alive()) {
                let Some(source) = &source else {
                    device.selection(None);
                    continue;
                };
                let offer = device
                    .client()
                    .unwrap()
                    .create_resource::<offer::ExtDataControlOfferV1, _, Server>(
                        dh,
                        1,
                        source.clone(),
                    )
                    .unwrap();
                device.data_offer(&offer);
                let types = source.data::<Types>().unwrap().lock().unwrap().clone();
                for mime in types.into_iter().rev() {
                    offer.offer(mime);
                }
                device.selection(Some(&offer));
            }
            if let Some(source) = &source
                && s.extra_readers
            {
                for _ in 0..2 {
                    let (reader, writer) = rustix::pipe::pipe().unwrap();
                    source.send("text/plain".into(), writer.as_fd());
                    s.record.lock().unwrap().readers.push(reader.into());
                }
            }
            s.current = source;
        }
    }
);
requests!(
    offer::ExtDataControlOfferV1,
    source::ExtDataControlSourceV1,
    |_s, _c, _o, r, d, _dh, _i| {
        if let offer::Request::Receive { mime_type, fd } = r {
            let types = d.data::<Types>().unwrap().lock().unwrap();
            assert!(types.contains(&mime_type), "{mime_type}");
            d.send(mime_type, fd.as_fd());
        }
    }
);

requests!(wl_shm::WlShm, (), |_s, _c, _o, r, _d, _dh, i| {
    if let wl_shm::Request::CreatePool { id, fd, size } = r {
        assert_eq!(size, 24);
        i.init(id, Arc::new(File::from(fd)));
    }
});
requests!(
    wl_shm_pool::WlShmPool,
    Arc<File>,
    |_s, _c, _o, r, d, _dh, i| {
        if let wl_shm_pool::Request::CreateBuffer {
            id,
            stride,
            width,
            height,
            ..
        } = r
        {
            assert_eq!((width, height, stride), (2, 2, 12));
            i.init(id, d.clone());
        }
    }
);
requests!(
    wl_buffer::WlBuffer,
    Arc<File>,
    |_s, _c, _o, _r, _d, _dh, _i| {}
);
requests!(
    copies::ZwlrScreencopyManagerV1,
    (),
    |s, _c, _o, r, _d, _dh, i| {
        match r {
            copies::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                x,
                y,
                width,
                height,
                ..
            } => {
                assert_eq!(overlay_cursor, 0);
                s.record.lock().unwrap().region = Some([x, y, width, height]);
                let frame = i.init(frame, ());
                frame.buffer(wl_shm::Format::Xrgb8888, 2, 2, 12);
                frame.buffer_done();
            }
            // Leave whole-output requests unanswered to test timeouts and unplug.
            copies::Request::CaptureOutput { frame, .. } => {
                i.init(frame, ());
            }
            _ => (),
        }
    }
);
requests!(
    frame::ZwlrScreencopyFrameV1,
    (),
    |_s, _c, o, r, _d, _dh, _i| {
        if let frame::Request::Copy { buffer } = r {
            buffer
                .data::<Arc<File>>()
                .unwrap()
                .write_all_at(
                    &[
                        3, 2, 1, 0, 6, 5, 4, 0, 99, 99, 99, 99, 9, 8, 7, 0, 12, 11, 10, 0, 99, 99,
                        99, 99,
                    ],
                    0,
                )
                .unwrap();
            o.flags(frame::Flags::YInvert);
            o.ready(0, 0, 0);
        }
    }
);

#[test]
fn the_overlay_is_click_through_and_the_pointer_uses_the_chosen_output() {
    let mut desktop = Desktop::new(Mode::Normal);
    let id = desktop
        .client
        .outputs()
        .into_iter()
        .find(|o| o.name == "DP-2")
        .unwrap()
        .id;
    desktop.client.draw(id, &DisplayList::default()).unwrap();
    desktop.client.pointer_abs(id, 53., 720.);
    desktop.client.button(Button::Left, true);
    desktop.client.button(Button::Left, false);
    desktop.sync();
    let record = desktop.record.lock().unwrap();
    assert!(record.overlay && record.input_region && !record.added);
    assert_eq!(record.anchor, 15);
    assert_eq!(record.motion, Some((2, 53, 599, 800, 600)));
    assert_eq!(record.buttons, [(2, 0x110, 1), (2, 0x110, 0)]);
}

#[test]
fn programs_can_notice_the_pointers_before_the_first_hand() {
    let mut desktop = Desktop::new(Mode::Normal);
    // There is no GPU here.
    desktop.client.overlay_outputs = OverlayOutputs::Named(Vec::new());
    desktop.client.warm_up(&mut desktop.queue).unwrap();
    assert_eq!(desktop.record.lock().unwrap().pointers, [1, 2]);
    let id = desktop.client.outputs()[0].id;
    desktop.client.pointer_abs(id, 5., 5.);
    desktop.sync();
    let record = desktop.record.lock().unwrap();
    assert!(record.motion.is_some() && !record.overlay);
    assert_eq!(record.pointers.len(), 2);
}

/// Two sources in one frame end wlroots, and with it the whole desktop.
#[test]
fn a_finger_scrolls_along_both_axes() {
    const FINGER: u32 = 1;
    let mut desktop = Desktop::new(Mode::Normal);
    let id = desktop.client.outputs()[0].id;
    desktop.client.pointer_abs(id, 50., 50.);
    desktop.client.axis(3., -4.);
    desktop.client.axis_stop();
    desktop.sync();
    let record = desktop.record.lock().unwrap();
    assert_eq!(
        record.scrolls,
        [
            (0, -4.0, FINGER),
            (1, 3.0, FINGER),
            (0, 0.0, FINGER),
            (1, 0.0, FINGER)
        ]
    );
}

#[test]
fn the_uploaded_maps_type_unicode_and_switch_to_control_v() {
    let mut desktop = Desktop::new(Mode::Normal);
    assert!(desktop.client.features().keyboard_unicode);
    desktop.client.key(10, true);
    desktop.client.modifiers(5);
    let mut keyboard = Keyboard::default();
    desktop.play(keyboard.text("سلام, world"));
    assert_eq!(desktop.record.lock().unwrap().text, "سلام, world");
    desktop.play(keyboard.chord(&[29, 47]));
    let record = desktop.record.lock().unwrap();
    assert_eq!(record.masks, [4, 0]);
    assert!(record.keys.ends_with(&[(29, 1), (47, 1), (47, 0), (29, 0)]));
}

#[test]
fn a_late_seat_can_use_the_keyboard_and_clipboard() {
    let mut desktop = Desktop::new(Mode::LateSeat);
    assert!(!desktop.client.features().keyboard_unicode);
    desktop.commands.send(Command::Seat).unwrap();
    desktop.sync();
    desktop.sync();
    assert!(desktop.client.features().clipboard);
    desktop.play(Keyboard::default().text("z"));
    assert_eq!(desktop.record.lock().unwrap().text, "z");
}

#[test]
fn programs_get_time_to_notice_the_first_keyboard() {
    let Some(Step::Keymap(map)) = Keyboard::default().text("a").into_iter().next() else {
        panic!("typing begins with a keymap");
    };
    let mut desktop = Desktop::new(Mode::Normal);
    assert_eq!(desktop.client.keymap(&map).unwrap(), Duration::ZERO);

    let mut desktop = Desktop::new(Mode::LateSeat);
    desktop.commands.send(Command::Seat).unwrap();
    desktop.sync();
    desktop.sync();
    assert!(desktop.client.keymap(&map).unwrap() >= Duration::from_millis(300));
    assert_eq!(desktop.client.keymap(&map).unwrap(), Duration::ZERO);
}

#[test]
fn wlr_is_used_only_when_ext_is_missing() {
    for mode in [Mode::Normal, Mode::Wlr] {
        let mut desktop = Desktop::new(mode);
        assert!(desktop.client.features().clipboard);
        desktop.client.clipboard_get(7).unwrap();
        let SystemReply::Clipboard(answer) = desktop.answer(7).unwrap() else {
            panic!()
        };
        assert_eq!(
            answer,
            (mode == Mode::Wlr).then(|| Clip::Text("fallback".into()))
        );
    }
}

/// What a program finds on the clipboard while the one that copied it goes on.
fn paste(reader: &mut Desktop, owner: &mut Desktop) -> Option<Clip> {
    reader.sync();
    reader.client.clipboard_get(123).unwrap();
    reader.sync();
    owner.sync();
    let SystemReply::Clipboard(clip) = reader.answer(123).unwrap() else {
        panic!()
    };
    clip
}

#[test]
fn another_program_gets_text_and_an_image_until_they_are_cleared() {
    let mut desktop = Desktop::new(Mode::Normal);
    let mut other = desktop.neighbour();
    let original = Arc::new(ImageData::new(1, 1, vec![4, 5, 6, 7]).unwrap());
    for clip in [
        Some(Clip::Text("سلام".into())),
        Some(Clip::Image(original)),
        None,
    ] {
        desktop.client.clipboard_set(clip.clone()).unwrap();
        desktop.sync();
        match (paste(&mut other, &mut desktop), clip) {
            (Some(Clip::Image(image)), Some(Clip::Image(expected))) => {
                assert_eq!(image.rgba, expected.rgba)
            }
            (got, want) => assert_eq!(got, want),
        }
    }
}

#[test]
fn what_was_just_copied_is_there_at_once_until_another_program_copies() {
    let mut desktop = Desktop::new(Mode::Normal);
    let mut other = desktop.neighbour();
    let text = |text: &str| Some(Clip::Text(text.into()));
    let read = |desktop: &mut Desktop| {
        // The compositor has not answered yet.
        desktop.client.clipboard_get(5).unwrap();
        let SystemReply::Clipboard(clip) = desktop.answer(5).unwrap() else {
            panic!()
        };
        clip
    };
    for clip in [text("one"), text("two"), None, text("three")] {
        desktop.client.clipboard_set(clip.clone()).unwrap();
        assert_eq!(read(&mut desktop), clip);
        assert_eq!(read(&mut desktop), clip);
    }
    other.client.clipboard_set(text("theirs")).unwrap();
    other.sync();
    assert_eq!(paste(&mut desktop, &mut other), text("theirs"));
}

/// Has `reader` remember everything that `owner` has copied.
fn keep(reader: &mut Desktop, owner: &mut Desktop) -> Vec<Format> {
    reader.sync();
    reader.client.clipboard_keep(9).unwrap();
    reader.sync();
    owner.sync();
    assert!(matches!(reader.answer(9).unwrap(), SystemReply::Kept));
    let mut formats = reader.client.clipboard.kept();
    formats.sort();
    formats
}

#[test]
fn a_page_comes_back_with_all_its_formats_after_a_paste() {
    let mut desktop = Desktop::new(Mode::Normal);
    let mut other = desktop.neighbour();
    let page = [
        ("text/html", "<b>خانه</b>"),
        ("text/plain;charset=utf-8", "خانه"),
        ("text/x-moz-url", "https://example.org"),
    ];
    let page = page.map(|(name, data)| (name.to_owned(), data.as_bytes().to_vec()));
    let content = Content::Kept(page.to_vec());
    let qh = other.client.qh.clone();
    other.client.clipboard.set(Some(content), &qh).unwrap();
    other.sync();
    assert_eq!(keep(&mut desktop, &mut other), page);

    let text = |text: &str| Some(Clip::Text(text.into()));
    desktop.client.clipboard_set(text("pasted")).unwrap();
    desktop.sync();
    assert_eq!(desktop.client.clipboard_fetches(), Some(0));
    assert_eq!(paste(&mut other, &mut desktop), text("pasted"));
    assert_eq!(desktop.client.clipboard_fetches(), Some(1));

    desktop.client.clipboard_restore().unwrap();
    desktop.sync();
    assert_eq!(keep(&mut other, &mut desktop), page);
    // It comes from handOs now, which finds it there as well.
    desktop.client.clipboard_get(5).unwrap();
    let answer = desktop.answer(5).unwrap();
    assert!(matches!(answer, SystemReply::Clipboard(clip) if clip == text("خانه")));
}

#[test]
fn an_empty_clipboard_is_empty_again_and_a_new_copy_is_left_alone() {
    let mut desktop = Desktop::new(Mode::Normal);
    let mut other = desktop.neighbour();
    let text = |text: &str| Some(Clip::Text(text.into()));
    assert!(keep(&mut desktop, &mut other).is_empty());
    desktop.client.clipboard_set(text("pasted")).unwrap();
    desktop.client.clipboard_restore().unwrap();
    desktop.sync();
    assert_eq!(paste(&mut other, &mut desktop), None);

    keep(&mut desktop, &mut other);
    desktop.client.clipboard_set(text("pasted")).unwrap();
    desktop.sync();
    assert!(desktop.client.clipboard_fetches().is_some());
    other.client.clipboard_set(text("theirs")).unwrap();
    other.sync();
    desktop.sync();
    assert_eq!(desktop.client.clipboard_fetches(), None);
    desktop.client.clipboard_restore().unwrap();
    assert_eq!(paste(&mut desktop, &mut other), text("theirs"));
}

#[test]
fn slow_and_stalled_readers_do_not_prevent_other_transfers() {
    let mut desktop = Desktop::new(Mode::Readers);
    let text = "a".repeat(1024 * 1024);
    desktop
        .client
        .clipboard_set(Some(Clip::Text(text.clone())))
        .unwrap();
    desktop.sync();
    let mut readers = std::mem::take(&mut desktop.record.lock().unwrap().readers);
    desktop.client.clipboard_get(5).unwrap();
    assert!(
        matches!(desktop.answer(5),Ok(SystemReply::Clipboard(Some(Clip::Text(value)))) if value==text)
    );
    let mut slow = String::new();
    readers.pop().unwrap().read_to_string(&mut slow).unwrap();
    assert_eq!(slow, text);
    // Leave the second pipe full beyond the writer's deadline. It must reach EOF on drain.
    thread::sleep(Duration::from_millis(3100));
    let mut partial = Vec::new();
    readers.pop().unwrap().read_to_end(&mut partial).unwrap();
    assert!(partial.len() < text.len());
}

#[test]
fn a_region_has_buffer_pixels_without_padding_or_inversion() {
    let mut desktop = Desktop::new(Mode::Normal);
    desktop
        .client
        .capture(
            9,
            OutputId(1),
            Some(Rect {
                x: 2,
                y: 4,
                width: 1,
                height: 1,
            }),
        )
        .unwrap();
    let SystemReply::Capture(image) = desktop.answer(9).unwrap() else {
        panic!()
    };
    assert_eq!(desktop.record.lock().unwrap().region, Some([2, 4, 1, 1]));
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(
        &*image.rgba,
        &[7, 8, 9, 255, 10, 11, 12, 255, 1, 2, 3, 255, 4, 5, 6, 255]
    );
}

#[test]
fn missing_optional_globals_leave_the_pointer_and_overlay_available() {
    let mut desktop = Desktop::new(Mode::Minimal);
    let features = desktop.client.features();
    assert!(features.pointer_absolute && features.overlay);
    assert!(!features.clipboard && !features.keyboard_unicode && !features.capture_region);
    assert!(matches!(
        desktop
            .client
            .keymap(&handos_platform::typing::Keymap::default()),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        desktop.client.clipboard_get(4),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        desktop.client.clipboard_set(None),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        desktop.client.capture(5, OutputId(1), None),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(desktop.client.take_replies().is_empty());
}

#[test]
fn unplugging_an_output_fails_its_capture_once() {
    let mut desktop = Desktop::new(Mode::Normal);
    let id = desktop
        .client
        .outputs()
        .into_iter()
        .find(|o| o.name == "DP-2")
        .unwrap()
        .id;
    desktop.client.capture(44, id, None).unwrap();
    desktop.sync();
    desktop.commands.send(Command::Unplug).unwrap();
    assert!(matches!(
        desktop.answer(44),
        Err(PlatformError::UnknownOutput(_))
    ));
    assert!(desktop.client.take_replies().is_empty());
}

#[test]
fn a_silent_compositor_still_wakes_the_daemon() {
    let mut desktop = Desktop::new(Mode::Normal);
    let start = Instant::now();
    desktop.client.capture(1, OutputId(1), None).unwrap();
    assert!(desktop.answer(1).is_err());
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn losing_the_compositor_mid_request_returns_an_error() {
    let mut desktop = Desktop::new(Mode::Normal);
    desktop.client.capture(17, OutputId(1), None).unwrap();
    desktop.sync();
    desktop.stop();
    assert!(
        crate::dispatch(
            &mut desktop.queue,
            &mut desktop.client,
            Duration::from_millis(100)
        )
        .is_err()
    );
    assert!(matches!(
        desktop.client.take_replies().as_slice(),
        [(17, Err(_))]
    ));
}

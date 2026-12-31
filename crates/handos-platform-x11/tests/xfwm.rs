//! Exercises real XTEST events, X11 selections and xfwm4's compositor.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use handos_model::{command::Clip, item::ImageData};
use handos_platform::{
    Button, DisplayList, Input, Overlay, Prim, Rect, System, SystemReply,
    typing::{Keyboard, Step},
};
use handos_platform_x11::{OverlayOutputs, X11};
use image::ImageEncoder as _;
use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME,
    connection::Connection,
    protocol::{
        Event,
        xkb::{ConnectionExt as _, Group, ID},
        xproto::{
            AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
            InputFocus, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, KeyButMask, ModMask, PropMode,
            Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, Window, WindowClass,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const WAIT: Duration = Duration::from_secs(5);

/// Lets the backend work for so long, and then until everything that was drawn is on the screen.
fn pump(backend: &mut X11, duration: Duration) {
    let end = Instant::now() + duration;
    loop {
        backend.dispatch().unwrap();
        backend.present().unwrap();
        let soon = Instant::now() + Duration::from_millis(500);
        if Instant::now() >= end && backend.deadline().is_none_or(|due| due > soon) {
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

/// What the daemon does between two steps.
fn rest(backend: &mut X11, duration: Duration) {
    let end = Instant::now() + duration;
    loop {
        backend.dispatch().unwrap();
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(1)));
    }
}

fn reply(backend: &mut X11, token: u64) -> SystemReply {
    let end = Instant::now() + WAIT;
    loop {
        pump(backend, Duration::from_millis(5));
        if let Some((_, answer)) = backend.take_replies().into_iter().find(|r| r.0 == token) {
            return answer.unwrap();
        }
        assert!(Instant::now() < end, "no reply for token {token}");
    }
}

fn window(
    conn: &RustConnection,
    root: Window,
    x: i16,
    y: i16,
    name: &str,
    managed: bool,
) -> Window {
    let window = conn.generate_id().unwrap();
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        x,
        y,
        300,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .override_redirect(u32::from(!managed))
            .background_pixel(0x0010_60c0)
            .event_mask(
                EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::KEY_PRESS
                    | EventMask::KEY_RELEASE,
            ),
    )
    .unwrap()
    .check()
    .unwrap();
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        name.as_bytes(),
    )
    .unwrap()
    .check()
    .unwrap();
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"widget\0HandosProbe\0",
    )
    .unwrap()
    .check()
    .unwrap();
    conn.map_window(window).unwrap().check().unwrap();
    window
}

fn play(backend: &mut X11, steps: Vec<Step>) {
    for step in steps {
        match step {
            Step::Keymap(map) => {
                let takes = backend.keymap(&map).unwrap();
                rest(backend, takes);
            }
            Step::Key { code, pressed } => backend.key(code, pressed),
            Step::Modifiers(bits) => backend.modifiers(bits),
            Step::Pause(delay) => rest(backend, delay),
        }
    }
}

#[test]
#[ignore = "needs an X server"]
fn click_through_stacking_and_composited_capture() {
    assert!(handos_platform_x11::probe().unwrap().compositor);
    let (conn, screen) = x11rb::connect(None).unwrap();
    let root = conn.setup().roots[screen].root;
    let below = window(&conn, root, 40, 35, "below", false);
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let output = x.outputs()[0].id;
    let shape = DisplayList(vec![Prim::Dot {
        at: [110.0, 100.0],
        radius: 25.0,
        rgba: [1.0, 0.0, 0.0, 0.5],
    }]);
    x.draw(output, &shape).unwrap();
    x.flush().unwrap();
    pump(&mut x, Duration::from_millis(80));
    let above = window(&conn, root, 50, 40, "raised later", false);
    pump(&mut x, Duration::from_millis(240));
    x.pointer_abs(output, 110.0, 100.0);
    x.button(Button::Left, true);
    x.button(Button::Left, false);
    x.axis(0.0, -21.0);
    x.axis(0.0, -19.0);
    x.axis(40.0, 0.0);
    x.axis(0.0, 30.0);
    x.axis_stop();
    x.axis(0.0, 20.0);
    x.flush().unwrap();
    pump(&mut x, Duration::from_millis(40));
    let mut presses = Vec::new();
    let mut releases = Vec::new();
    while let Some(event) = conn.poll_for_event().unwrap() {
        match event {
            Event::ButtonPress(e) => {
                assert_eq!(e.event, above);
                presses.push(e.detail);
            }
            Event::ButtonRelease(e) => {
                assert_eq!(e.event, above);
                releases.push(e.detail);
            }
            _ => {}
        }
    }
    assert_eq!(presses, [1, 4, 7]);
    assert_eq!(releases, presses);
    let region = Some(Rect {
        x: 110,
        y: 100,
        width: 1,
        height: 1,
    });
    x.capture(1, output, region).unwrap();
    let SystemReply::Capture(with_overlay) = reply(&mut x, 1) else {
        panic!("no capture")
    };
    assert!(
        with_overlay.rgba[0] > 100 && with_overlay.rgba[2] > 50,
        "overlay should blend over the later window: {:?}",
        with_overlay.rgba
    );
    let started = Instant::now();
    x.clear(output);
    x.capture(2, output, region).unwrap();
    let SystemReply::Capture(cleared) = reply(&mut x, 2) else {
        panic!("no capture")
    };
    eprintln!("cleared capture answered in {:?}", started.elapsed());
    assert_eq!(&*cleared.rgba, &[0x10, 0x60, 0xc0, 255]);
    x.draw(output, &shape).unwrap();
    x.capture(3, output, region).unwrap();
    let SystemReply::Capture(remapped) = reply(&mut x, 3) else {
        panic!("no capture")
    };
    assert_eq!(with_overlay.rgba, remapped.rgba);
    x.clear(output);
    x.flush().unwrap();
    let unmapped = Instant::now();
    loop {
        let reply = conn
            .get_image(
                x11rb::protocol::xproto::ImageFormat::Z_PIXMAP,
                root,
                110,
                100,
                1,
                1,
                u32::MAX,
            )
            .unwrap()
            .reply()
            .unwrap();
        if reply.data.starts_with(&[0xc0, 0x60, 0x10]) {
            break;
        }
        assert!(
            unmapped.elapsed() < WAIT,
            "xfwm4 did not repaint the cleared overlay"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    eprintln!("xfwm4 repainted after {:?}", unmapped.elapsed());
    conn.destroy_window(above).unwrap();
    conn.destroy_window(below).unwrap();
}

#[test]
#[ignore = "needs an X server"]
fn ewmh_client_geometry_order_and_focus() {
    let (conn, screen) = x11rb::connect(None).unwrap();
    let root = conn.setup().roots[screen].root;
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let first = window(&conn, root, 90, 60, "first", true);
    let second = window(&conn, root, 130, 190, "second", true);
    let first_id = format!("0x{first:x}");
    let second_id = format!("0x{second:x}");
    pump(&mut x, Duration::from_millis(140));
    x.focus(&first_id).unwrap();
    pump(&mut x, Duration::from_millis(140));
    let list = x.windows().unwrap();
    let front = list.iter().find(|w| w.id == first_id).unwrap();
    assert_eq!(front.title, "first");
    assert_eq!(front.app, "HandosProbe");
    assert!(front.focused);
    assert_eq!(x.focused_output().as_deref(), Some(front.output.as_str()));
    assert_eq!(list[0].id, first_id);
    assert!(list.iter().any(|w| w.id == second_id));
    let translated = conn
        .translate_coordinates(first, root, 0, 0)
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(
        front.rect,
        [
            f32::from(translated.dst_x),
            f32::from(translated.dst_y),
            300.0,
            240.0
        ]
    );
}

#[test]
#[ignore = "needs an X server"]
fn a_held_control_modifier_survives_a_synthetic_chord() {
    let (conn, screen) = x11rb::connect(None).unwrap();
    let root = conn.setup().roots[screen].root;
    let window = window(&conn, root, 60, 60, "keys", false);
    conn.set_input_focus(InputFocus::PARENT, window, CURRENT_TIME)
        .unwrap()
        .check()
        .unwrap();
    let setup = conn.setup();
    let first = setup.min_keycode;
    let map = conn
        .get_keyboard_mapping(first, setup.max_keycode - first + 1)
        .unwrap()
        .reply()
        .unwrap();
    let find = |target| {
        (first..)
            .zip(
                map.keysyms
                    .chunks_exact(usize::from(map.keysyms_per_keycode)),
            )
            .find(|(_, symbols)| symbols[0] == target)
            .unwrap()
            .0
    };
    let ctrl = find(0xffe3);
    let v = find(u32::from('v'));
    conn.xtest_fake_input(KEY_PRESS_EVENT, ctrl, CURRENT_TIME, root, 0, 0, 0)
        .unwrap()
        .check()
        .unwrap();
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    play(&mut x, Keyboard::default().chord(&[29, 47]));
    let keys = conn.query_keymap().unwrap().reply().unwrap().keys;
    let held = |key: u8| keys[usize::from(key / 8)] & (1u8 << (key % 8)) != 0;
    let mut received = false;
    while let Some(event) = conn.poll_for_event().unwrap() {
        if let Event::KeyPress(e) = event
            && e.detail == v
        {
            assert!(e.state.contains(KeyButMask::CONTROL));
            received = true;
        }
    }
    conn.xtest_fake_input(KEY_RELEASE_EVENT, ctrl, CURRENT_TIME, root, 0, 0, 0)
        .unwrap()
        .check()
        .unwrap();
    assert!(received);
    assert!(held(ctrl));
    assert!(!held(v));
    let mut keyboard = Keyboard::default();
    play(&mut x, keyboard.hold(29, true));
    x.pointer_abs(x.outputs()[0].id, 110.0, 100.0);
    x.button(Button::Left, true);
    x.flush().unwrap();
    drop(x);
    let keys = conn.query_keymap().unwrap().reply().unwrap().keys;
    assert_eq!(keys[usize::from(ctrl / 8)] & (1 << (ctrl % 8)), 0);
    let pointer = conn.query_pointer(root).unwrap().reply().unwrap();
    assert!(
        !pointer
            .mask
            .contains(x11rb::protocol::xproto::KeyButMask::BUTTON1)
    );
}

/// A program with a text field that has the focus.
struct Field(Child);

impl Field {
    fn open() -> Self {
        let program = r#"
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk
w = Gtk.Window(title='handos GTK typing check')
e = Gtk.Entry()
w.add(e)
e.connect('activate', lambda e: (print(e.get_text(), flush=True), Gtk.main_quit()))
w.show_all()
e.grab_focus()
Gtk.main()
"#;
        let child = Command::new("python3")
            .args(["-c", program])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let field = Self(child);
        let shown = Command::new("xdotool")
            .args(["search", "--sync", "--onlyvisible", "--name"])
            .args(["handos GTK typing check", "windowactivate", "--sync", "%1"])
            .status()
            .unwrap();
        assert!(shown.success());
        field
    }

    fn signal(&self, name: &str) {
        let pid = self.0.id().to_string();
        assert!(
            Command::new("kill")
                .args([name, &pid])
                .status()
                .unwrap()
                .success()
        );
    }

    /// What was typed before Return.
    #[track_caller]
    fn received(&mut self) -> String {
        let answer = self.0.stdout.take().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(answer).read_line(&mut line);
            let _ = send.send(line);
        });
        let line = receive.recv_timeout(WAIT).expect("Return never came");
        line.trim_end_matches('\n').into()
    }
}

impl Drop for Field {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Types as handOs does on a display that lends keys, and waits until all of them are back.
fn write(backend: &mut X11, keyboard: &mut Keyboard, text: &str) {
    let capacity = backend.text_keymap_capacity().unwrap();
    play(backend, keyboard.text_batched(text, capacity));
}

const LENT: Duration = Duration::from_millis(550);

#[test]
#[ignore = "needs an X server"]
fn gtk_receives_unicode_and_the_borrowed_keys_are_restored() {
    let mut field = Field::open();
    let before = handos_platform_x11::probe().unwrap().free_keycodes;
    let text = "سلام Ünï ♭ 👩";
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    play(&mut x, Keyboard::default().text(&format!("{text}\n")));
    pump(&mut x, LENT);
    assert_eq!(field.received(), text);
    assert_eq!(handos_platform_x11::probe().unwrap().free_keycodes, before);
}

#[test]
#[ignore = "needs an X server"]
fn text_does_not_depend_on_the_layout_or_on_caps_lock() {
    let (conn, _) = x11rb::connect(None).unwrap();
    assert!(
        conn.xkb_use_extension(1, 0)
            .unwrap()
            .reply()
            .unwrap()
            .supported
    );
    let layouts = |names: &str| {
        let set = Command::new("setxkbmap").args(["-layout", names]).status();
        assert!(set.unwrap().success());
    };
    let locks = |caps: ModMask, layout: Group| {
        let (keyboard, none) = (ID::USE_CORE_KBD.into(), ModMask::default());
        conn.xkb_latch_lock_state(keyboard, ModMask::LOCK, caps, true, layout, none, false, 0)
            .unwrap()
            .check()
            .unwrap();
    };
    layouts("us,ir");
    locks(ModMask::LOCK, Group::M2);
    let mut field = Field::open();
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let text = "Hello, World 1! سلام é";
    write(&mut x, &mut Keyboard::default(), &format!("{text}\n"));
    pump(&mut x, LENT);
    let received = field.received();
    let state = conn.xkb_get_state(ID::USE_CORE_KBD.into()).unwrap();
    let state = state.reply().unwrap();
    locks(ModMask::default(), Group::M1);
    layouts("us");
    assert_eq!(received, text);
    assert_eq!(state.locked_mods, ModMask::LOCK, "as it was before");
    assert_eq!(state.locked_group, Group::M2);
}

#[test]
#[ignore = "needs an X server"]
fn a_busy_program_still_gets_every_letter() {
    let mut field = Field::open();
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let capacity = x.text_keymap_capacity().unwrap();
    // The second text needs all the keycodes of the first.
    let letters = |first: u32| -> String {
        let letters = (first..).filter_map(char::from_u32);
        letters
            .filter(|c| c.is_alphabetic())
            .take(capacity)
            .collect()
    };
    let (greek, hebrew) = (letters(0x3b1), letters(0x5d0));
    let (cyrillic, mut keyboard) = (letters(0x430), Keyboard::default());
    field.signal("-STOP");
    write(&mut x, &mut keyboard, &greek);
    let began = Instant::now();
    let maps = keyboard.text_batched(&cyrillic, capacity);
    let Some(Step::Keymap(map)) = maps.first() else {
        panic!("{maps:?}")
    };
    let wait = x.keymap(map).unwrap();
    assert!(wait > Duration::from_millis(300), "{wait:?}");
    rest(&mut x, Duration::from_millis(200));
    field.signal("-CONT");
    rest(&mut x, wait.saturating_sub(began.elapsed()));
    play(&mut x, maps[1..].to_vec());
    write(&mut x, &mut keyboard, &format!("{hebrew}\n"));
    pump(&mut x, LENT);
    let text = format!("{greek}{cyrillic}{hebrew}");
    assert_eq!(field.received(), text);
}

#[test]
#[ignore = "needs an X server"]
fn letters_without_a_keycode_are_refused() {
    let (conn, _) = x11rb::connect(None).unwrap();
    let (first, last) = (conn.setup().min_keycode, conn.setup().max_keycode);
    let map = conn.get_keyboard_mapping(first, last - first + 1).unwrap();
    let map = map.reply().unwrap();
    let rows = map.keysyms.chunks(map.keysyms_per_keycode.into());
    let free = (first..=last)
        .zip(rows)
        .filter(|(_, row)| row.iter().all(|&s| s == 0));
    let free: Vec<u8> = free.map(|(key, _)| key).collect();
    let fill = |symbol| {
        for &key in &free {
            conn.change_keyboard_mapping(1, key, 1, &[symbol]).unwrap();
        }
        conn.sync().unwrap();
    };
    fill(0xffc9); // F12
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    assert_eq!(x.text_keymap_capacity(), Some(0));
    let mut map = |text: &str| {
        let steps = Keyboard::default().text_batched(text, 0);
        let Some(Step::Keymap(map)) = steps.first() else {
            panic!("{steps:?}")
        };
        x.keymap(map).map_err(|error| error.to_string())
    };
    let (plain, foreign) = (map("a"), map("é"));
    fill(0);
    assert!(plain.is_ok(), "{plain:?}");
    assert!(foreign.unwrap_err().contains("no keycode is free"));
}

#[test]
#[ignore = "needs an X server"]
fn xclip_transfers_text_and_large_png_in_both_directions() {
    let (conn, _) = x11rb::connect(None).unwrap();
    let clipboard = conn
        .intern_atom(false, b"CLIPBOARD")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let owner_now = || {
        let owner = conn.get_selection_owner(clipboard).unwrap();
        owner.reply().unwrap().owner
    };
    let wait_for_owner_after = |before| {
        let deadline = Instant::now() + WAIT;
        while [x11rb::NONE, before].contains(&owner_now()) {
            assert!(
                Instant::now() < deadline,
                "CLIPBOARD ownership was not established"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let mut noise = 92_103_517u32;
    let pixels: Vec<_> = (0..1160 * 1000 * 4)
        .map(|_| {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            noise as u8
        })
        .collect();
    let image = Arc::new(ImageData::new(1160, 1000, pixels).unwrap());
    for (token, clip, target) in [
        (1, Clip::Text("سلام Ünï ♭ 👩".into()), "UTF8_STRING"),
        (2, Clip::Image(Arc::clone(&image)), "image/png"),
    ] {
        let mut source = Vec::new();
        match &clip {
            Clip::Text(text) => source.extend_from_slice(text.as_bytes()),
            Clip::Image(image) => {
                image::codecs::png::PngEncoder::new(&mut source)
                    .write_image(
                        &image.rgba,
                        image.width,
                        image.height,
                        image::ExtendedColorType::Rgba8,
                    )
                    .unwrap();
                assert!(source.len() > 3 * 1024 * 1024);
            }
        }
        let before = owner_now();
        let mut owner = Command::new("xclip")
            .args(["-quiet", "-selection", "clipboard", "-t", target])
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        owner.stdin.take().unwrap().write_all(&source).unwrap();
        wait_for_owner_after(before);
        x.clipboard_get(token).unwrap();
        let incoming = reply(&mut x, token);
        let _ = owner.kill();
        let _ = owner.wait();
        match (&clip, incoming) {
            (Clip::Text(text), SystemReply::Clipboard(Some(Clip::Text(got)))) => {
                assert_eq!(*text, got)
            }
            (Clip::Image(want), SystemReply::Clipboard(Some(Clip::Image(got)))) => {
                assert_eq!(*want.rgba, *got.rgba)
            }
            _ => panic!("unexpected clipboard reply"),
        }
        let before = owner_now();
        x.clipboard_set(Some(clip.clone())).unwrap();
        wait_for_owner_after(before);
        let out = Command::new("xclip")
            .args(["-o", "-selection", "clipboard", "-t", target])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "xclip {target}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        match clip {
            Clip::Text(text) => assert_eq!(out.stdout, text.as_bytes()),
            Clip::Image(want) => {
                assert!(out.stdout.len() > 3 * 1024 * 1024);
                let actual = image::load_from_memory(&out.stdout).unwrap().into_rgba8();
                assert_eq!(actual.as_raw().as_slice(), &*want.rgba);
            }
        }
    }
}

#[test]
#[ignore = "needs an X server"]
fn an_unresponsive_clipboard_owner_times_out() {
    let (conn, screen) = x11rb::connect(None).unwrap();
    let root = conn.setup().roots[screen].root;
    let owner = window(&conn, root, 60, 60, "unresponsive clipboard", false);
    let clipboard = conn
        .intern_atom(false, b"CLIPBOARD")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    conn.set_selection_owner(owner, clipboard, CURRENT_TIME)
        .unwrap()
        .check()
        .unwrap();
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let start = Instant::now();
    x.clipboard_get(7).unwrap();
    loop {
        pump(&mut x, Duration::from_millis(5));
        if let Some((token, result)) = x.take_replies().pop() {
            assert_eq!(token, 7);
            assert!(result.unwrap_err().to_string().contains("within 1 s"));
            assert!(start.elapsed() >= Duration::from_secs(1));
            break;
        }
        assert!(start.elapsed() < WAIT);
    }
}

#[test]
#[ignore = "needs an X server"]
fn a_slow_clipboard_owner_has_time_as_long_as_it_goes_on() {
    let pause = Duration::from_millis(700);
    let (conn, screen) = x11rb::connect(None).unwrap();
    let root = conn.setup().roots[screen].root;
    let owner = window(&conn, root, 60, 60, "slow clipboard", false);
    let atom = |name: &str| {
        let atom = conn.intern_atom(false, name.as_bytes()).unwrap();
        atom.reply().unwrap().atom
    };
    let [clipboard, incr, utf8] = ["CLIPBOARD", "INCR", "UTF8_STRING"].map(atom);
    conn.set_selection_owner(owner, clipboard, CURRENT_TIME)
        .unwrap()
        .check()
        .unwrap();
    std::thread::spawn(move || {
        let mut pieces = ["slow ", "but steady", ""].into_iter();
        while let Ok(event) = conn.wait_for_event() {
            match event {
                Event::SelectionRequest(asked) => {
                    std::thread::sleep(pause);
                    let property = if asked.target == utf8 {
                        let listen = EventMask::PROPERTY_CHANGE;
                        let listen = ChangeWindowAttributesAux::new().event_mask(listen);
                        conn.change_window_attributes(asked.requestor, &listen)
                            .unwrap();
                        let (window, property) = (asked.requestor, asked.property);
                        conn.change_property32(PropMode::REPLACE, window, property, incr, &[15])
                            .unwrap();
                        property
                    } else {
                        x11rb::NONE
                    };
                    let answer = SelectionNotifyEvent {
                        response_type: SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: asked.time,
                        requestor: asked.requestor,
                        selection: asked.selection,
                        target: asked.target,
                        property,
                    };
                    conn.send_event(false, asked.requestor, EventMask::NO_EVENT, answer)
                        .unwrap();
                }
                Event::PropertyNotify(taken) if taken.state == Property::DELETE => {
                    let Some(piece) = pieces.next() else { break };
                    std::thread::sleep(pause);
                    let (window, property) = (taken.window, taken.atom);
                    conn.change_property8(
                        PropMode::REPLACE,
                        window,
                        property,
                        utf8,
                        piece.as_bytes(),
                    )
                    .unwrap();
                }
                _ => {}
            }
            conn.flush().unwrap();
        }
    });
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    x.clipboard_get(8).unwrap();
    match reply(&mut x, 8) {
        SystemReply::Clipboard(Some(Clip::Text(text))) => assert_eq!(text, "slow but steady"),
        _ => panic!("unexpected clipboard reply"),
    }
}

/// A property: its type, the size of its items and its bytes.
type Content = (u32, u8, Vec<u8>);

/// A program that uses the clipboard without a toolkit.
struct Program {
    conn: RustConnection,
    window: Window,
}

impl Program {
    fn start() -> Self {
        let (conn, screen) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen].root;
        let window = window(&conn, root, 60, 60, "clipboard", false);
        Self { conn, window }
    }

    fn atom(&self, name: &str) -> u32 {
        let atom = self.conn.intern_atom(false, name.as_bytes()).unwrap();
        atom.reply().unwrap().atom
    }

    fn claim(&self, selection: &str) {
        let selection = self.atom(selection);
        let claim = self
            .conn
            .set_selection_owner(self.window, selection, CURRENT_TIME);
        claim.unwrap().check().unwrap();
    }

    /// Copies something in these formats and hands them out until somebody else copies. It
    /// never answers for the one without a content.
    fn copy(self, formats: Vec<(u32, Option<Content>)>) {
        let targets = self.atom("TARGETS");
        self.claim("CLIPBOARD");
        std::thread::spawn(move || {
            while let Ok(event) = self.conn.wait_for_event() {
                let asked = match event {
                    Event::SelectionRequest(asked) => asked,
                    Event::SelectionClear(_) => break,
                    _ => continue,
                };
                let list = formats.iter().map(|(target, _)| *target).chain([targets]);
                let (kind, bits, bytes) = if asked.target == targets {
                    let list = list.flat_map(u32::to_ne_bytes).collect();
                    (AtomEnum::ATOM.into(), 32, list)
                } else {
                    let mut formats = formats.iter();
                    let format = formats.find(|(target, _)| *target == asked.target).unwrap();
                    let Some(content) = format.1.clone() else {
                        continue;
                    };
                    content
                };
                let items = bytes.len() as u32 / u32::from(bits / 8);
                let (window, property) = (asked.requestor, asked.property);
                let replace = PropMode::REPLACE;
                self.conn
                    .change_property(replace, window, property, kind, bits, items, &bytes)
                    .unwrap();
                let answer = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: asked.time,
                    requestor: window,
                    selection: asked.selection,
                    target: asked.target,
                    property,
                };
                self.conn
                    .send_event(false, window, EventMask::NO_EVENT, answer)
                    .unwrap();
                self.conn.flush().unwrap();
            }
        });
    }

    /// What is on the clipboard in this format.
    fn paste(&self, target: u32) -> Option<Content> {
        let [clipboard, place] = ["CLIPBOARD", "PASTED"].map(|name| self.atom(name));
        self.conn
            .convert_selection(self.window, clipboard, target, place, CURRENT_TIME)
            .unwrap();
        self.conn.flush().unwrap();
        loop {
            if let Event::SelectionNotify(answer) = self.conn.wait_for_event().unwrap() {
                if answer.property == x11rb::NONE {
                    return None;
                }
                let content = self
                    .conn
                    .get_property(true, self.window, place, AtomEnum::ANY, 0, 1 << 20)
                    .unwrap()
                    .reply()
                    .unwrap();
                return Some((content.type_, content.format, content.value));
            }
        }
    }
}

#[test]
#[ignore = "needs an X server"]
fn a_page_comes_back_with_all_its_formats_after_a_paste() {
    let (owner, reader) = (Program::start(), Program::start());
    let [text, html, numbers, silent, targets, png] = [
        "UTF8_STRING",
        "text/html",
        "_HANDOS_NUMBERS",
        "_HANDOS_SILENT",
        "TARGETS",
        "image/png",
    ]
    .map(|name| reader.atom(name));
    let items = [1u32, 70_000, u32::MAX];
    let items = items.into_iter().flat_map(u32::to_ne_bytes).collect();
    let page = [
        (html, (html, 8, "<b>خانه</b>".into())),
        (text, (text, 8, "خانه".into())),
        (numbers, (AtomEnum::INTEGER.into(), 32, items)),
    ];
    let formats = page
        .clone()
        .map(|(target, content)| (target, Some(content)));
    owner.copy(formats.into_iter().chain([(silent, None)]).collect());

    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let start = Instant::now();
    x.clipboard_keep(1).unwrap();
    assert!(matches!(reply(&mut x, 1), SystemReply::Kept));
    assert!(start.elapsed() < Duration::from_secs(1), "a paste waits");
    x.clipboard_set(Some(Clip::Text("pasted".into()))).unwrap();
    pump(&mut x, Duration::from_millis(50));
    assert_eq!(x.clipboard_fetches(), Some(0));
    reader.paste(targets).unwrap();
    assert_eq!(x.clipboard_fetches(), Some(0), "that is only a question");
    assert_eq!(reader.paste(text).unwrap().2, b"pasted");
    assert_eq!(x.clipboard_fetches(), Some(1));

    x.clipboard_restore().unwrap();
    pump(&mut x, Duration::from_millis(50));
    for (target, content) in page {
        assert_eq!(reader.paste(target), Some(content));
    }
    assert_eq!(reader.paste(png), None);
    x.clipboard_get(2).unwrap();
    let found = reply(&mut x, 2);
    assert!(matches!(found, SystemReply::Clipboard(Some(Clip::Text(text))) if text == "خانه"));
}

#[test]
#[ignore = "needs an X server"]
fn an_empty_clipboard_is_empty_again_and_a_new_copy_is_left_alone() {
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let reader = Program::start();
    let text = reader.atom("UTF8_STRING");
    x.clipboard_set(None).unwrap();
    let paste = |x: &mut X11, token| {
        x.clipboard_keep(token).unwrap();
        assert!(matches!(reply(x, token), SystemReply::Kept));
        x.clipboard_set(Some(Clip::Text("pasted".into()))).unwrap();
        pump(x, Duration::from_millis(50));
        assert_eq!(reader.paste(text).unwrap().2, b"pasted");
    };
    paste(&mut x, 1);
    x.clipboard_restore().unwrap();
    pump(&mut x, Duration::from_millis(50));
    assert_eq!(reader.paste(text), None);

    paste(&mut x, 2);
    assert!(x.clipboard_fetches().is_some());
    Program::start().copy(vec![(text, Some((text, 8, "theirs".into())))]);
    pump(&mut x, Duration::from_millis(50));
    assert_eq!(x.clipboard_fetches(), None);
    x.clipboard_restore().unwrap();
    pump(&mut x, Duration::from_millis(50));
    assert_eq!(reader.paste(text).unwrap().2, b"theirs");
}

#[test]
#[ignore = "needs an X server"]
fn a_clipboard_manager_that_takes_the_paste_over_does_not_keep_the_old_content_away() {
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let (reader, manager) = (Program::start(), Program::start());
    let text = reader.atom("UTF8_STRING");
    let content = |content: &str| vec![(text, Some((text, 8, content.into())))];
    manager.claim("CLIPBOARD_MANAGER");
    Program::start().copy(content("mine"));
    x.clipboard_keep(1).unwrap();
    assert!(matches!(reply(&mut x, 1), SystemReply::Kept));
    x.clipboard_set(Some(Clip::Text("pasted".into()))).unwrap();
    pump(&mut x, Duration::from_millis(50));
    manager.copy(content("pasted"));
    pump(&mut x, Duration::from_millis(50));
    assert!(x.clipboard_fetches().is_some());
    x.clipboard_restore().unwrap();
    pump(&mut x, Duration::from_millis(50));
    assert_eq!(reader.paste(text).unwrap().2, b"mine");
}

#[test]
#[ignore = "needs an X server"]
fn a_large_page_survives_a_paste() {
    let page = "<p>خانه</p>".repeat(100_000);
    let xclip = |args: &[&str]| {
        let mut xclip = Command::new("xclip");
        xclip.args(["-selection", "clipboard", "-t", "text/html"]);
        xclip.args(args);
        xclip
    };
    let mut owner = xclip(&["-quiet"])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    owner
        .stdin
        .take()
        .unwrap()
        .write_all(page.as_bytes())
        .unwrap();
    let start = Instant::now();
    while xclip(&["-o"]).output().unwrap().stdout != page.as_bytes() {
        assert!(start.elapsed() < WAIT);
    }
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    x.clipboard_keep(1).unwrap();
    assert!(matches!(reply(&mut x, 1), SystemReply::Kept));
    x.clipboard_set(Some(Clip::Text("pasted".into()))).unwrap();
    owner.wait().unwrap();
    x.clipboard_restore().unwrap();
    pump(&mut x, Duration::from_millis(50));
    let back = xclip(&["-o"]).output().unwrap();
    assert!(back.stdout == page.as_bytes(), "{}", back.stdout.len());
}

#[test]
#[ignore = "needs an X server"]
fn xterm_receives_utf8_from_temporary_keycodes() {
    let path = std::env::temp_dir().join(format!("handos-x11-xterm-{}", std::process::id()));
    let mut child = Command::new("xterm")
        .args([
            "-u8",
            "-T",
            "handos xterm typing check",
            "-e",
            "sh",
            "-c",
            r#"IFS= read -r line && printf '%s' "$line" > "$1""#,
            "sh",
        ])
        .arg(&path)
        .spawn()
        .unwrap();
    let status = Command::new("xdotool")
        .args([
            "search",
            "--sync",
            "--onlyvisible",
            "--name",
            "handos xterm typing check",
            "windowactivate",
            "--sync",
            "%1",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let text = "سلام Ünï ♭ 👩";
    let capacity = x.text_keymap_capacity().unwrap();
    play(
        &mut x,
        Keyboard::default().text_batched(&format!("{text}\n"), capacity),
    );
    let end = Instant::now() + WAIT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("xterm did not receive Return");
        }
        pump(&mut x, Duration::from_millis(5));
    }
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(bytes, text.as_bytes());
}

#[test]
#[ignore = "needs an X server with 1280x720 Xvfb"]
fn output_resize_keeps_the_connector_id_and_recreates_the_overlay() {
    fn xrandr(args: &[&str]) {
        let out = Command::new("xrandr").args(args).output().unwrap();
        assert!(
            out.status.success(),
            "xrandr {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let before = x.outputs().remove(0);
    let mode = format!("handos-1024x600-{}", std::process::id());
    xrandr(&[
        "--newmode",
        &mode,
        "49.00",
        "1024",
        "1072",
        "1168",
        "1312",
        "600",
        "603",
        "613",
        "624",
    ]);
    xrandr(&["--addmode", &before.name, &mode]);
    xrandr(&["--output", &before.name, "--mode", &mode]);
    pump(&mut x, Duration::from_millis(100));
    let after = x.outputs().remove(0);
    xrandr(&["--output", &before.name, "--mode", "1280x720"]);
    xrandr(&["--delmode", &before.name, &mode]);
    xrandr(&["--rmmode", &mode]);
    pump(&mut x, Duration::from_millis(100));
    assert_eq!(before.id, after.id);
    assert_eq!(after.logical_rect.width, 1024);
    assert_eq!(after.logical_rect.height, 600);
    assert_eq!(x.outputs(), [before]);
}

#[test]
#[ignore = "needs an X server without a compositor"]
fn fallback_bounding_shape_excludes_every_transparent_pixel() {
    if handos_platform_x11::probe().unwrap().compositor {
        return;
    }
    let (conn, screen) = x11rb::connect(None).unwrap();
    let root = conn.setup().roots[screen].root;
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let output = x.outputs()[0].id;
    let list = DisplayList(vec![Prim::Dot {
        at: [100.0, 100.0],
        radius: 20.0,
        rgba: [1.0, 0.0, 0.0, 1.0],
    }]);
    x.draw(output, &list).unwrap();
    pump(&mut x, Duration::from_millis(20));
    let win = conn
        .query_tree(root)
        .unwrap()
        .reply()
        .unwrap()
        .children
        .into_iter()
        .find(|&w| conn.get_geometry(w).unwrap().reply().unwrap().depth == 32)
        .unwrap();
    use x11rb::protocol::shape::{ConnectionExt as _, SK};
    let bounding = conn
        .shape_get_rectangles(win, SK::BOUNDING)
        .unwrap()
        .reply()
        .unwrap();
    let input = conn
        .shape_get_rectangles(win, SK::INPUT)
        .unwrap()
        .reply()
        .unwrap();
    assert!(input.rectangles.is_empty());
    assert!(bounding.rectangles.iter().any(|r| r.x <= 100
        && r.x + r.width as i16 > 100
        && r.y <= 100
        && r.y + r.height as i16 > 100));
    assert!(bounding.rectangles.iter().all(|r| r.x >= 79
        && r.y >= 79
        && r.x + r.width as i16 <= 121
        && r.y + r.height as i16 <= 121));
}

#[test]
#[ignore = "needs a bare X server, run separately from the xfwm4 suite"]
fn an_overlay_started_before_xfwm4_becomes_composited() {
    struct Manager(std::process::Child);
    impl Drop for Manager {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    assert!(!handos_platform_x11::probe().unwrap().compositor);
    let (conn, screen) = x11rb::connect(None).unwrap();
    let root = conn.setup().roots[screen].root;
    let mut x = handos_platform_x11::connect(OverlayOutputs::All).unwrap();
    let output = x.outputs()[0].id;
    let list = DisplayList(vec![Prim::Dot {
        at: [100.0, 100.0],
        radius: 20.0,
        rgba: [1.0, 0.0, 0.0, 0.5],
    }]);
    x.draw(output, &list).unwrap();
    pump(&mut x, Duration::from_millis(25));
    let win = conn
        .query_tree(root)
        .unwrap()
        .reply()
        .unwrap()
        .children
        .into_iter()
        .find(|&w| conn.get_geometry(w).unwrap().reply().unwrap().depth == 32)
        .unwrap();
    use x11rb::protocol::shape::{ConnectionExt as _, SK};
    let bounded = || {
        conn.shape_query_extents(win)
            .unwrap()
            .reply()
            .unwrap()
            .bounding_shaped
    };
    assert!(bounded());

    let _wm = Manager(
        Command::new("xfwm4")
            .args(["--compositor=on", "--vblank=off"])
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while bounded() || !x.features().windows_geometry {
        assert!(
            Instant::now() < deadline,
            "xfwm4 did not take over the already mapped overlay"
        );
        pump(&mut x, Duration::from_millis(15));
    }
    assert!(
        conn.shape_get_rectangles(win, SK::INPUT)
            .unwrap()
            .reply()
            .unwrap()
            .rectangles
            .is_empty()
    );
}

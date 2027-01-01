//! Bounded IPC for Hyprland monitors, visible windows and focus.
#![allow(unsafe_code, reason = "libc socket calls for the Hyprland IPC query")]

use std::{
    io::{self, Read, Write},
    mem,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use handos_model::command::Window;
use handos_platform::PlatformError;
use serde_json::Value;

use crate::wayland_error;

/// Hyprland answers in well under a millisecond; this only bounds a wedged compositor, because
/// the daemon asks from its event-loop thread.
pub(crate) const TIMEOUT: Duration = Duration::from_millis(200);

/// The focused monitor's connector name, or `None` when not on Hyprland or the query fails
/// (the caller falls back to the first output).
pub fn focused_monitor() -> Option<String> {
    let reply = query("j/monitors")?;
    parse_focused(&reply)
}

pub(crate) fn socket_path() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let instance = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    Some(
        PathBuf::from(runtime)
            .join("hypr")
            .join(instance)
            .join(".socket.sock"),
    )
}

fn query(request: &str) -> Option<String> {
    query_at(&socket_path()?, request, Instant::now() + TIMEOUT)
}

fn query_at(path: &Path, request: &str, deadline: Instant) -> Option<String> {
    // One deadline for the whole exchange: connect, write and every read.
    let result = (|| {
        let mut stream = connect(path, deadline)?;
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        stream.write_all(request.as_bytes())?;
        let mut reply = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            stream.set_read_timeout(Some(remaining(deadline)?))?;
            match stream.read(&mut chunk)? {
                0 => break,
                n if reply.len() + n <= 4 * 1024 * 1024 => reply.extend_from_slice(&chunk[..n]),
                _ => return Err(io::Error::other("oversized Hyprland response")),
            }
        }
        String::from_utf8(reply).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    })();
    match result {
        Ok(reply) => Some(reply),
        Err(err) => {
            tracing::debug!(path = %path.display(), %err, "hyprland query failed");
            None
        }
    }
}

/// Time left before `deadline`, or `TimedOut` (a zero timeout would mean "block forever").
pub(crate) fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "hyprland query timed out"))
}

/// Connects without blocking past `deadline`. `UnixStream::connect` has no timeout, and a
/// wedged compositor with a full accept backlog would block the daemon's event loop.
pub(crate) fn connect(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: sockaddr_un is plain old data; all-zero is a valid value.
    let mut addr: libc::sockaddr_un = unsafe { mem::zeroed() };
    if bytes.len() >= addr.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socket path too long",
        ));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, &src) in addr.sun_path.iter_mut().zip(bytes) {
        *dst = src as libc::c_char;
    }
    let len = (mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1) as libc::socklen_t;
    // SAFETY: the arguments select a non-blocking Unix stream socket.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a new socket that nothing else owns.
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    loop {
        // SAFETY: addr is initialised and len covers its family and NUL-terminated path.
        let rc = unsafe { libc::connect(stream.as_raw_fd(), (&raw const addr).cast(), len) };
        if rc == 0 {
            break;
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EISCONN) => break,
            // Backlog full (EAGAIN) or still connecting: wait a little and try again.
            Some(libc::EAGAIN | libc::EINPROGRESS | libc::EALREADY | libc::EINTR) => {
                let wait = remaining(deadline)?.min(Duration::from_millis(5));
                let mut pfd = libc::pollfd {
                    fd: stream.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: one valid pollfd that lives for the duration of the call.
                unsafe { libc::poll(&mut pfd, 1, wait.as_millis().max(1) as i32) };
            }
            _ => return Err(err),
        }
    }
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// The `name` of the monitor with `"focused": true` in `hyprctl -j monitors` output.
pub fn parse_focused(json: &str) -> Option<String> {
    let monitors: serde_json::Value = serde_json::from_str(json).ok()?;
    monitors
        .as_array()?
        .iter()
        .find(|m| m.get("focused").and_then(serde_json::Value::as_bool) == Some(true))?
        .get("name")?
        .as_str()
        .map(str::to_owned)
}

/// A monitor as `hyprctl -j monitors` describes it: what a `monitor =` rule needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub name: String,
    /// Mode size in pixels (before scale and transform).
    pub width: i64,
    pub height: i64,
    pub refresh_rate: f64,
    pub x: i64,
    pub y: i64,
    pub scale: f64,
    pub transform: i64,
}

/// Every enabled monitor, or `None` when not on Hyprland or the query fails.
pub fn monitors() -> Option<Vec<Monitor>> {
    parse_monitors(&query("j/monitors")?)
}

pub fn parse_monitors(json: &str) -> Option<Vec<Monitor>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let int = |m: &serde_json::Value, k: &str| m.get(k).and_then(serde_json::Value::as_i64);
    let float = |m: &serde_json::Value, k: &str| m.get(k).and_then(serde_json::Value::as_f64);
    value
        .as_array()?
        .iter()
        .filter(|m| m.get("disabled").and_then(serde_json::Value::as_bool) != Some(true))
        .map(|m| {
            Some(Monitor {
                name: m.get("name")?.as_str()?.to_owned(),
                width: int(m, "width")?,
                height: int(m, "height")?,
                refresh_rate: float(m, "refreshRate")?,
                x: int(m, "x")?,
                y: int(m, "y")?,
                scale: float(m, "scale")?,
                transform: int(m, "transform").unwrap_or(0),
            })
        })
        .collect()
}

/// How Hyprland's settings are written: in Lua now, in a format of their own before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settings {
    /// `hyprland.lua`
    Lua,
    /// `hyprland.conf`
    Conf,
}

impl Settings {
    /// Those of the running Hyprland. Only one that reads Lua also runs it. One that does not
    /// answer at all may just be busy.
    pub fn of_this() -> Self {
        match (0..3).find_map(|_| query("/eval return")) {
            Some(reply) if reply.trim() == "ok" => Self::Lua,
            _ => Self::Conf,
        }
    }

    pub fn file(self) -> &'static str {
        match self {
            Self::Lua => "hyprland.lua",
            Self::Conf => "hyprland.conf",
        }
    }

    /// The line that keeps the monitor's mode, scale and transform and moves it to `x`, `y` in
    /// logical pixels.
    pub fn monitor_rule(self, m: &Monitor, x: i32, y: i32) -> String {
        let mode = format!("{}x{}@{:.2}", m.width, m.height, m.refresh_rate);
        let scale = trim_float(m.scale);
        let turned = |written: &str| match m.transform {
            0 => String::new(),
            n => format!("{written}{n}"),
        };
        match self {
            Self::Lua => format!(
                "hl.monitor({{ output = {:?}, mode = \"{mode}\", position = \"{x}x{y}\", \
                 scale = {scale}{} }})",
                m.name,
                turned(", transform = ")
            ),
            Self::Conf => format!(
                "monitor = {},{mode},{x}x{y},{scale}{}",
                m.name,
                turned(",transform,")
            ),
        }
    }

    /// Applies such a line until Hyprland reads its settings again, or says why it did not.
    pub fn apply(self, rule: &str) -> Result<(), String> {
        let path = socket_path().ok_or("this is not Hyprland")?;
        self.apply_at(&path, rule)
    }

    fn apply_at(self, path: &Path, rule: &str) -> Result<(), String> {
        let request = match self {
            Self::Lua => format!("/eval {rule}"),
            Self::Conf => format!("/keyword {}", rule.replacen(" = ", " ", 1)),
        };
        // It may answer only after it has moved the monitor.
        let reply = query_at(path, &request, Instant::now() + 25 * TIMEOUT).ok_or("no answer")?;
        match reply.trim() {
            "ok" => Ok(()),
            complaint => Err(complaint.to_owned()),
        }
    }
}

fn trim_float(v: f64) -> String {
    let text = format!("{v:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub(crate) fn windows(path: &Path) -> Result<Vec<Window>, PlatformError> {
    let end = Instant::now() + TIMEOUT;
    let get = |request| {
        let reply =
            query_at(path, request, end).ok_or_else(|| wayland_error("Hyprland query failed"))?;
        serde_json::from_str::<Value>(&reply).map_err(wayland_error)
    };
    visible_windows(
        &get("j/clients")?,
        &get("j/monitors")?,
        &get("j/activewindow")?,
    )
}

fn visible_windows(
    clients: &Value,
    monitors: &Value,
    active: &Value,
) -> Result<Vec<Window>, PlatformError> {
    let monitors = monitors
        .as_array()
        .ok_or_else(|| wayland_error("invalid monitors"))?;
    let clients = clients
        .as_array()
        .ok_or_else(|| wayland_error("invalid clients"))?;
    let mut windows = Vec::new();
    for client in clients {
        if client["mapped"] != true || client["hidden"] == true {
            continue;
        }
        let workspace = &client["workspace"];
        let visible = |ws: &Value| {
            if let Some(id) = workspace["id"].as_i64() {
                return id != 0 && ws["id"] == id;
            }
            workspace["name"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && ws["name"] == s)
        };
        let Some(monitor) = monitors.iter().find(|m| {
            m["disabled"] != true
                && (visible(&m["activeWorkspace"]) || visible(&m["specialWorkspace"]))
        }) else {
            continue;
        };
        let Some(id) = client["address"].as_str() else {
            continue;
        };
        let Some(rect) = geometry([
            &client["at"][0],
            &client["at"][1],
            &client["size"][0],
            &client["size"][1],
        ]) else {
            continue;
        };
        let window = Window {
            id: id.into(),
            title: client["title"].as_str().unwrap_or_default().into(),
            app: client["class"].as_str().unwrap_or_default().into(),
            rect,
            output: monitor["name"].as_str().unwrap_or_default().into(),
            focused: active["address"] == id,
        };
        let rank = client["focusHistoryID"].as_u64().unwrap_or(u64::MAX);
        windows.push(((client["floating"] != true, rank), window));
    }
    windows.sort_by_key(|(order, _)| *order);
    Ok(windows.into_iter().map(|(_, w)| w).collect())
}

pub(crate) fn geometry(values: [&Value; 4]) -> Option<[f32; 4]> {
    let [x, y, w, h] = values.map(|v| v.as_i64().map(|n| n as f32));
    let rect = [x?, y?, w?, h?];
    (rect[2] > 0. && rect[3] > 0.).then_some(rect)
}

pub(crate) fn focus(path: &Path, id: &str) -> Result<(), PlatformError> {
    // The address is interpolated into a Lua expression on newer compositors.
    if !id.strip_prefix("0x").is_some_and(|s| {
        (1..=16).contains(&s.len())
            && s.bytes().all(|c| c.is_ascii_hexdigit())
            && s.bytes().any(|c| c != b'0')
    }) {
        return Err(wayland_error("invalid Hyprland window address"));
    }
    let end = Instant::now() + TIMEOUT;
    for command in [
        format!("/dispatch focuswindow address:{id}"),
        format!(r#"/dispatch hl.dsp.focus({{ window = "address:{id}" }})"#),
    ] {
        let reply = query_at(path, &command, end)
            .ok_or_else(|| wayland_error("Hyprland dispatch failed"))?;
        if reply.trim() == "ok" {
            return Ok(());
        }
    }
    Err(wayland_error("Hyprland rejected window focus"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = include_str!("../tests/fixtures/monitors.json");

    #[test]
    fn a_rule_keeps_mode_scale_and_transform_in_either_format() {
        let monitors = parse_monitors(SAMPLE).expect("monitors");
        assert!(monitors.len() >= 2, "{monitors:?}");
        let laptop = &monitors[0];
        assert_eq!(laptop.name, "eDP-1");
        assert_eq!(
            Settings::Conf.monitor_rule(laptop, 640, 1440),
            "monitor = eDP-1,1920x1080@60.10,640x1440,1"
        );
        assert_eq!(
            Settings::Lua.monitor_rule(laptop, 640, 1440),
            r#"hl.monitor({ output = "eDP-1", mode = "1920x1080@60.10", position = "640x1440", scale = 1 })"#
        );
        let turned = Monitor {
            scale: 1.25,
            transform: 1,
            ..laptop.clone()
        };
        assert_eq!(
            Settings::Conf.monitor_rule(&turned, 0, 0),
            "monitor = eDP-1,1920x1080@60.10,0x0,1.25,transform,1"
        );
        assert_eq!(
            Settings::Lua.monitor_rule(&turned, 0, 0),
            r#"hl.monitor({ output = "eDP-1", mode = "1920x1080@60.10", position = "0x0", scale = 1.25, transform = 1 })"#
        );
    }

    #[test]
    fn a_rule_is_applied_only_if_hyprland_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rules.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let answers = ["ok", "ok", "unknown request"];
            answers.map(|reply| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = [0; 200];
                let n = stream.read(&mut bytes).unwrap();
                stream.write_all(reply.as_bytes()).unwrap();
                String::from_utf8_lossy(&bytes[..n]).into_owned()
            })
        });
        let conf = "monitor = eDP-1,1920x1080@60.10,0x0,1";
        assert_eq!(Settings::Lua.apply_at(&path, "hl.monitor({})"), Ok(()));
        assert_eq!(Settings::Conf.apply_at(&path, conf), Ok(()));
        assert_eq!(
            Settings::Conf.apply_at(&path, conf),
            Err("unknown request".into())
        );
        assert_eq!(
            server.join().unwrap()[..2],
            [
                "/eval hl.monitor({})",
                "/keyword monitor eDP-1,1920x1080@60.10,0x0,1"
            ]
        );
    }

    #[test]
    fn finds_the_focused_monitor_in_a_captured_reply() {
        assert_eq!(parse_focused(SAMPLE).as_deref(), Some("HDMI-A-1"));
    }

    #[test]
    fn a_missing_socket_fails_fast_instead_of_blocking() {
        let start = Instant::now();
        let dir = std::env::temp_dir().join("handos-no-such-hyprland.sock");
        assert!(connect(&dir, Instant::now() + TIMEOUT).is_err());
        assert!(start.elapsed() < TIMEOUT);
    }

    #[test]
    fn a_live_socket_answers_within_the_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req = [0u8; 10];
            conn.read_exact(&mut req).unwrap();
            conn.write_all(b"[]").unwrap();
        });
        let mut stream = connect(&path, Instant::now() + TIMEOUT).unwrap();
        stream.write_all(b"j/monitors").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        server.join().unwrap();
        assert_eq!(reply, "[]");
    }

    #[test]
    fn anything_else_is_none() {
        assert_eq!(parse_focused("[]"), None);
        assert_eq!(parse_focused("not json"), None);
        assert_eq!(parse_focused(r#"[{"name":"DP-1","focused":false}]"#), None);
        assert_eq!(parse_focused(r#"{"name":"DP-1","focused":true}"#), None);
    }
    #[test]
    fn only_visible_windows_can_win_a_hit_test() {
        use serde_json::json;
        let monitors = json!([{"name":"a","activeWorkspace":{"id":1}},{"name":"b","activeWorkspace":{"id":2}}]);
        let mut clients = json!([]);
        for (i, (mapped, hidden, workspace, floating)) in [
            (true, false, 1, false),
            (true, false, 2, true),
            (false, false, 2, true),
            (true, true, 1, true),
            (true, false, 3, true),
            (true, false, 1, true),
        ]
        .into_iter()
        .enumerate()
        .rev()
        {
            clients.as_array_mut().unwrap().push(json!({
                "address":format!("0x{i}"),"mapped":mapped,"hidden":hidden,"workspace":{"id":workspace},
                "floating":floating,"focusHistoryID":i,"at":[-10,40],"size":[200,100],"class":"kitty"
            }));
        }
        let windows = visible_windows(&clients, &monitors, &json!({"address":"0x0"})).unwrap();
        assert_eq!(
            windows.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(),
            ["0x1", "0x5", "0x0"]
        );
        assert_eq!(windows[0].output, "b");
        assert!(windows[2].focused);
    }

    #[test]
    fn focus_checks_the_reply_and_falls_back_to_lua() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("focus.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert!(focus(&path, "0x1; exit").is_err());
        let server = std::thread::spawn(move || {
            for reply in ["unknown", "ok", "unknown", "denied"] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = [0; 200];
                let n = stream.read(&mut bytes).unwrap();
                let s = std::str::from_utf8(&bytes[..n]).unwrap();
                assert!(s.contains("address:0xa"));
                assert_eq!(s.contains("hl.dsp.focus"), reply != "unknown");
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        focus(&path, "0xa").unwrap();
        assert!(focus(&path, "0xa").is_err());
        server.join().unwrap();
    }
}

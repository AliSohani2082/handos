//! `handos layout`: arrange the monitors as they stand on the desk.
//!
//! A small terminal editor shows the screens as boxes on a plane at their real sizes; Tab picks
//! one, the arrows move it (edges snap, screens never overlap), `[` and `]` resize it. Every
//! change is mirrored on the monitors themselves (`layout.preview`): each shows its number and,
//! at each edge that touches another screen, an arrow naming it, so the arrangement can be
//! checked against the desk at a glance. Enter saves `layout.yaml`; the daemon then maps the
//! hand over the whole arrangement, and Hyprland's layout can be made to match.
#![allow(unsafe_code, reason = "libc termios calls for raw-mode terminal input")]

use std::{
    io::{self, BufRead, IsTerminal, Read, Write},
    process::Command,
};

use anyhow::{Context, Result, bail};
use handos::{
    layout::{Arrangement, Screen, Side, plausible_mm, size_from_diagonal},
    paths,
};
use handos_platform::{OutputId, OutputInfo, Rect};
use handos_platform_wayland::hyprland;
use serde_json::{Value, json};

use crate::client::Client;

/// Millimetres per arrow press, and with Shift.
const STEP_MM: f32 = 20.0;
const FINE_MM: f32 = 5.0;
/// Inches per `[` / `]`.
const SIZE_STEP: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    FineUp,
    FineDown,
    FineLeft,
    FineRight,
    Tab,
    BackTab,
    Enter,
    Backspace,
    Quit,
    Char(char),
    /// A left-button mouse event at a 1-based terminal cell.
    Mouse {
        col: usize,
        row: usize,
        kind: MouseKind,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Press,
    Drag,
    Release,
}

/// An SGR mouse report, `ESC [ < button ; col ; row (M | m)`, and its length.
fn parse_mouse(bytes: &[u8]) -> Option<(Option<Key>, usize)> {
    let rest = bytes.strip_prefix(b"\x1b[<")?;
    let end = rest.iter().position(|&b| b == b'M' || b == b'm')?;
    let fields: Vec<usize> = std::str::from_utf8(&rest[..end])
        .ok()?
        .split(';')
        .map(|f| f.parse().ok())
        .collect::<Option<_>>()?;
    let used = 3 + end + 1;
    let [button, col, row] = fields[..] else {
        return Some((None, used));
    };
    // Left button only; wheel and other buttons are ignored.
    if button & 0b0100_0011 != 0 {
        return Some((None, used));
    }
    let kind = if rest[end] == b'm' {
        MouseKind::Release
    } else if button & 32 != 0 {
        MouseKind::Drag
    } else {
        MouseKind::Press
    };
    Some((Some(Key::Mouse { col, row, kind }), used))
}

/// Decodes what one `read` from a raw terminal returned.
pub fn parse_keys(bytes: &[u8]) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if let Some((key, used)) = parse_mouse(rest) {
            keys.extend(key);
            i += used;
            continue;
        }
        let (key, used) = match rest {
            [0x1b, b'[', b'1', b';', b'2', c, ..] => (
                match c {
                    b'A' => Some(Key::FineUp),
                    b'B' => Some(Key::FineDown),
                    b'C' => Some(Key::FineRight),
                    b'D' => Some(Key::FineLeft),
                    _ => None,
                },
                6,
            ),
            [0x1b, b'[', c, ..] => (
                match c {
                    b'A' => Some(Key::Up),
                    b'B' => Some(Key::Down),
                    b'C' => Some(Key::Right),
                    b'D' => Some(Key::Left),
                    b'Z' => Some(Key::BackTab),
                    _ => None,
                },
                3,
            ),
            [0x1b] => (Some(Key::Quit), 1),
            [0x1b, ..] => (None, 2),
            [b'\t', ..] => (Some(Key::Tab), 1),
            [b'\r' | b'\n', ..] => (Some(Key::Enter), 1),
            [0x7f | 0x08, ..] => (Some(Key::Backspace), 1),
            [0x03 | b'q' | b'Q', ..] => (Some(Key::Quit), 1),
            [c, ..] if c.is_ascii_graphic() || *c == b' ' => (Some(Key::Char(*c as char)), 1),
            _ => (None, 1),
        };
        keys.extend(key);
        i += used;
    }
    keys
}

/// How the desk plane maps onto the character grid. Fitted with room around the screens so
/// they can be moved; held fixed while the mouse drags, so the map does not rescale under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Millimetres per column; a row is two columns tall.
    c: f32,
    l: f32,
    t: f32,
    cols: usize,
    rows: usize,
}

impl View {
    pub fn fit(arrangement: &Arrangement, cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(10), rows.max(5));
        let [l, t, r, b] = if arrangement.screens.is_empty() {
            [0.0, 0.0, 1.0, 1.0]
        } else {
            arrangement.bounds()
        };
        let (bw, bh) = ((r - l).max(1.0), (b - t).max(1.0));
        let c = (bw / (cols - 2) as f32).max(bh / ((rows - 2) as f32 * 2.0)) * 1.3;
        Self {
            c,
            l: (l + r) / 2.0 - c * cols as f32 / 2.0,
            t: (t + b) / 2.0 - c * rows as f32,
            cols,
            rows,
        }
    }

    /// The desk point (mm) at the centre of a grid cell.
    pub fn to_mm(self, col: usize, row: usize) -> [f32; 2] {
        [
            self.l + (col as f32 + 0.5) * self.c,
            self.t + (row as f32 + 0.5) * 2.0 * self.c,
        ]
    }

    fn col(&self, x: f32) -> i64 {
        ((x - self.l) / self.c).round() as i64
    }

    fn row(&self, y: f32) -> i64 {
        ((y - self.t) / (2.0 * self.c)).round() as i64
    }
}

/// The arrangement drawn into a `cols` × `rows` character grid; the selected screen with double
/// lines.
#[cfg(test)]
pub fn render(arrangement: &Arrangement, selected: usize, cols: usize, rows: usize) -> Vec<String> {
    render_in(arrangement, selected, &View::fit(arrangement, cols, rows))
}

pub fn render_in(arrangement: &Arrangement, selected: usize, view: &View) -> Vec<String> {
    let (cols, rows) = (view.cols, view.rows);
    let mut grid = vec![vec![' '; cols]; rows];
    // Draw the selected screen last, so its border wins where two touch.
    let mut order: Vec<usize> = (0..arrangement.screens.len()).collect();
    order.sort_by_key(|&i| i == selected);
    let clamp_c = |v: i64| v.clamp(0, cols as i64 - 1) as usize;
    let clamp_r = |v: i64| v.clamp(0, rows as i64 - 1) as usize;
    for i in order {
        let s = &arrangement.screens[i];
        let (x0, x1) = (view.col(s.x), view.col(s.right()) - 1);
        let (y0, y1) = (view.row(s.y), view.row(s.bottom()) - 1);
        if x1 < 0 || y1 < 0 || x0 >= cols as i64 || y0 >= rows as i64 {
            continue;
        }
        let (cx0, cy0) = (clamp_c(x0), clamp_r(y0));
        let cx1 = clamp_c(x1.max(x0 + 2));
        let cy1 = clamp_r(y1.max(y0 + 2));
        if cx1 <= cx0 || cy1 <= cy0 {
            continue;
        }
        let [h, v, tl, tr, bl, br] = if i == selected {
            ['═', '║', '╔', '╗', '╚', '╝']
        } else {
            ['─', '│', '┌', '┐', '└', '┘']
        };
        for y in [cy0, cy1] {
            grid[y][cx0..=cx1].fill(h);
        }
        for row in grid.iter_mut().take(cy1).skip(cy0 + 1) {
            row[cx0] = v;
            row[cx1] = v;
            for cell in row.iter_mut().take(cx1).skip(cx0 + 1) {
                *cell = ' ';
            }
        }
        grid[cy0][cx0] = tl;
        grid[cy0][cx1] = tr;
        grid[cy1][cx0] = bl;
        grid[cy1][cx1] = br;
        let inner = cx1.saturating_sub(cx0 + 1);
        let labels = [
            format!("{} {}", i + 1, s.name),
            format!("{:.1}\"", s.diagonal_inches()),
            format!("{:.0}x{:.0} mm", s.width, s.height),
        ];
        let room = cy1.saturating_sub(cy0 + 1);
        let first = cy0 + 1 + room.saturating_sub(labels.len()) / 2;
        for (k, label) in labels.iter().enumerate().take(room) {
            let text: Vec<char> = label.chars().take(inner).collect();
            let start = cx0 + 1 + (inner - text.len()) / 2;
            for (j, ch) in text.into_iter().enumerate() {
                grid[first + k][start + j] = ch;
            }
        }
    }
    grid.into_iter().map(|r| r.into_iter().collect()).collect()
}

/// A one-line description of where screen `i` is.
pub fn describe(arrangement: &Arrangement, i: usize) -> String {
    let s = &arrangement.screens[i];
    let touching: Vec<String> = arrangement
        .neighbours(i)
        .into_iter()
        .map(|(side, j)| format!("{} {}", arrangement.screens[j].name, side.word()))
        .collect();
    format!(
        "{} {}: {:.1}\" ({:.0}x{:.0} mm), {}",
        i + 1,
        s.name,
        s.diagonal_inches(),
        s.width,
        s.height,
        if touching.is_empty() {
            "touching no other screen".to_owned()
        } else {
            format!("touching {}", touching.join(", "))
        }
    )
}

/// Puts the terminal into raw mode on the alternate screen; restores it when dropped.
struct Raw {
    saved: libc::termios,
}

impl Raw {
    fn enter() -> io::Result<Self> {
        // SAFETY: zeroed is a valid termios to pass to tcgetattr, which fills it.
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: fd 0 is stdin; saved is writable.
        if unsafe { libc::tcgetattr(0, &mut saved) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = saved;
        // SAFETY: raw is a valid termios.
        unsafe { libc::cfmakeraw(&mut raw) };
        // Keep output post-processing so "\n" still returns the carriage.
        raw.c_oflag |= libc::OPOST;
        // SAFETY: fd 0 is stdin; raw is a valid termios.
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // Alternate screen, no cursor, and mouse reports (buttons and drags, SGR encoding).
        print!("\x1b[?1049h\x1b[?25l\x1b[?1002h\x1b[?1006h");
        io::stdout().flush()?;
        Ok(Self { saved })
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        print!("\x1b[?1006l\x1b[?1002l\x1b[?25h\x1b[?1049l");
        let _ = io::stdout().flush();
        // SAFETY: fd 0 is stdin; saved came from tcgetattr.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &self.saved) };
    }
}

fn terminal_size() -> (usize, usize) {
    // SAFETY: zeroed is a valid winsize for TIOCGWINSZ to fill.
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: fd 1 is stdout; ws is writable.
    let ok = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) } == 0;
    if ok && ws.ws_col > 0 && ws.ws_row > 0 {
        (ws.ws_col as usize, ws.ws_row as usize)
    } else {
        (80, 24)
    }
}

fn read_keys() -> io::Result<Vec<Key>> {
    let mut buf = [0u8; 64];
    let n = io::stdin().read(&mut buf)?;
    Ok(if n == 0 {
        vec![Key::Quit]
    } else {
        parse_keys(&buf[..n])
    })
}

/// Rows above the map: the title and the message.
const MAP_TOP: usize = 2;

/// Draws the editor; returns the view the map used (`view` while dragging, else fitted).
fn draw(
    arrangement: &Arrangement,
    selected: usize,
    message: &str,
    input: Option<&str>,
    view: Option<View>,
) -> View {
    let (cols, rows) = terminal_size();
    let view = view.unwrap_or_else(|| {
        View::fit(
            arrangement,
            cols.max(20),
            rows.saturating_sub(MAP_TOP + 5).max(5),
        )
    });
    let mut out = String::from("\x1b[H\x1b[2J");
    out.push_str("\x1b[1mhandOs: arrange the screens as they stand on your desk\x1b[0m\n");
    out.push_str(&format!("\x1b[33m{message}\x1b[0m\n"));
    for line in render_in(arrangement, selected, &view) {
        // Colour the selected screen's double lines.
        let coloured = line
            .chars()
            .map(|ch| match ch {
                '═' | '║' | '╔' | '╗' | '╚' | '╝' => format!("\x1b[32m{ch}\x1b[0m"),
                _ => ch.to_string(),
            })
            .collect::<String>();
        out.push_str(&coloured);
        out.push('\n');
    }
    out.push_str(&format!("{}\n", describe(arrangement, selected)));
    out.push_str(
        "\x1b[2mDrag a screen with the mouse · t/b/l/r: put it on top of/below/left/right of \
         the other · arrows: nudge (Shift: finer)\n\
         Tab or 1-9: pick a screen · [ ]: smaller/bigger · i: type its size · Enter: save · \
         q: quit\x1b[0m\n",
    );
    if let Some(input) = input {
        out.push_str(&format!(
            "Diagonal of {} in inches: {input}\x1b[?25h",
            arrangement.screens[selected].name
        ));
    }
    print!("{out}");
    let _ = io::stdout().flush();
    view
}

fn preview(client: &mut Client, arrangement: &Arrangement, selected: usize) -> Result<()> {
    let screens: Vec<Value> = arrangement
        .screens
        .iter()
        .map(|s| json!({"name": s.name, "x": s.x, "y": s.y, "width": s.width, "height": s.height}))
        .collect();
    client.call(
        "layout.preview",
        json!({ "screens": screens, "selected": arrangement.screens[selected].name }),
    )?;
    Ok(())
}

/// The connected outputs, from `status`.
pub fn outputs(client: &mut Client) -> Result<Vec<OutputInfo>> {
    let status = client.call("status", Value::Null)?;
    Ok(status["outputs"]
        .as_array()
        .map(|list| {
            list.iter()
                .enumerate()
                .map(|(i, o)| {
                    let int = |k: &str| o[k].as_i64().unwrap_or(0) as i32;
                    OutputInfo {
                        id: OutputId(i as u32 + 1),
                        name: o["name"].as_str().unwrap_or("?").to_owned(),
                        logical_rect: Rect {
                            x: int("x"),
                            y: int("y"),
                            width: int("width"),
                            height: int("height"),
                        },
                        scale: o["scale"].as_f64().unwrap_or(1.0),
                        physical_mm: [
                            o["physical_mm"][0].as_i64().unwrap_or(0) as i32,
                            o["physical_mm"][1].as_i64().unwrap_or(0) as i32,
                        ],
                    }
                })
                .collect()
        })
        .unwrap_or_default())
}

fn ask_diagonal(o: &OutputInfo) -> Result<f32> {
    loop {
        eprint!(
            "{} ({}x{}) does not report its size. Its diagonal in inches (e.g. 24): ",
            o.name, o.logical_rect.width, o.logical_rect.height
        );
        io::stderr().flush()?;
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line)? == 0 {
            bail!("no size given for {}", o.name);
        }
        match line.trim().trim_end_matches('"').parse::<f32>() {
            Ok(d) if (5.0..=120.0).contains(&d) => return Ok(d),
            _ => eprintln!("  a number between 5 and 120, please"),
        }
    }
}

/// The real sizes in mm: from the EDID when plausible, else asked.
fn sizes(outputs: &[OutputInfo]) -> Result<Vec<[f32; 2]>> {
    outputs
        .iter()
        .map(|o| {
            let logical = [o.logical_rect.width, o.logical_rect.height];
            if plausible_mm(o.physical_mm, logical) {
                Ok(o.physical_mm.map(|v| v as f32))
            } else {
                Ok(size_from_diagonal(ask_diagonal(o)?, logical))
            }
        })
        .collect()
}

/// Runs the editor on `client` (which may already hold a calibration session). Returns the
/// saved arrangement, or `None` if the user quit.
pub fn edit(client: &mut Client) -> Result<Option<Arrangement>> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("handos layout needs an interactive terminal");
    }
    let outputs = outputs(client)?;
    if outputs.len() < 2 {
        bail!(
            "{} screen(s) connected: there is nothing to arrange",
            outputs.len()
        );
    }
    let path = paths::layout_file().context("set HOME to locate layout.yaml")?;
    let saved = Arrangement::load(&path).ok().flatten();
    let mut arrangement = match saved {
        // Keep a saved arrangement if it covers every connected screen.
        Some(a) if outputs.iter().all(|o| a.find(&o.name).is_some()) => Arrangement::new(
            a.screens
                .into_iter()
                .filter(|s| outputs.iter().any(|o| o.name == s.name))
                .collect::<Vec<Screen>>(),
        ),
        _ => Arrangement::guess(&outputs, &sizes(&outputs)?),
    };
    let mut selected = 0;
    let mut message =
        String::from("The monitors show what this arrangement means. Move each to match the desk.");
    let mut typing: Option<String> = None;
    // While the mouse drags a screen: which one, where it was grabbed, and the frozen view.
    let mut drag: Option<(usize, [f32; 2], View)> = None;
    preview(client, &arrangement, selected)?;
    let raw = Raw::enter()?;
    let save = loop {
        let view = draw(
            &arrangement,
            selected,
            &message,
            typing.as_deref(),
            drag.map(|(_, _, v)| v),
        );
        let keys = read_keys()?;
        let mut changed = false;
        // Some(true): save; Some(false): quit.
        let mut outcome = None;
        for key in keys {
            if let Some(text) = &mut typing {
                match key {
                    Key::Enter => {
                        match text.trim().parse::<f32>() {
                            Ok(d) if (5.0..=120.0).contains(&d) => {
                                arrangement.resize(selected, d);
                                message = format!(
                                    "{} is now {d:.1}\"",
                                    arrangement.screens[selected].name
                                );
                                changed = true;
                            }
                            _ => message = "Type a diagonal between 5 and 120 inches".into(),
                        }
                        typing = None;
                    }
                    Key::Backspace => {
                        text.pop();
                    }
                    Key::Quit => typing = None,
                    Key::Char(c) if c.is_ascii_digit() || c == '.' => text.push(c),
                    _ => {}
                }
                continue;
            }
            let n = arrangement.screens.len();
            let (dx, dy) = match key {
                Key::Up => (0.0, -STEP_MM),
                Key::Down => (0.0, STEP_MM),
                Key::Left => (-STEP_MM, 0.0),
                Key::Right => (STEP_MM, 0.0),
                Key::FineUp => (0.0, -FINE_MM),
                Key::FineDown => (0.0, FINE_MM),
                Key::FineLeft => (-FINE_MM, 0.0),
                Key::FineRight => (FINE_MM, 0.0),
                Key::Tab => {
                    selected = (selected + 1) % n;
                    changed = true;
                    (0.0, 0.0)
                }
                Key::BackTab => {
                    selected = (selected + n - 1) % n;
                    changed = true;
                    (0.0, 0.0)
                }
                Key::Char(c @ '1'..='9') => {
                    let i = c as usize - '1' as usize;
                    if i < n {
                        selected = i;
                        changed = true;
                    }
                    (0.0, 0.0)
                }
                Key::Char('[') | Key::Char(']') => {
                    let d = arrangement.screens[selected].diagonal_inches();
                    let step = if key == Key::Char(']') {
                        SIZE_STEP
                    } else {
                        -SIZE_STEP
                    };
                    arrangement.resize(selected, d + step);
                    changed = true;
                    (0.0, 0.0)
                }
                Key::Mouse { col, row, kind } => {
                    let cell = (col.checked_sub(1), row.checked_sub(MAP_TOP + 1));
                    let at = match cell {
                        (Some(c), Some(r)) => Some(view.to_mm(c, r)),
                        _ => None,
                    };
                    match (kind, at) {
                        (MouseKind::Press, Some(p)) => {
                            if let Some(i) = arrangement.at(p) {
                                let s = &arrangement.screens[i];
                                drag = Some((i, [p[0] - s.x, p[1] - s.y], view));
                                selected = i;
                                message = format!("Moving {}", s.name);
                                changed = true;
                            }
                        }
                        (MouseKind::Drag, Some(p)) => {
                            if let Some((i, grab, _)) = drag {
                                let snapped =
                                    arrangement.drag_to(i, p[0] - grab[0], p[1] - grab[1]);
                                message = snapped.map_or_else(
                                    || format!("Moving {}", arrangement.screens[i].name),
                                    |name| format!("Lined up with {name}"),
                                );
                                changed = true;
                            }
                        }
                        (MouseKind::Release, _) if drag.take().is_some() => {
                            message = describe(&arrangement, selected);
                            changed = true;
                        }
                        _ => {}
                    }
                    (0.0, 0.0)
                }
                Key::Char(c @ ('t' | 'b' | 'l' | 'r')) => {
                    if let Some(j) = arrangement.nearest(selected) {
                        let side = match c {
                            't' => Side::Above,
                            'b' => Side::Below,
                            'l' => Side::Left,
                            _ => Side::Right,
                        };
                        arrangement.place(selected, side, j);
                        let relation = match side {
                            Side::Above => "above",
                            Side::Below => "below",
                            Side::Left => "left of",
                            Side::Right => "right of",
                        };
                        message = format!(
                            "{} is now {relation} {}",
                            arrangement.screens[selected].name, arrangement.screens[j].name
                        );
                        changed = true;
                    }
                    (0.0, 0.0)
                }
                Key::Char('i') => {
                    typing = Some(String::new());
                    (0.0, 0.0)
                }
                Key::Enter => {
                    if arrangement.overlaps() {
                        message = "Screens overlap; move them apart first".into();
                        (0.0, 0.0)
                    } else {
                        outcome = Some(true);
                        break;
                    }
                }
                Key::Quit => {
                    outcome = Some(false);
                    break;
                }
                _ => (0.0, 0.0),
            };
            if dx != 0.0 || dy != 0.0 {
                let snapped = arrangement.move_by(selected, dx, dy);
                message = match snapped {
                    Some(name) => format!("Lined up with {name}"),
                    None => String::new(),
                };
                changed = true;
            }
        }
        if changed {
            // Not while dragging: the view is frozen on these coordinates.
            if drag.is_none() {
                arrangement.normalise();
            }
            preview(client, &arrangement, selected)?;
        }
        if let Some(save) = outcome {
            break save;
        }
    };
    drop(raw);
    if !save {
        eprintln!("Not saved; nothing changed.");
        return Ok(None);
    }
    arrangement.normalise();
    arrangement
        .save(&path)
        .with_context(|| format!("write {}", path.display()))?;
    client.call("layout.reload", Value::Null)?;
    eprintln!("Saved {}", path.display());
    for i in 0..arrangement.screens.len() {
        eprintln!("  {}", describe(&arrangement, i));
    }
    eprintln!(
        "handOs now maps your hand over all screens as arranged (unless handos.yaml sets mapping.target)."
    );
    offer_hyprland(&arrangement, &outputs)?;
    Ok(Some(arrangement))
}

/// Shows the Hyprland monitor rules that make the *mouse* cross between screens the same way,
/// and applies them on request (until Hyprland reloads its configuration).
fn offer_hyprland(arrangement: &Arrangement, outputs: &[OutputInfo]) -> Result<()> {
    let Some(monitors) = hyprland::monitors() else {
        return Ok(());
    };
    let positions = arrangement.compositor_positions(outputs);
    let rules: Vec<String> = positions
        .iter()
        .filter_map(|(name, x, y)| {
            let m = monitors.iter().find(|m| &m.name == name)?;
            Some(hyprland::monitor_rule(m, *x, *y))
        })
        .collect();
    let unchanged = positions.iter().all(|(name, x, y)| {
        monitors
            .iter()
            .any(|m| &m.name == name && m.x == i64::from(*x) && m.y == i64::from(*y))
    });
    if rules.is_empty() || unchanged {
        return Ok(());
    }
    eprintln!(
        "
Hyprland still places the screens differently, so your mouse crosses between them          another way. These rules make it match:"
    );
    for rule in &rules {
        eprintln!("  monitor = {rule}");
    }
    eprint!("Apply them now (until Hyprland reloads its config)? [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    if !answer.trim().eq_ignore_ascii_case("y") {
        eprintln!("Left as is. Add the lines to hyprland.conf whenever you like.");
        return Ok(());
    }
    for rule in &rules {
        let status = Command::new("hyprctl")
            .args(["keyword", "monitor", rule])
            .status()
            .context("run hyprctl")?;
        if !status.success() {
            bail!("hyprctl keyword monitor {rule} failed");
        }
    }
    eprintln!("Applied. To keep it after a restart, put the lines above in hyprland.conf.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desk() -> Arrangement {
        let screen = |name: &str, x, y, width, height| Screen {
            name: name.into(),
            x,
            y,
            width,
            height,
        };
        Arrangement::new(vec![
            screen("HDMI-A-1", 0.0, 0.0, 597.0, 336.0),
            screen("eDP-1", 143.0, 336.0, 310.0, 174.0),
        ])
    }

    #[test]
    fn keys_decode_from_raw_terminal_bytes() {
        assert_eq!(
            parse_keys(b"\x1b[A\x1b[1;2C\t\x1b[Z]q"),
            [
                Key::Up,
                Key::FineRight,
                Key::Tab,
                Key::BackTab,
                Key::Char(']'),
                Key::Quit
            ]
        );
        assert_eq!(parse_keys(b"\x1b"), [Key::Quit]);
        assert_eq!(parse_keys(b"\r"), [Key::Enter]);
        assert_eq!(parse_keys(&[3]), [Key::Quit]);
        // SGR mouse: press at column 12, row 7; drag; release; wheel ignored.
        assert_eq!(
            parse_keys(b"\x1b[<0;12;7M\x1b[<32;14;8M\x1b[<0;14;8m\x1b[<64;1;1Mt"),
            [
                Key::Mouse {
                    col: 12,
                    row: 7,
                    kind: MouseKind::Press
                },
                Key::Mouse {
                    col: 14,
                    row: 8,
                    kind: MouseKind::Drag
                },
                Key::Mouse {
                    col: 14,
                    row: 8,
                    kind: MouseKind::Release
                },
                Key::Char('t'),
            ]
        );
    }

    #[test]
    fn the_map_shows_the_monitor_above_the_laptop() {
        let lines = render(&desk(), 1, 60, 20);
        assert_eq!(lines.len(), 20);
        assert!(lines.iter().all(|l| l.chars().count() == 60));
        let row_of = |needle: &str| lines.iter().position(|l| l.contains(needle));
        let monitor = row_of("HDMI-A-1").expect("monitor label");
        let laptop = row_of("eDP-1").expect("laptop label");
        assert!(monitor < laptop, "{lines:#?}");
        // The selected laptop is drawn with double lines, the monitor with single ones.
        assert!(lines.iter().any(|l| l.contains('╔')));
        assert!(lines.iter().any(|l| l.contains('┌')));
    }

    #[test]
    fn a_mouse_cell_maps_back_onto_the_screen_drawn_there() {
        let a = desk();
        let view = View::fit(&a, 60, 20);
        let lines = render_in(&a, 0, &view);
        let (row, line) = lines
            .iter()
            .enumerate()
            .find(|(_, l)| l.contains("eDP-1"))
            .expect("laptop drawn");
        let col = line.chars().position(|c| c == 'e').expect("label");
        assert_eq!(a.at(view.to_mm(col, row)), Some(1));
    }

    #[test]
    fn the_description_names_the_neighbours() {
        let text = describe(&desk(), 1);
        assert!(
            text.contains("eDP-1") && text.contains("HDMI-A-1 above"),
            "{text}"
        );
    }
}

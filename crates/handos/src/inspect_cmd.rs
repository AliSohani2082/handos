//! `handos inspect`: what the daemon sees and runs, redrawn in place a few times a second.

use std::{
    io::{self, IsTerminal as _, Write as _},
    process::ExitCode,
    time::Duration,
};

use anyhow::{Context, Result};
use calloop::{
    EventLoop,
    signals::{Signal, Signals},
};
use serde_json::{Value, json};

use crate::{
    client::Client,
    scripts_cmd::{clean, out},
};

/// States per second the daemon is asked for.
const HZ: u32 = 5;
/// How often the screen is brought up to date.
const TICK: Duration = Duration::from_millis(100);
/// When stdout is not a terminal there is no width to fit.
const PLAIN_COLUMNS: usize = 120;

pub fn run(as_json: bool) -> Result<ExitCode> {
    let mut client = Client::connect()?;
    if as_json || !io::stdout().is_terminal() {
        let state = client.call("inspect.get", json!({}))?;
        if as_json {
            out(serde_json::to_string_pretty(&state)?);
        } else {
            out(render(&state, PLAIN_COLUMNS, usize::MAX));
        }
        return Ok(ExitCode::SUCCESS);
    }
    live(&mut client)
}

/// Switches back to the normal screen with a visible cursor, however the view ends.
struct Screen;

impl Screen {
    fn enter() -> io::Result<Self> {
        let screen = Self;
        let mut stdout = io::stdout();
        stdout.write_all(b"\x1b[?1049h\x1b[?25l")?;
        stdout.flush()?;
        Ok(screen)
    }

    fn draw(text: &str) -> io::Result<()> {
        let mut stdout = io::stdout();
        // Home, then each line clears what was left of the last one; `J` clears below.
        write!(
            stdout,
            "\x1b[H{}\x1b[K\x1b[J",
            text.replace('\n', "\x1b[K\n")
        )?;
        stdout.flush()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = stdout.write_all(b"\x1b[?25h\x1b[?1049l");
        let _ = stdout.flush();
    }
}

fn live(client: &mut Client) -> Result<ExitCode> {
    // Signals are taken over before the screen is, so that Ctrl-C always gives it back.
    let mut events: EventLoop<bool> = EventLoop::try_new().context("create event loop")?;
    events
        .handle()
        .insert_source(
            Signals::new(&[Signal::SIGINT, Signal::SIGTERM, Signal::SIGHUP])?,
            |_, _, stop| *stop = true,
        )
        .map_err(|err| err.error)?;
    client.call("inspect.subscribe", json!({ "hz": HZ }))?;
    let _screen = Screen::enter()?;
    let mut state = client.call("inspect.get", json!({}))?;
    let mut shown = String::new();
    let mut stop = false;
    while !stop {
        let size = rustix::termios::tcgetwinsize(io::stdout()).ok();
        let columns = size.map_or(0, |s| usize::from(s.ws_col));
        let rows = size.map_or(0, |s| usize::from(s.ws_row));
        let text = render(
            &state,
            if columns == 0 { 80 } else { columns },
            if rows == 0 { 24 } else { rows },
        );
        if text != shown {
            if Screen::draw(&text).is_err() {
                break;
            }
            shown = text;
        }
        events.dispatch(TICK, &mut stop)?;
        // Notifications are only read while a reply is awaited.
        client.call_streaming(
            "mode.get",
            json!({}),
            Duration::from_secs(5),
            |method, params| {
                if method == "inspect" {
                    state = params.clone();
                }
            },
        )?;
    }
    Ok(ExitCode::SUCCESS)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn number(value: &Value, decimals: usize) -> String {
    value
        .as_f64()
        .map_or_else(|| "-".to_owned(), |n| format!("{n:.decimals$}"))
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// `index 0.20  middle 0.00`, from a map of numbers.
fn fingers(value: &Value) -> String {
    const ORDER: [&str; 5] = ["thumb", "index", "middle", "ring", "pinky"];
    ORDER
        .iter()
        .filter(|finger| value[**finger].is_number())
        .map(|finger| format!("{finger} {}", number(&value[*finger], 2)))
        .collect::<Vec<_>>()
        .join("  ")
}

/// The state as text of at most `columns` by `rows`. Any part of it may be missing.
fn render(state: &Value, columns: usize, rows: usize) -> String {
    let mut lines = vec![header(state)];
    let section = |lines: &mut Vec<String>, title: &str, body: Vec<String>| {
        if !body.is_empty() {
            lines.push(String::new());
            lines.push(title.to_owned());
            lines.extend(body.into_iter().map(|line| format!("  {line}")));
        }
    };

    let mut hands = Vec::new();
    for hand in list(&state["hands"]) {
        hands.push(format!(
            "{:5}  quality {}  palm {},{}  facing {}  roll {}",
            text(&hand["side"]),
            number(&hand["quality"], 2),
            number(&hand["palm"][0], 0),
            number(&hand["palm"][1], 0),
            number(&hand["facing"], 2),
            number(&hand["roll"], 2),
        ));
        for name in ["pinch", "extension"] {
            let values = fingers(&hand[name]);
            if !values.is_empty() {
                hands.push(format!("  {name:9}  {values}"));
            }
        }
    }
    section(&mut lines, "hands", hands);

    let triggers = list(&state["triggers"])
        .iter()
        .map(|trigger| {
            let mark = if trigger["active"] == true {
                '*'
            } else if trigger["live"] == false {
                '-'
            } else {
                ' '
            };
            format!(
                "{mark} {}  {}  [{}]  {}",
                number(&trigger["score"], 2),
                text(&trigger["trigger"]),
                text(&trigger["mode"]),
                text(&trigger["place"]),
            )
        })
        .collect();
    section(&mut lines, "triggers (* active, - not live)", triggers);

    let claims = list(&state["claims"])
        .iter()
        .map(|claim| format!("{}  {}", text(&claim["resource"]), text(&claim["owner"])))
        .collect();
    section(&mut lines, "claims", claims);

    let scripts = &state["scripts"];
    let processes = list(&scripts["processes"])
        .iter()
        .map(|process| {
            format!(
                "{}  {}  {}  {} s",
                process["id"],
                text(&process["name"]),
                text(&process["state"]),
                number(&process["seconds"], 1),
            )
        })
        .collect();
    section(&mut lines, "processes", processes);

    let packages = list(&scripts["packages"])
        .iter()
        .map(|package| {
            let mut line = format!(
                "{}  {} turns  {} ms in all  longest {} ms  {} slow",
                text(&package["name"]),
                package["turns"].as_u64().unwrap_or(0),
                number(&package["total_ms"], 1),
                number(&package["longest_ms"], 2),
                package["slow"].as_u64().unwrap_or(0),
            );
            let denied: Vec<&str> = list(&package["denied"]).iter().map(text).collect();
            if !denied.is_empty() {
                line.push_str(&format!("  denied: {}", denied.join(", ")));
            }
            line
        })
        .collect();
    section(&mut lines, "packages", packages);

    if lines.len() > rows {
        let hidden = lines.len() - rows.saturating_sub(1);
        lines.truncate(rows.saturating_sub(1));
        lines.push(format!("… {hidden} more lines"));
        lines.truncate(rows);
    }
    lines
        .iter()
        // A name with a line break would shift every row below it.
        .map(|line| {
            clean(&line.replace(['\n', '\t'], " "))
                .chars()
                .take(columns)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn header(state: &Value) -> String {
    let tracker = &state["tracker"];
    let frame = &state["frame_ms"];
    let mut parts = vec![
        format!("mode {}", text(&state["mode"])),
        format!("generation {}", number(&state["generation"], 0)),
        format!(
            "tracker {} {} fps, {} ms",
            text(&tracker["state"]),
            number(&tracker["fps"], 0),
            number(&tracker["infer_ms"], 1),
        ),
        format!(
            "frame: host {} ms, draw {} ms",
            number(&frame["host"], 2),
            number(&frame["draw"], 2),
        ),
    ];
    for flag in ["asleep", "preview"] {
        if state[flag] == true {
            parts.push(flag.to_uppercase());
        }
    }
    parts.join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Value {
        json!({
            "mode": "default", "asleep": true, "generation": 3, "preview": false,
            "tracker": {"state": "running", "fps": 29.6, "infer_ms": 12.34},
            "frame_ms": {"host": 0.4, "draw": null},
            "hands": [{"side": "right", "quality": 0.98, "palm": [960.0, 540.0],
                       "pinch": {"index": 0.2}, "extension": {}}],
            "triggers": [{"trigger": "pinch", "place": "init.luau:3", "mode": "default",
                          "score": 0.9, "active": true, "live": true}],
            "claims": [{"resource": "hand:right", "owner": "five_words"}],
            "scripts": {
                "processes": [{"id": 12, "name": "five_words\u{1b}[2J", "state": null,
                               "seconds": 3.25}],
                "packages": [{"name": "init", "turns": 4, "denied": ["net:a.com"]}],
            },
        })
    }

    #[test]
    fn every_part_of_the_state_is_shown() {
        let shown = render(&state(), 200, 100);
        for part in [
            "mode default | generation 3 | tracker running 30 fps, 12.3 ms",
            "draw - ms | ASLEEP",
            "right  quality 0.98  palm 960,540  facing -",
            "pinch      index 0.20",
            "* 0.90  pinch  [default]  init.luau:3",
            "hand:right  five_words",
            "12  five_words?[2J",
            "denied: net:a.com",
        ] {
            assert!(shown.contains(part), "{part:?} is missing from\n{shown}");
        }
        assert!(!shown.contains('\u{1b}'));
    }

    #[test]
    fn the_view_fits_the_window_and_survives_an_empty_state() {
        let shown = render(&state(), 10, 4);
        assert_eq!(shown.lines().count(), 4);
        assert!(
            shown.lines().all(|line| line.chars().count() <= 10),
            "{shown}"
        );
        assert!(
            shown
                .lines()
                .last()
                .is_some_and(|line| line.starts_with('…')),
            "{shown}"
        );
        for empty in [Value::Null, json!({}), json!({"hands": "no", "scripts": 3})] {
            assert_eq!(render(&empty, 80, 24).lines().count(), 1);
        }
        assert_eq!(render(&state(), 80, 0), "");
    }
}

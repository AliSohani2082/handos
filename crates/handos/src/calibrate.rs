//! `handos calibrate` (Task D7): the hands-free calibration, driven from the terminal.
//!
//! The keyboard is only used before the hands go up: to pick the screen. Then the daemon runs
//! the steps on that screen (`calibrate.run`): markers show where to move, a ring fills while
//! the hand holds still, and each step advances by itself. This side mirrors the progress as
//! text. Ctrl-C closes the connection, which cancels the calibration and gives the pointer back.

use std::{
    io::{self, BufRead, IsTerminal, Write},
    time::Duration,
};

use anyhow::{Result, bail};
use handos::settings::Settings;
use serde_json::{Value, json};

use crate::client::Client;

/// Per read: progress notifications arrive at least on every step and status change, and the
/// daemon gives up after five minutes.
const RUN_TIMEOUT: Duration = Duration::from_secs(330);

struct Output {
    number: u64,
    name: String,
    width: i64,
    height: i64,
    focused: bool,
}

fn outputs(identified: &Value) -> Vec<Output> {
    identified["outputs"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|o| Output {
                    number: o["number"].as_u64().unwrap_or(0),
                    name: o["name"].as_str().unwrap_or("?").to_owned(),
                    width: o["width"].as_i64().unwrap_or(0),
                    height: o["height"].as_i64().unwrap_or(0),
                    focused: o["focused"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `calibrate.run`'s output for every screen as arranged.
const ALL: &str = "*";

/// Asks which screen to calibrate on; each screen shows its number meanwhile. With more than
/// one, "a" calibrates across all of them as arranged on the desk.
fn choose(outputs: &[Output]) -> Result<Option<String>> {
    let default = outputs
        .iter()
        .find(|o| o.focused)
        .or_else(|| outputs.first());
    let Some(default) = default else {
        return Ok(None); // headless: nothing to draw on
    };
    if outputs.len() == 1 || !io::stdin().is_terminal() {
        return Ok(Some(default.name.clone()));
    }
    eprintln!("Each screen now shows its number. Which one should show the calibration?");
    for o in outputs {
        eprintln!(
            "  {}) {:<10} {}x{}{}",
            o.number,
            o.name,
            o.width,
            o.height,
            if o.focused { "  (focused)" } else { "" }
        );
    }
    eprintln!("  a) all screens, as they stand on the desk (move the hand from one to the next)");
    loop {
        eprint!("Screen [{}]: ", default.number);
        io::stderr().flush()?;
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line)? == 0 {
            return Ok(Some(default.name.clone()));
        }
        let answer = line.trim();
        if answer.is_empty() {
            return Ok(Some(default.name.clone()));
        }
        if answer.eq_ignore_ascii_case("a") || answer.eq_ignore_ascii_case("all") {
            return Ok(Some(ALL.to_owned()));
        }
        let pick = outputs
            .iter()
            .find(|o| answer.parse() == Ok(o.number) || answer.eq_ignore_ascii_case(&o.name));
        match pick {
            Some(o) => return Ok(Some(o.name.clone())),
            None => eprintln!(
                "  type a number from the list, or a name such as {}",
                default.name
            ),
        }
    }
}

fn progress(method: &str, params: &Value) {
    if method != "calibrate.progress" {
        return;
    }
    match params["event"].as_str() {
        Some("step") => eprintln!(
            "\nStep {} of {}: {}",
            params["index"].as_u64().unwrap_or(0) + 1,
            params["total"].as_u64().unwrap_or(7),
            params["instruction"].as_str().unwrap_or("")
        ),
        Some("status") => eprintln!("  · {}", params["status"].as_str().unwrap_or("")),
        Some("captured") => eprintln!(
            "  ✓ {} = {:.3} (± {:.3})",
            params["step"].as_str().unwrap_or("?"),
            params["value"].as_f64().unwrap_or(f64::NAN),
            params["stddev"].as_f64().unwrap_or(f64::NAN)
        ),
        Some("retry") => eprintln!(
            "\n  ! {}; repeating those steps",
            params["reason"].as_str().unwrap_or("")
        ),
        _ => {}
    }
}

pub fn run(settings: &Settings, seconds: f64, output: Option<String>) -> Result<()> {
    if !(0.1..=10.0).contains(&seconds) {
        bail!("--seconds must be within 0.1..10");
    }
    if settings.mapping.hand_box.is_some() {
        eprintln!(
            "note: handos.yaml sets mapping.box, which wins over the calibrated box \
             (the calibrated pinch still applies); remove it to use the new box"
        );
    }
    let mut client = Client::connect()?;
    let identified = client.call("calibrate.identify", Value::Null)?;
    let listed = outputs(&identified);
    let output = match output {
        Some(all) if all.eq_ignore_ascii_case("all") => Some(ALL.to_owned()),
        Some(name) => {
            if !listed.is_empty() && !listed.iter().any(|o| o.name == name) {
                let names: Vec<&str> = listed.iter().map(|o| o.name.as_str()).collect();
                bail!("no output named {name}; outputs: {}", names.join(", "));
            }
            Some(name)
        }
        None => choose(&listed)?,
    };
    if output.as_deref() == Some(ALL) {
        let status = client.call("status", Value::Null)?;
        if status["layout"]["screens"].is_null() {
            eprintln!(
                "\nFirst, tell handOs where the screens stand on your desk. The editor opens now."
            );
            if crate::layout_cmd::edit(&mut client)?.is_none() {
                bail!(
                    "no arrangement saved; calibrate on one screen, or run `handos layout` first"
                );
            }
        }
    }
    eprintln!(
        "\nCalibrating{}. Put the keyboard aside and follow the screen: \
         each step moves on by itself once your hand holds still. Ctrl-C cancels.",
        match output.as_deref() {
            Some(ALL) => " across all screens".to_owned(),
            Some(o) => format!(" on {o}"),
            None => String::new(),
        }
    );
    let result = client.call_streaming(
        "calibrate.run",
        json!({ "output": output, "seconds": seconds }),
        RUN_TIMEOUT,
        progress,
    )?;
    let applied = &result["applied"];
    let b = &applied["box"]["value"];
    let num = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
    eprintln!(
        "\nSaved {}\n  box [{:.2}, {:.2}]–[{:.2}, {:.2}] (in use: {})\n  pinch open {:.2} hu, closed {:.2} hu",
        result["path"].as_str().unwrap_or("calibration.yaml"),
        num(&b[0][0]),
        num(&b[0][1]),
        num(&b[1][0]),
        num(&b[1][1]),
        applied["box"]["source"].as_str().unwrap_or("?"),
        num(&applied["pinch"]["open_hu"]),
        num(&applied["pinch"]["closed_hu"]),
    );
    Ok(())
}

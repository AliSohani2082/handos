//! The figure in `tools/recorder` moves exactly like the hands the tests perform with.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::process::Command;

use common::repository;
use handos_host::scenario::Scenario;

/// Every tenth of a second of every choreography, as `figure.js` sees it at two speeds.
const PRINT: &str = r#"
    import { readFileSync, readdirSync } from "node:fs";
    const [figure, folder] = process.argv.slice(1);
    const { hands, seconds, slowed } = await import(figure);
    const out = [];
    for (const file of readdirSync(folder).filter((name) => name.endsWith(".json"))) {
        const scenario = JSON.parse(readFileSync(`${folder}/${file}`));
        for (const speed of [1, 0.4]) {
            const shown = slowed(scenario, speed);
            const moments = Array.from({ length: Math.ceil(seconds(shown) * 10) + 1 }, (_, i) => {
                // Not at the very moment of a key, where rounding would decide.
                const { left, right } = hands(shown, i / 10 + 0.004);
                return [left?.points ?? null, right?.points ?? null];
            });
            out.push([file, speed, moments]);
        }
    }
    console.log(JSON.stringify(out));
"#;

#[test]
fn the_recorders_figure_moves_like_the_choreography() {
    let node = Command::new("node")
        .args(["--input-type=module", "--eval", PRINT, "--"])
        .arg(
            repository("tools/recorder/web/figure.js")
                .canonicalize()
                .unwrap(),
        )
        .arg(repository("scenarios").canonicalize().unwrap())
        .output();
    let Ok(node) = node else {
        println!("skipped: there is no node");
        return;
    };
    assert!(
        node.status.success(),
        "{}",
        String::from_utf8_lossy(&node.stderr)
    );
    type Hand = Option<Vec<[f32; 3]>>;
    let figure: Vec<(String, f32, Vec<[Hand; 2]>)> = serde_json::from_slice(&node.stdout).unwrap();
    assert!(figure.len() >= 14, "{}", figure.len());
    for (file, speed, moments) in figure {
        let json = std::fs::read_to_string(repository("scenarios").join(&file)).unwrap();
        let scenario = Scenario::parse(&json).unwrap().slowed(speed);
        for (i, figure) in moments.into_iter().enumerate() {
            let t = i as f32 / 10.0 + 0.004;
            let frame = scenario.frame(t, 0, 0);
            for (role, figure) in figure.into_iter().enumerate() {
                let hand = frame
                    .hands
                    .iter()
                    .find(|hand| hand.handedness as usize == role);
                assert_eq!(
                    hand.is_some(),
                    figure.is_some(),
                    "{file} at {t} s, speed {speed}"
                );
                for (a, b) in hand
                    .iter()
                    .flat_map(|hand| hand.landmarks)
                    .zip(figure.into_iter().flatten())
                {
                    // The tracker's picture is not mirrored.
                    let off = (1.0 - a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
                    assert!(
                        off < 1e-3,
                        "{file} at {t} s, speed {speed}: {a:?} and {b:?}"
                    );
                }
            }
        }
    }
}

//! 50 real clicks and what the engine makes of them.

#![allow(clippy::expect_used, reason = "trace fixtures must be present")]

use std::{fs::File, io::BufReader, path::Path};

use handos_gesture::engine::Engine;
use handos_hands::{Conditioner, features::PinchModel};
use handos_model::{
    Finger, HandView, Id, Owner, Role, Snapshot, Trigger,
    event::Phase,
    trigger::{Hold, Listen, Scope},
};
use handos_proto::{MSG_FRAME, decode_frame, trace::TraceReader};

/// The hand-written pointer of milestone 1 caught 49 of the 50 with 2 presses elsewhere, 24 of them
/// as taps of up to 0.3 s with 1 elsewhere. A pinch is noticed sooner now and so lasts longer.
#[test]
fn the_index_pinch_family_catches_the_recorded_clicks() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../traces");
    let file = File::open(dir.join("click-good.htrace")).expect("open trace");
    let mut trace = TraceReader::new(BufReader::new(file)).expect("read header");
    let labels: serde_json::Value =
        serde_json::from_reader(File::open(dir.join("click-good.reps.json")).expect("open labels"))
            .expect("read labels");
    let windows: Vec<_> = labels["reps"]
        .as_array()
        .expect("windows")
        .iter()
        .map(|w| w["start_us"].as_u64().expect("start")..=w["end_us"].as_u64().expect("end"))
        .collect();

    let mut engine = Engine::default();
    let pinch = Trigger::pinch(Role::Right, Finger::Index);
    let hold = Trigger {
        hold: Some(Hold {
            seconds: 0.4,
            or_move: Some(0.3),
            still: None,
            ring: false,
        }),
        ..pinch.clone()
    };
    const TAP: Id = Id(10);
    for (id, trigger) in [(TAP, pinch.with_tap(0.4)), (Id(11), hold)] {
        engine.listen(Listen {
            id,
            trigger,
            owner: Owner::Host,
            scope: Scope::Wait,
        });
    }
    let mut conditioner = Conditioner::default();
    let mut world = Snapshot::default();
    let mut packet = vec![];
    let mut events = vec![];
    // Presses of either kind, then taps alone.
    let mut hits = [vec![false; windows.len()], vec![false; windows.len()]];
    let mut elsewhere = [0; 2];
    while trace.read_packet(&mut packet).expect("read packet") {
        if packet.first() != Some(&MSG_FRAME) {
            continue;
        }
        let frame = decode_frame(&packet).expect("frame");
        let t = frame.t_capture_us;
        world.t_us = t;
        world.seq += 1;
        let hand = conditioner.update(&frame, t).get(Role::Right);
        world.hands[1] = hand.map(|h| {
            HandView::new(
                h,
                &h.image,
                &|p| [p[0] * 1600.0, p[1] * 1200.0],
                [0.0; 2],
                &PinchModel::DEFAULT,
            )
        });
        events.clear();
        engine.update(&world, t, &mut |_| true, &mut events);
        let pressed = |phase: Phase| matches!(phase, Phase::Fired | Phase::Began);
        let press = events.iter().any(|e| pressed(e.phase));
        let tap = events.iter().any(|e| e.id == TAP && pressed(e.phase));
        for (i, fired) in [press, tap].into_iter().enumerate() {
            if !fired {
                continue;
            }
            match windows.iter().position(|w| w.contains(&t)) {
                Some(w) if !hits[i][w] => hits[i][w] = true,
                _ => elsewhere[i] += 1,
            }
        }
    }
    let hits = hits.map(|windows| windows.iter().filter(|&&hit| hit).count());
    println!("presses and taps: {hits:?} of 50, elsewhere {elsewhere:?}");
    assert!(hits[0] >= 49 && elsewhere[0] <= 2, "{hits:?} {elsewhere:?}");
    assert!(hits[1] >= 24 && elsewhere[1] <= 1, "{hits:?} {elsewhere:?}");
}

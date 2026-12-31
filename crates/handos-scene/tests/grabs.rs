//! Hover, tether, carry and drop, with hands that do what people do.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::*;
use handos_hands::features::Finger;
use handos_model::{
    HostEvent, Id, P2, Role,
    command::Accepts,
    event::{GrabPhase, Phase, TargetPhase},
    item::{Hit, Kind, Prop},
    trigger::{HandSel, Region},
};
use handos_render::Prim;

const OPEN: f32 = 0.8;
const SHUT: f32 = 0.1;
const LEFT: HandSel = HandSel::Left;

/// A word above the right index fingertip that the left hand can pluck.
fn word(stage: &mut Stage) -> Id {
    stage.open(Role::Right, [1100.0, 700.0]);
    let item = stage.item(
        1000,
        Kind::Text,
        vec![
            Prop::Text("word".into()),
            Prop::At(tip(Role::Right, Finger::Index)),
            offset(0.0, -28.0),
            Prop::Tags(vec!["word".into()]),
        ],
    );
    stage.grab(2000, item, LEFT, true);
    stage.frame();
    item
}

fn moved(p: P2, x: f32, y: f32) -> P2 {
    [p[0] + x, p[1] + y]
}

fn bands(prims: &[Prim]) -> Vec<f32> {
    prims
        .iter()
        .filter_map(|prim| match prim {
            Prim::Band { waist, .. } => Some(*waist),
            _ => None,
        })
        .collect()
}

#[test]
fn a_word_is_plucked_carried_and_dropped_on_a_target() {
    let mut stage = Stage::default();
    let item = word(&mut stage);
    let start = stage.at(item);
    let bin = stage.target(
        3000,
        Region::Rect([200.0, 500.0, 200.0, 200.0]),
        Accepts::Tags(vec!["other".into(), "word".into()]),
    );
    assert!(stage.heard().is_empty());

    stage.pinch(Role::Left, moved(start, 0.0, -5.0), OPEN);
    stage.frame();
    assert_eq!(stage.heard(), [said(GrabPhase::Hover(true))]);
    let glowing = |prims: &[Prim]| prims.iter().any(|p| matches!(p, Prim::Rect(_)));
    assert!(glowing(&stage.draw()));

    stage.pinch(Role::Left, start, SHUT);
    stage.frame();
    assert_eq!(
        stage.heard(),
        [said(GrabPhase::Hover(false)), said(GrabPhase::Grabbed)]
    );
    close(stage.at(item), start);
    assert_eq!(stage.view(item).held, Some(Role::Left));
    assert!(!glowing(&stage.draw()));

    // Half a hand unit: it stretches and follows a third of the way.
    let hu = stage.hu(Role::Left);
    stage.frame();
    let calm = bands(&stage.draw())[0];
    for step in 1..=5 {
        stage.pinch(Role::Left, moved(start, -0.1 * hu * step as f32, 0.0), SHUT);
        stage.frame();
    }
    assert!((stage.at(item)[0] - (start[0] - 0.175 * hu)).abs() < 1.0);
    assert!(bands(&stage.draw())[0] > calm);
    assert!(stage.heard().is_empty());

    let mut before = stage.at(item);
    for step in 6..=14 {
        stage.pinch(Role::Left, moved(start, -0.1 * hu * step as f32, 0.0), SHUT);
        stage.frame();
        assert!(gap(before, stage.at(item)) < 0.6 * hu, "it jumped");
        before = stage.at(item);
    }
    assert_eq!(stage.heard(), [said(GrabPhase::Detached)]);
    stage.frames(8);
    let pinch = stage
        .world
        .hand(Role::Left)
        .unwrap()
        .pinch_point(Finger::Index);
    close(stage.at(item), pinch);
    assert!(bands(&stage.draw()).is_empty());

    // It no longer needs the finger it came from.
    stage.lose(Role::Right);
    for x in [600.0, 450.0, 300.0] {
        stage.pinch(Role::Left, [x, 600.0], SHUT);
        stage.frame();
        close(stage.at(item), [x, 600.0]);
    }
    assert_eq!(stage.heard(), [Said::Target(bin, TargetPhase::Enter)]);
    assert!(glowing(&stage.draw()), "the target lights up");
    stage.pinch(Role::Left, [300.0, 600.0], OPEN);
    stage.frame();
    assert_eq!(
        stage.heard(),
        [
            Said::Target(bin, TargetPhase::Drop),
            Said::Grab(GrabPhase::Dropped, Some(bin)),
        ]
    );
    let dropped = stage.at(item);
    assert_eq!(stage.view(item).held, None);
    stage.pinch(Role::Left, [900.0, 300.0], OPEN);
    stage.frames(5);
    close(stage.at(item), dropped);
}

#[test]
fn a_word_comes_off_whichever_way_it_is_pulled() {
    let mut stage = Stage::default();
    let item = word(&mut stage);
    let start = stage.at(item);
    let hu = stage.hu(Role::Right);
    // Taken at its right end and pulled past the finger to the left.
    stage.pinch(Role::Left, moved(start, 0.35 * hu, 0.0), SHUT);
    stage.frame();
    assert_eq!(stage.heard(), [said(GrabPhase::Grabbed)]);
    for step in 1..=11 {
        let x = (0.35 - 0.1 * step as f32) * hu;
        stage.pinch(Role::Left, moved(start, x, 0.0), SHUT);
        stage.frame();
    }
    assert_eq!(stage.heard(), [said(GrabPhase::Detached)]);
}

#[test]
fn a_tether_let_go_too_early_springs_back() {
    let mut stage = Stage::default();
    let item = word(&mut stage);
    let start = stage.at(item);
    let hu = stage.hu(Role::Right);
    stage.pinch(Role::Left, start, SHUT);
    stage.frame();
    for step in 1..=4 {
        stage.pinch(
            Role::Left,
            moved(start, -0.12 * hu * step as f32, 0.0),
            SHUT,
        );
        stage.frame();
    }
    stage.heard();
    stage.pinch(Role::Left, moved(start, -0.48 * hu, 0.0), OPEN);
    stage.frame();
    assert_eq!(stage.heard(), [said(GrabPhase::Cancelled)]);
    stage.wait(0.05);
    let on_the_way = gap(stage.at(item), start);
    assert!(on_the_way > 1.0, "{on_the_way}");
    assert!(stage.scene.animating());
    assert_eq!(bands(&stage.draw()).len(), 1);
    stage.wait(1.5);
    close(stage.at(item), start);
    assert!(bands(&stage.draw()).is_empty());
    assert!(!stage.scene.animating());
}

#[test]
fn moving_both_hands_together_is_not_a_pull_but_a_quick_one_is_enough() {
    let mut stage = Stage::default();
    let item = word(&mut stage);
    let start = stage.at(item);
    let hu = stage.hu(Role::Right);
    stage.pinch(Role::Left, start, SHUT);
    stage.frame();
    for step in 1..=20 {
        let x = -0.3 * hu * step as f32;
        stage.open(Role::Right, [1100.0 + x, 700.0]);
        stage.pinch(Role::Left, moved(start, x, 0.0), SHUT);
        stage.frame();
    }
    assert!(!stage.heard().contains(&said(GrabPhase::Detached)));
    // 0.4 hand units in one frame of 33 ms are 12 per second.
    stage.pinch(Role::Left, moved(start, -6.4 * hu, 0.0), SHUT);
    stage.frame();
    assert_eq!(stage.heard(), [said(GrabPhase::Detached)]);
}

#[test]
fn a_finger_is_as_near_as_it_looks_in_the_camera_picture() {
    let mut stage = Stage::default();
    let item = word(&mut stage);
    let start = stage.at(item);
    stage.pinch(Role::Left, moved(start, 0.0, 28.0), OPEN);
    // The screen mapping spreads the hands two hand units apart; the picture still has them
    // touching.
    let hu = stage.hu(Role::Left);
    for p in &mut stage.world.hands[0].as_mut().unwrap().joints {
        p[0] -= 2.0 * hu;
    }
    stage.frame();
    assert_eq!(stage.heard(), [said(GrabPhase::Hover(true))]);
    // An item that hangs on nothing is where it is drawn.
    stage
        .scene
        .set(item, vec![Prop::At(fixed(start[0], start[1]))]);
    stage.frame();
    assert_eq!(stage.heard(), [said(GrabPhase::Hover(false))]);
}

/// A box at (800, 600) that is carried as soon as it is grabbed.
fn block(stage: &mut Stage) -> Id {
    let item = stage.block(1000, fixed(800.0, 600.0));
    stage.grab(2000, item, HandSel::Any, false);
    stage.frame();
    item
}

#[test]
fn a_placed_item_keeps_its_offset_to_the_pinch() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    stage.pinch(Role::Right, [820.0, 610.0], SHUT);
    stage.frame();
    close(stage.at(item), [800.0, 600.0]);
    stage.pinch(Role::Right, [920.0, 710.0], SHUT);
    stage.frame();
    close(stage.at(item), [900.0, 700.0]);
    stage.pinch(Role::Right, [920.0, 710.0], OPEN);
    stage.frame();
    assert_eq!(
        stage.heard(),
        [said(GrabPhase::Grabbed), said(GrabPhase::Dropped)]
    );
    // It can be taken again.
    stage.pinch(Role::Right, [920.0, 710.0], SHUT);
    stage.frame();
    assert_eq!(stage.view(item).held, Some(Role::Right));
}

#[test]
fn a_held_item_waits_for_a_lost_hand() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    stage.pinch(Role::Right, [800.0, 600.0], SHUT);
    stage.frame();
    stage.pinch(Role::Right, [900.0, 600.0], SHUT);
    stage.coast(Role::Right);
    stage.frame();
    close(stage.at(item), [800.0, 600.0]);
    stage.lose(Role::Right);
    stage.frames(3);
    close(stage.at(item), [800.0, 600.0]);
    assert_eq!(stage.view(item).held, Some(Role::Right));
    // It comes back elsewhere, still closed: the item catches up without a jump.
    stage.pinch(Role::Right, [1000.0, 600.0], SHUT);
    stage.frame();
    close(stage.at(item), [800.0, 600.0]);
    stage.frame();
    let [x, _] = stage.at(item);
    assert!(x > 800.0 && x < 1000.0, "{x}");
    stage.frames(8);
    close(stage.at(item), [1000.0, 600.0]);
    // Lost for good: pinned where it is.
    stage.lose(Role::Right);
    stage.frame();
    stage.heard();
    stage.cancel(Role::Right);
    assert_eq!(stage.heard(), [said(GrabPhase::Cancelled)]);
    stage.frame();
    close(stage.at(item), [1000.0, 600.0]);
    assert_eq!(stage.view(item).held, None);
}

#[test]
fn a_hand_that_comes_back_open_drops_the_item_where_it_froze() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    stage.pinch(Role::Right, [800.0, 600.0], SHUT);
    stage.frame();
    stage.lose(Role::Right);
    stage.frame();
    stage.pinch(Role::Right, [1200.0, 300.0], OPEN);
    stage.frame();
    close(stage.at(item), [800.0, 600.0]);
    assert!(stage.heard().contains(&said(GrabPhase::Dropped)));
}

#[test]
fn a_tethered_item_survives_the_loss_of_the_hand_it_hangs_on() {
    let mut stage = Stage::default();
    let item = word(&mut stage);
    let start = stage.at(item);
    stage.pinch(Role::Left, start, SHUT);
    stage.frame();
    stage.lose(Role::Right);
    stage.frame();
    assert!(stage.view(item).visible);
    let hu = stage.hu(Role::Left);
    for step in 1..=12 {
        stage.pinch(Role::Left, moved(start, -0.1 * hu * step as f32, 0.0), SHUT);
        stage.frame();
    }
    assert!(stage.heard().contains(&said(GrabPhase::Detached)));
}

#[test]
fn two_hands_cannot_hold_one_item() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    stage.pinch(Role::Right, [810.0, 600.0], SHUT);
    stage.frame();
    stage.pinch(Role::Left, [790.0, 600.0], OPEN);
    stage.frame();
    stage.pinch(Role::Left, [790.0, 600.0], SHUT);
    assert!(
        !stage
            .scene
            .is_candidate(Id(2000), Role::Left, [790.0, 600.0])
    );
    stage.frame();
    assert_eq!(stage.view(item).held, Some(Role::Right));
    assert_eq!(stage.heard(), [said(GrabPhase::Grabbed)]);
}

#[test]
fn the_nearest_item_wins_and_the_choice_does_not_flicker() {
    let mut stage = Stage::default();
    let near = stage.block(1000, fixed(700.0, 600.0));
    let far = stage.block(1001, fixed(800.0, 600.0));
    stage.grab(2000, near, HandSel::Any, false);
    stage.grab(2001, far, HandSel::Any, false);
    stage.pinch(Role::Right, [740.0, 600.0], OPEN);
    stage.frame();
    let item = |stage: &mut Stage| {
        let events = std::mem::take(&mut stage.events);
        events.into_iter().rev().find_map(|event| match event {
            HostEvent::Grab(event) => Some(event.item),
            _ => None,
        })
    };
    assert_eq!(item(&mut stage), Some(near));
    let pick = |stage: &Stage, x| {
        [2000, 2001].map(|id| stage.scene.is_candidate(Id(id), Role::Right, [x, 600.0]))
    };
    assert_eq!(pick(&stage, 740.0), [true, false]);
    // Just past the middle nothing changes; clearly past it, it does.
    stage.pinch(Role::Right, [752.0, 600.0], OPEN);
    stage.frame();
    assert_eq!(item(&mut stage), None);
    assert_eq!(pick(&stage, 752.0), [true, false]);
    stage.pinch(Role::Right, [765.0, 600.0], OPEN);
    stage.frame();
    assert_eq!(item(&mut stage), Some(far));
    // Out of reach of a grab, but still within hovering distance.
    let hu = stage.hu(Role::Right);
    let x = 830.0 + 0.5 * hu;
    stage.pinch(Role::Right, [x, 600.0], OPEN);
    stage.frame();
    assert_eq!(item(&mut stage), None);
    assert_eq!(pick(&stage, x), [false, false]);
}

#[test]
fn what_cannot_be_hit_seen_or_reached_is_no_candidate() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    let at = [800.0, 600.0];
    stage.pinch(Role::Right, at, OPEN);
    let candidate = |stage: &mut Stage| {
        stage.frame();
        stage.scene.is_candidate(Id(2000), Role::Right, at)
    };
    assert!(candidate(&mut stage));
    stage.scene.set(item, vec![Prop::Hit(Hit::None)]);
    assert!(!candidate(&mut stage));
    stage.scene.set(
        item,
        vec![Prop::Hit(Hit::Radius(5.0)), Prop::Opacity(num(0.0))],
    );
    assert!(!candidate(&mut stage));
    stage.scene.set(item, vec![Prop::Opacity(num(1.0))]);
    assert!(candidate(&mut stage));
    assert!(
        !stage.scene.is_candidate(Id(2000), Role::Left, at),
        "no such hand"
    );
    assert!(
        !stage.scene.is_candidate(Id(9), Role::Right, at),
        "no such grab"
    );
    stage.heard();
    stage.scene.remove(item, 0.5, stage.now_us);
    assert!(!candidate(&mut stage));
    assert_eq!(stage.heard(), [said(GrabPhase::Hover(false))]);
    assert_eq!(stage.scene.take_dead_grabs(), [Id(2000)]);
}

#[test]
fn a_hand_does_not_reach_for_what_rides_on_itself() {
    let mut stage = Stage::default();
    let item = word(&mut stage);
    stage.grab(2001, item, HandSel::Any, true);
    let at = stage.at(item);
    stage.pinch(Role::Right, at, OPEN);
    stage.frame();
    assert!(stage.heard().is_empty());
}

#[test]
fn an_item_removed_in_the_hand_ends_the_grab() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    let bin = stage.target(
        3000,
        Region::Rect([0.0, 0.0, 1600.0, 1200.0]),
        Accepts::Everything,
    );
    stage.pinch(Role::Right, [800.0, 600.0], SHUT);
    stage.frames(2);
    stage.heard();
    stage.scene.remove(item, 0.0, stage.now_us);
    stage.pinch(Role::Right, [900.0, 600.0], SHUT);
    stage.track();
    assert_eq!(stage.heard(), [Said::Target(bin, TargetPhase::Leave)]);
    assert_eq!(stage.world.held(Role::Right), None);
    assert_eq!(stage.scene.take_dead_grabs(), [Id(2000)]);
    // The host may still send the end of a trigger it has not dropped yet.
    let event = handos_model::event::TriggerEvent {
        id: Id(2000),
        phase: Phase::Ended,
        hand: Some(Role::Right),
        point: [0.0; 2],
        origin: [0.0; 2],
        score: 0.0,
        t_us: 0,
        duration: 0.0,
        detail: None,
    };
    let known = stage
        .scene
        .on_trigger(&event, &stage.world, stage.now_us, &mut stage.events);
    assert!(!known);
}

#[test]
fn a_target_that_asks_says_no_until_it_is_answered() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    let bin = stage.target(
        3000,
        Region::Rect([700.0, 500.0, 200.0, 200.0]),
        Accepts::Ask,
    );
    let grab = |stage: &mut Stage| {
        stage.pinch(Role::Right, [800.0, 600.0], SHUT);
        stage.frame();
    };
    let release = |stage: &mut Stage| {
        stage.pinch(Role::Right, [800.0, 600.0], OPEN);
        stage.frame();
    };
    grab(&mut stage);
    let asked = [
        said(GrabPhase::Grabbed),
        Said::Target(bin, TargetPhase::Ask),
    ];
    assert_eq!(stage.heard(), asked);
    stage.frame();
    release(&mut stage);
    assert_eq!(stage.heard(), [said(GrabPhase::Dropped)]);

    grab(&mut stage);
    stage.scene.accept(bin, item, true);
    stage.frame();
    release(&mut stage);
    assert_eq!(
        stage.heard()[2..],
        [
            Said::Target(bin, TargetPhase::Enter),
            Said::Target(bin, TargetPhase::Drop),
            Said::Grab(GrabPhase::Dropped, Some(bin)),
        ]
    );
    // The answer was for that hold only.
    grab(&mut stage);
    assert_eq!(stage.heard(), asked);
}

#[test]
fn the_topmost_target_that_takes_the_item_gets_it() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    let everywhere = Region::Rect([0.0, 0.0, 1600.0, 1200.0]);
    let shelf = stage.block(1001, fixed(800.0, 600.0));
    stage.scene.set(shelf, vec![extent(300.0, 300.0)]);
    let on_item = stage.target(3000, Region::Item(shelf), Accepts::Everything);
    stage.target(3001, everywhere.clone(), Accepts::Everything);
    stage.target(3002, Region::Item(item), Accepts::Everything);
    stage.target(3003, everywhere, Accepts::Tags(vec!["other".into()]));
    stage.pinch(Role::Right, [800.0, 600.0], SHUT);
    stage.frames(2);
    assert!(
        stage
            .heard()
            .contains(&Said::Target(on_item, TargetPhase::Enter))
    );
    stage.pinch(Role::Right, [1300.0, 600.0], SHUT);
    stage.frame();
    assert_eq!(
        stage.heard(),
        [
            Said::Target(on_item, TargetPhase::Leave),
            Said::Target(Id(3001), TargetPhase::Enter),
        ]
    );
}

#[test]
fn a_held_item_is_drawn_above_the_others() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    stage.block(1001, fixed(300.0, 300.0));
    stage.pinch(Role::Right, [800.0, 600.0], SHUT);
    stage.frame();
    let prims = stage.draw();
    let Some(Prim::Rect(last)) = prims.last() else {
        panic!("no box")
    };
    close(last.center, stage.at(item));
}

#[test]
fn a_child_taken_out_of_its_group_leaves_it() {
    let mut stage = Stage::default();
    let child = stage.item(
        1000,
        Kind::Rect,
        vec![extent(40.0, 40.0), offset(100.0, 0.0)],
    );
    let props = vec![Prop::At(fixed(600.0, 600.0)), Prop::Children(vec![child])];
    let group = stage.item(1001, Kind::Group, props);
    stage.grab(2000, child, HandSel::Any, false);
    stage.frame();
    stage.pinch(Role::Right, [700.0, 600.0], SHUT);
    stage.frame();
    stage.pinch(Role::Right, [900.0, 600.0], SHUT);
    stage.frame();
    stage.pinch(Role::Right, [900.0, 600.0], OPEN);
    stage.frame();
    stage.scene.set(group, vec![Prop::At(fixed(100.0, 100.0))]);
    stage.frame();
    close(stage.at(child), [900.0, 600.0]);
    assert_eq!(stage.view(group).bounds[2..], [0.0, 0.0]);
}

#[test]
fn strings_and_strokes_can_be_carried_too() {
    let mut stage = Stage::default();
    let ends = vec![Prop::From(palm(Role::Left)), Prop::To(fixed(900.0, 600.0))];
    let string = stage.item(1000, Kind::String, ends);
    let stroke = stage.item(1001, Kind::Stroke, vec![Prop::From(palm(Role::Left))]);
    stage.open(Role::Left, [300.0, 300.0]);
    stage.track();
    stage.open(Role::Left, [300.0, 600.0]);
    stage.track();
    stage.scene.finish(stroke);
    for (grab, item, from, to) in [
        (2000, string, [600.0, 600.0], [600.0, 800.0]),
        (2001, stroke, [300.0, 450.0], [1200.0, 450.0]),
    ] {
        stage.grab(grab, item, HandSel::Right, false);
        let before = stage.at(item);
        for (at, how) in [(from, OPEN), (from, SHUT), (to, SHUT), (to, OPEN)] {
            stage.pinch(Role::Right, at, how);
            stage.frame();
        }
        stage.open(Role::Left, [100.0, 100.0]);
        stage.frame();
        close(
            stage.at(item),
            moved(before, to[0] - from[0], to[1] - from[1]),
        );
        stage.open(Role::Left, [300.0, 600.0]);
    }
    let path = stage.view(stroke).path.as_ref().unwrap();
    assert!(
        path.iter().all(|p| p[0] > 1100.0),
        "the samples moved along"
    );
}

#[test]
fn a_dropped_registration_lets_go() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    stage.pinch(Role::Right, [800.0, 600.0], SHUT);
    stage.frame();
    assert!(stage.scene.drop_registration(Id(2000), stage.now_us));
    stage.pinch(Role::Right, [900.0, 600.0], SHUT);
    stage.track();
    assert_eq!(stage.view(item).held, None);
    close(stage.at(item), [800.0, 600.0]);
}

#[test]
fn the_highlight_can_be_turned_off() {
    let mut stage = Stage::default();
    block(&mut stage);
    stage.pinch(Role::Right, [800.0, 600.0], OPEN);
    stage.frame();
    let boxes = |stage: &mut Stage| {
        let prims = stage.draw();
        prims.iter().filter(|p| matches!(p, Prim::Rect(_))).count()
    };
    assert_eq!(boxes(&mut stage), 2);
    stage.scene.set_hover_highlight(false);
    assert_eq!(boxes(&mut stage), 1);
    assert_eq!(stage.heard(), [said(GrabPhase::Hover(true))]);
}

#[test]
fn the_other_hand_cannot_end_a_grab_on_the_same_registration() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    let at = stage.at(item);
    stage.pinch(Role::Left, at, SHUT);
    stage.pinch(Role::Right, at, SHUT);
    stage.track();
    stage.trigger(Id(2000), Role::Left, Phase::Began, at);
    stage.trigger(Id(2000), Role::Right, Phase::Began, at);
    stage.trigger(Id(2000), Role::Right, Phase::Ended, at);
    assert_eq!(stage.view(item).held, Some(Role::Left));
    assert_eq!(stage.heard(), [said(GrabPhase::Grabbed)]);
}

#[test]
fn only_an_awake_tracked_eligible_hand_can_grab() {
    let mut stage = Stage::default();
    let item = stage.block(1000, fixed(800.0, 600.0));
    let grab = stage.grab(2000, item, LEFT, false);
    let at = [800.0, 600.0];
    stage.pinch(Role::Right, at, OPEN);
    stage.pinch(Role::Left, at, OPEN);
    stage.track();
    assert!(!stage.scene.is_candidate(grab, Role::Right, at));
    stage.coast(Role::Left);
    stage.track();
    assert!(!stage.scene.is_candidate(grab, Role::Left, at));
    stage.pinch(Role::Left, at, SHUT);
    stage.world.mode = "sleep".into();
    stage.frame();
    assert!(!stage.scene.is_candidate(grab, Role::Left, at));
    assert_eq!(stage.view(item).held, None);
}

#[test]
fn a_fast_first_pull_can_detach() {
    let mut stage = Stage::default();
    let item = word(&mut stage);
    let at = stage.at(item);
    stage.pinch(Role::Left, at, SHUT);
    stage.frame();
    let hu = stage.hu(Role::Left);
    stage.pinch(Role::Left, moved(at, 0.0, -0.5 * hu), SHUT);
    stage.frame();
    assert_eq!(
        stage.heard(),
        [said(GrabPhase::Grabbed), said(GrabPhase::Detached)]
    );
}

#[test]
fn replacing_a_grab_releases_its_old_item_and_hover() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    let at = stage.at(item);
    stage.pinch(Role::Right, at, SHUT);
    stage.frame();
    let other = stage.block(1001, fixed(200.0, 200.0));
    stage.scene.grab(grab_spec(2000, other, LEFT));
    stage.track();
    assert_eq!(stage.view(item).held, None);
    stage.pinch(Role::Left, [200.0, 200.0], OPEN);
    stage.track();
    stage.heard();
    stage.scene.grab(grab_spec(2000, Id(9999), LEFT));
    stage.track();
    assert_eq!(stage.heard(), [said(GrabPhase::Hover(false))]);
}

#[test]
fn grabbing_a_group_makes_its_children_unavailable() {
    let mut stage = Stage::default();
    let child = stage.block(1000, fixed(800.0, 600.0));
    let group = stage.item(1001, Kind::Group, vec![Prop::Children(vec![child])]);
    stage.grab(2000, group, LEFT, false);
    let part = stage.grab(2001, child, HandSel::Right, false);
    let at = [800.0, 600.0];
    stage.pinch(Role::Left, at, SHUT);
    stage.frame();
    assert_eq!(stage.view(group).held, Some(Role::Left));
    stage.pinch(Role::Right, at, OPEN);
    stage.track();
    assert!(!stage.scene.is_candidate(part, Role::Right, at));
}

#[test]
fn a_replaced_track_cannot_throw_a_held_item_onto_a_target() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    let at = stage.at(item);
    stage.target(
        3000,
        Region::Rect([0.0, 0.0, 200.0, 200.0]),
        Accepts::Everything,
    );
    stage.pinch(Role::Left, at, SHUT);
    stage.frame();
    stage.pinch(Role::Left, [100.0, 100.0], OPEN);
    stage.world.hands[0].as_mut().unwrap().track_id += 1;
    stage.frame();
    close(stage.at(item), at);
    assert_eq!(
        stage.heard(),
        [said(GrabPhase::Grabbed), said(GrabPhase::Dropped)]
    );
}

#[test]
fn an_invalid_target_cannot_draw_an_infinite_highlight() {
    let mut stage = Stage::default();
    let item = block(&mut stage);
    stage.target(
        3000,
        Region::Circle {
            center: fixed(800.0, 600.0),
            radius: f32::INFINITY,
        },
        Accepts::Everything,
    );
    stage.pinch(Role::Right, stage.at(item), SHUT);
    stage.frames(2);
    assert!(finite(&stage.draw()));
}

#[test]
fn a_transparent_or_empty_label_cannot_steal_a_click() {
    let mut stage = Stage::default();
    let item = stage.item(1000, Kind::Text, vec![Prop::At(fixed(800.0, 600.0))]);
    let grab = stage.grab(2000, item, HandSel::Any, false);
    let at = [800.0, 600.0];
    stage.pinch(Role::Right, at, OPEN);
    for props in [
        vec![],
        vec![Prop::Text("word".into()), Prop::Color([0.0; 4])],
        vec![Prop::Color([1.0; 4]), Prop::Scale(num(0.0))],
    ] {
        stage.scene.set(item, props);
        stage.track();
        assert!(!stage.view(item).visible);
        assert!(!stage.scene.is_candidate(grab, Role::Right, at));
    }
}

//! Items: anchors, motion, animation, groups, strokes, strings, bursts and drawing order.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::Arc;

use common::*;
use handos_hands::features::Finger;
use handos_model::{
    Bool, Id, Num, P2, Point, Role,
    item::{
        AnchorLost, Burst, Easing, Fit, Follow, ImageData, ItemSpec, Kind, Prop, TextAlign, Vertex,
    },
    signal::{NumNode, PointNode},
};
use handos_render::Prim;

const SPRING: Follow = Follow::Spring {
    stiffness: Follow::DEFAULT_STIFFNESS,
    damping: Follow::DEFAULT_DAMPING,
};

fn rects(prims: &[Prim]) -> Vec<handos_render::Panel> {
    prims
        .iter()
        .filter_map(|prim| match prim {
            Prim::Rect(panel) => Some(*panel),
            _ => None,
        })
        .collect()
}

#[test]
fn an_item_follows_its_landmark_and_hides_with_it() {
    let mut stage = Stage::default();
    let item = stage.block(1000, palm(Role::Right));
    stage.scene.set(item, vec![offset(0.0, -28.0)]);
    stage.track();
    assert!(!stage.view(item).visible);
    stage.open(Role::Right, [800.0, 600.0]);
    stage.track();
    close(stage.at(item), [800.0, 572.0]);
    let bounds = stage.view(item).bounds.map(f32::round);
    assert_eq!(bounds, [770.0, 552.0, 60.0, 40.0]);
    // A hand that is guessed at still carries it.
    stage.open(Role::Right, [900.0, 600.0]);
    stage.coast(Role::Right);
    stage.track();
    close(stage.at(item), [900.0, 572.0]);
    assert!(stage.view(item).visible);
    stage.lose(Role::Right);
    stage.track();
    assert!(!stage.view(item).visible);
    assert!(rects(&stage.draw()).is_empty());
    stage.open(Role::Right, [300.0, 600.0]);
    stage.track();
    close(stage.at(item), [300.0, 572.0]);
    assert_eq!(rects(&stage.draw()).len(), 1);
}

#[test]
fn a_lost_anchor_can_hold_or_remove_the_item() {
    let mut stage = Stage::default();
    let hold = stage.block(1000, palm(Role::Right));
    let gone = stage.block(1001, palm(Role::Right));
    let rule = |rule| vec![Prop::OnAnchorLost(rule)];
    stage.scene.set(hold, rule(AnchorLost::Hold));
    stage.scene.set(gone, rule(AnchorLost::Remove));
    // A hand that has not come yet is not lost.
    stage.track();
    assert!(stage.heard().is_empty());
    stage.open(Role::Right, [800.0, 600.0]);
    stage.track();
    stage.lose(Role::Right);
    stage.track();
    close(stage.at(hold), [800.0, 600.0]);
    assert!(stage.view(hold).visible);
    assert_eq!(stage.heard(), [Said::Removed(gone)]);
    assert!(!stage.world.items.contains_key(&gone));
}

#[test]
fn a_spring_starts_at_its_anchor_lags_and_settles() {
    let mut stage = Stage::default();
    let item = stage.block(1000, palm(Role::Right));
    stage.scene.set(item, vec![Prop::Follow(SPRING)]);
    stage.open(Role::Right, [400.0, 600.0]);
    stage.track();
    close(stage.at(item), [400.0, 600.0]);
    stage.open(Role::Right, [800.0, 600.0]);
    stage.track();
    let [x, _] = stage.at(item);
    assert!(x > 400.0 && x < 700.0, "{x}");
    stage.draw();
    assert!(stage.scene.animating());
    stage.wait(1.5);
    close(stage.at(item), [800.0, 600.0]);
    assert!(!stage.scene.animating());
    // A returning hand does not make it fly across the screen.
    stage.lose(Role::Right);
    stage.track();
    stage.open(Role::Right, [200.0, 200.0]);
    stage.track();
    close(stage.at(item), [200.0, 200.0]);
}

#[test]
fn an_animation_starts_from_the_current_value() {
    let mut stage = Stage::default();
    let item = stage.block(1000, fixed(100.0, 100.0));
    stage.track();
    let easing = Easing::Linear;
    let to = |x| vec![Prop::At(fixed(x, 100.0)), Prop::Opacity(num(0.0))];
    stage
        .scene
        .animate(item, to(300.0), 0.2, easing, stage.now_us);
    stage.now_us += 100_000;
    let half = rects(&stage.draw());
    close(half[0].center, [200.0, 100.0]);
    assert!((half[0].border[3] - 0.5).abs() < 0.01);
    // Turned round halfway.
    stage
        .scene
        .animate(item, to(100.0), 0.2, easing, stage.now_us);
    stage.now_us += 100_000;
    close(rects(&stage.draw())[0].center, [150.0, 100.0]);
    assert!(stage.scene.animating());
    stage.wait(0.2);
    close(stage.at(item), [100.0, 100.0]);
    assert!(!stage.view(item).visible);
    assert!(!stage.scene.animating());
    // Created and animated in one batch, with a target that moves.
    stage.open(Role::Right, [500.0, 500.0]);
    let item = stage.block(1001, fixed(100.0, 500.0));
    let goal = vec![Prop::At(palm(Role::Right))];
    stage.scene.animate(item, goal, 0.1, easing, stage.now_us);
    stage.now_us += 50_000;
    stage.draw();
    stage.scene.views(&mut stage.world.items);
    close(stage.at(item), [300.0, 500.0]);
    stage.scene.animate(
        item,
        vec![Prop::At(fixed(7.0, 7.0))],
        0.0,
        easing,
        stage.now_us,
    );
    stage.track();
    close(stage.at(item), [7.0, 7.0]);
}

#[test]
fn a_group_moves_turns_scales_and_fades_its_children() {
    let mut stage = Stage::default();
    let child = stage.item(
        1000,
        Kind::Rect,
        vec![extent(20.0, 10.0), offset(50.0, 0.0)],
    );
    let group = stage.item(
        1001,
        Kind::Group,
        vec![
            Prop::At(palm(Role::Right)),
            Prop::Children(vec![child]),
            Prop::Rotation(num(std::f32::consts::FRAC_PI_2)),
            Prop::Scale(num(2.0)),
            Prop::Opacity(num(0.5)),
        ],
    );
    stage.open(Role::Right, [800.0, 600.0]);
    stage.track();
    close(stage.at(child), [800.0, 700.0]);
    let [x, y, w, h] = stage.view(group).bounds;
    close([x, y], [790.0, 680.0]);
    close([w, h], [20.0, 40.0]);
    let drawn = rects(&stage.draw());
    assert_eq!(drawn[0].size, [40.0, 20.0]);
    assert_eq!(drawn[0].border[3], 0.5);
    stage.lose(Role::Right);
    stage.track();
    assert!(!stage.view(child).visible && !stage.view(group).visible);
    // Taken out, a child stays where it was.
    stage.scene.set(group, vec![Prop::Children(Vec::new())]);
    stage.track();
    close(stage.at(child), [800.0, 700.0]);
    assert!(stage.view(child).visible);
}

#[test]
fn removing_a_group_removes_its_children_and_a_group_never_contains_itself() {
    let mut stage = Stage::default();
    let child = stage.block(1000, fixed(0.0, 0.0));
    let inner = stage.item(1001, Kind::Group, vec![Prop::Children(vec![child])]);
    let outer = stage.item(1002, Kind::Group, vec![Prop::Children(vec![inner, inner])]);
    let children = vec![outer, inner, Id::skeleton(Role::Left), Id(9)];
    stage.scene.set(inner, vec![Prop::Children(children)]);
    stage
        .scene
        .set(outer, vec![Prop::Children(vec![outer, inner])]);
    stage.track();
    assert!(stage.view(outer).visible);
    stage.scene.remove(outer, 0.0, stage.now_us);
    stage.track();
    assert!(!stage.world.items.contains_key(&outer));
    assert!(!stage.world.items.contains_key(&inner));
}

#[test]
fn a_removed_item_fades_and_is_gone() {
    let mut stage = Stage::default();
    let item = stage.block(1000, fixed(100.0, 100.0));
    stage.track();
    stage.scene.remove(item, 0.2, stage.now_us);
    stage.scene.views(&mut stage.world.items);
    assert!(!stage.world.items.contains_key(&item));
    stage.now_us += 100_000;
    let alpha = rects(&stage.draw())[0].border[3];
    assert!((alpha - 0.5).abs() < 0.01, "{alpha}");
    assert!(stage.scene.animating());
    stage.now_us += 110_000;
    assert!(rects(&stage.draw()).is_empty());
    assert!(!stage.scene.animating());
}

#[test]
fn a_scope_takes_its_items_with_it_unless_they_were_handed_on() {
    let mut stage = Stage::default();
    for id in [1000, 1001] {
        stage.scene.create(ItemSpec {
            id: Id(id),
            kind: Kind::Rect,
            owner: FLOW,
            props: Vec::new(),
        });
        let mut spec = grab_spec(id + 100, Id(id), Role::Left.into());
        spec.owner = FLOW;
        stage.scene.grab(spec);
    }
    let mut stray = grab_spec(1200, Id(1000), Role::Right.into());
    stray.owner = SCRIPT;
    stage.scene.grab(stray);
    stage.track();
    assert_eq!(stage.scene.own(Id(1001), SCRIPT), [Id(1101)]);
    stage.scene.release(FLOW, 0.0, stage.now_us);
    stage.track();
    assert!(!stage.world.items.contains_key(&Id(1000)));
    assert!(stage.view(Id(1001)).visible);
    // The scope's own grabs are the host's business; the stray one lost its item.
    assert_eq!(stage.scene.take_dead_grabs(), [Id(1200)]);
    assert!(stage.scene.take_dead_grabs().is_empty());
    assert!(stage.scene.drop_registration(Id(1101), stage.now_us));
    assert!(!stage.scene.drop_registration(Id(1101), stage.now_us));
    // The skeletons belong to the host.
    stage
        .scene
        .release(handos_model::Owner::Host, 0.0, stage.now_us);
    assert!(stage.world.items.contains_key(&Id::skeleton(Role::Left)));
}

#[test]
fn items_draw_by_z_and_then_in_the_order_they_were_made() {
    let mut stage = Stage::default();
    for (id, z) in [(1000, 0.0), (1001, 5.0), (1002, 0.0), (1003, -1.0)] {
        let item = stage.block(id, fixed(id as f32, 100.0));
        stage.scene.set(item, vec![Prop::Z(num(z))]);
    }
    stage.open(Role::Right, [800.0, 600.0]);
    let prims = stage.draw();
    let order: Vec<f32> = rects(&prims).iter().map(|panel| panel.center[0]).collect();
    assert_eq!(order, [1003.0, 1000.0, 1002.0, 1001.0]);
    assert!(matches!(prims[0], Prim::Line { .. }), "the hands are below");
}

#[test]
fn a_skeleton_shows_while_its_hand_does_and_handos_is_awake() {
    let mut stage = Stage::default();
    let hand = Id::skeleton(Role::Right);
    assert!(stage.draw().is_empty());
    stage.open(Role::Right, [800.0, 600.0]);
    let full = stage.draw();
    assert_eq!(full.len(), 2 * (21 + 21));
    stage.coast(Role::Right);
    let (Prim::Line { rgba: a, .. }, Prim::Line { rgba: b, .. }) = (&full[0], &stage.draw()[0])
    else {
        panic!("a skeleton starts with a bone")
    };
    assert!(b[3] < a[3] * 0.6);
    stage.scene.set(
        hand,
        vec![
            Prop::Joints(None),
            Prop::Outline(None),
            Prop::Width(num(7.0)),
        ],
    );
    let bare = stage.draw();
    assert_eq!(bare.len(), 21);
    assert!(matches!(bare[0], Prim::Line { width: 7.0, .. }));
    stage.scene.remove(hand, 0.0, stage.now_us);
    assert!(stage.draw().is_empty());
    stage.scene.restyle_defaults();
    assert_eq!(stage.draw().len(), full.len());
    stage.world.mode = "sleep".into();
    assert!(stage.draw().is_empty());
}

#[test]
fn text_is_padded_only_when_it_has_a_background() {
    let mut stage = Stage::default();
    let props = vec![
        Prop::At(fixed(100.0, 100.0)),
        Prop::Text("ten  chars".into()),
    ];
    let item = stage.item(1000, Kind::Text, props);
    stage.track();
    assert_eq!(stage.view(item).bounds, [28.0, 88.0, 144.0, 24.0]);
    let prims = stage.draw();
    let Some(Prim::Text { rgba, center, .. }) = prims.last() else {
        panic!("no text")
    };
    assert_eq!((*rgba, *center), ([1.0; 4], [100.0, 100.0]));
    assert!(prims.len() > 1, "it has a dark rim");
    let dark = Some([0.0, 0.0, 0.0, 0.8]);
    stage
        .scene
        .set(item, vec![Prop::Background(dark), Prop::Padding(10.0)]);
    let prims = stage.draw();
    assert_eq!(rects(&prims)[0].size, [164.0, 44.0]);
    assert_eq!(prims.len(), 2);
    stage.scene.set(item, vec![Prop::Text("é".repeat(5000))]);
    let Some(Prim::Text { run, .. }) = stage.draw().last().cloned() else {
        panic!("no text")
    };
    assert_eq!(run.text.chars().count(), 4096);
}

#[test]
fn text_stands_where_align_says_in_a_box_of_a_given_width() {
    let mut stage = Stage::default();
    let props = vec![
        Prop::At(fixed(200.0, 100.0)),
        Prop::Text("ten  chars".into()),
        Prop::BoxWidth(Some(300.0)),
    ];
    let item = stage.item(1000, Kind::Text, props);
    stage.track();
    // 144 pixels of text.
    assert_eq!(stage.view(item).bounds, [50.0, 88.0, 300.0, 24.0]);
    let mut centre = |props| {
        stage.scene.set(item, props);
        match stage.draw().last() {
            Some(Prim::Text { center, .. }) => *center,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(centre(vec![]), [122.0, 100.0]);
    assert_eq!(centre(vec![Prop::Align(TextAlign::Center)]), [200.0, 100.0]);
    assert_eq!(centre(vec![Prop::Align(TextAlign::Right)]), [278.0, 100.0]);
    // The edges of the padding inside a background, and turned about the middle of the box.
    let dark = Some([0.0, 0.0, 0.0, 0.8]);
    let padded = vec![Prop::Background(dark), Prop::Padding(10.0)];
    assert_eq!(centre(padded), [268.0, 100.0]);
    let quarter = Num::from(std::f32::consts::FRAC_PI_2);
    let [x, y] = centre(vec![Prop::Rotation(quarter)]);
    assert!(
        (x - 200.0).abs() < 0.01 && (y - 168.0).abs() < 0.01,
        "{x} {y}"
    );
}

#[test]
fn a_shape_without_any_colour_gets_a_white_border() {
    let mut stage = Stage::default();
    let item = stage.block(1000, fixed(100.0, 100.0));
    let panel = |stage: &mut Stage| rects(&stage.draw())[0];
    let plain = panel(&mut stage);
    assert_eq!((plain.border, plain.border_width), ([1.0; 4], 2.0));
    assert_eq!(plain.fill[3], 0.0);
    let red = [1.0, 0.0, 0.0, 1.0];
    stage.scene.set(item, vec![Prop::Fill(Some(red))]);
    let filled = panel(&mut stage);
    assert_eq!((filled.fill, filled.border[3]), (red, 0.0));
    // Setting one property leaves the others, and what a shape cannot use changes nothing.
    stage.scene.set(
        item,
        vec![
            Prop::Stroke(Some(red)),
            Prop::Text("no".into()),
            Prop::Smoothing(1.0),
        ],
    );
    let both = panel(&mut stage);
    assert_eq!((both.fill, both.border), (red, red));
}

#[test]
fn an_image_fits_its_box() {
    let mut stage = Stage::default();
    let picture = Arc::new(ImageData::new(40, 20, vec![0; 40 * 20 * 4]).unwrap());
    let props = vec![Prop::Image(picture), Prop::At(fixed(200.0, 200.0))];
    let item = stage.item(1000, Kind::Image, props);
    let mut drawn = |props| {
        stage.scene.set(item, props);
        match stage.draw()[..] {
            [Prim::Image { size, crop, .. }] => (size, crop),
            ref other => panic!("{other:?}"),
        }
    };
    let all = [0.0, 0.0, 1.0, 1.0];
    assert_eq!(drawn(vec![]), ([40.0, 20.0], all));
    assert_eq!(drawn(vec![extent(100.0, 100.0)]), ([100.0, 50.0], all));
    assert_eq!(drawn(vec![Prop::Fit(Fit::Fill)]), ([100.0, 100.0], all));
    let (size, crop) = drawn(vec![Prop::Fit(Fit::Cover)]);
    assert_eq!((size, crop), ([100.0, 100.0], [0.25, 0.0, 0.75, 1.0]));
}

#[test]
fn a_line_joins_absolute_points_and_offsets() {
    let mut stage = Stage::default();
    let points = vec![
        Vertex::At(palm(Role::Right)),
        Vertex::At(fixed(100.0, 100.0)),
        Vertex::Offset([10.0, 0.0]),
    ];
    let props = vec![Prop::At(fixed(50.0, 50.0)), Prop::Points(points)];
    let line = stage.item(1000, Kind::Polyline, props);
    stage.open(Role::Right, [300.0, 200.0]);
    stage.track();
    let ends: Vec<P2> = stage
        .draw()
        .iter()
        .filter_map(|prim| match prim {
            Prim::Line { a, width: 2.0, .. } => Some(*a),
            _ => None,
        })
        .collect();
    close(ends[0], [300.0, 200.0]);
    close(ends[1], [100.0, 100.0]);
    assert_eq!(stage.view(line).bounds[0], 59.0);
    stage.lose(Role::Right);
    stage.track();
    assert!(!stage.view(line).visible);
}

#[test]
fn a_stroke_grows_behind_its_pen_until_it_is_finished() {
    let mut stage = Stage::default();
    let pen = tip(Role::Right, Finger::Index);
    let stroke = stage.item(1000, Kind::Stroke, vec![Prop::From(pen)]);
    for i in 0..10 {
        stage.open(Role::Right, [400.0 + 20.0 * i as f32, 600.0]);
        stage.track();
    }
    let path = stage.view(stroke).path.clone().unwrap();
    assert!((40..=50).contains(&path.len()), "{}", path.len());
    let pen_at = stage.world.hand(Role::Right).unwrap().tip(Finger::Index);
    close(*path.last().unwrap(), pen_at);
    // A pen at rest adds nothing, so the snapshot shares the same path.
    stage.track();
    assert!(Arc::ptr_eq(
        &path,
        stage.view(stroke).path.as_ref().unwrap()
    ));
    // The hand leaves: what was drawn stays.
    stage.lose(Role::Right);
    stage.track();
    assert!(stage.view(stroke).visible);
    stage.scene.finish(stroke);
    stage.open(Role::Right, [900.0, 300.0]);
    stage.track();
    assert_eq!(path.len(), stage.view(stroke).path.as_ref().unwrap().len());
}

#[test]
fn a_predicted_pen_is_drawn_but_leaves_no_samples() {
    let mut stage = Stage::default();
    let pen = palm(Role::Right);
    let stroke = stage.item(1000, Kind::Stroke, vec![Prop::From(pen)]);
    stage.open(Role::Right, [400.0, 600.0]);
    stage.track();
    stage.open(Role::Right, [440.0, 600.0]);
    let prims = stage.draw();
    let reaches = |prim: &Prim| matches!(prim, Prim::Line { b, width: 4.0, .. } if common::gap(*b, [440.0, 600.0]) < 1.0);
    assert!(prims.iter().any(reaches));
    stage.scene.views(&mut stage.world.items);
    assert_eq!(stage.view(stroke).path.as_ref().unwrap().len(), 1);
}

fn string(stage: &mut Stage, length: f32) -> Id {
    let ends = vec![
        Prop::From(fixed(100.0, 100.0)),
        Prop::To(fixed(100.0 + length, 100.0)),
    ];
    stage.item(1000, Kind::String, ends)
}

#[test]
fn a_plucked_string_flashes_vibrates_and_comes_to_rest() {
    let mut stage = Stage::default();
    let id = string(&mut stage, 500.0);
    stage.track();
    close(stage.at(id), [350.0, 100.0]);
    let look = |stage: &mut Stage| match stage.draw()[..] {
        [
            Prim::Glow {
                bend, rgba, glow, ..
            },
        ] => (bend, rgba, glow),
        ref other => panic!("{other:?}"),
    };
    let (bend, calm, glow) = look(&mut stage);
    assert_eq!((bend, glow), ([0.0; 3], 14.0));
    assert!(!stage.scene.animating());
    stage.scene.pluck(id, 0.5, 1.0, stage.now_us);
    assert!(stage.scene.animating());
    let (bend, flash, _) = look(&mut stage);
    assert!(bend[0] > 12.0 && bend[0] <= 20.0, "{bend:?}");
    assert!(flash[0] > calm[0]);
    stage.wait(3.0);
    assert!(!stage.scene.animating());
    assert_eq!(look(&mut stage), ([0.0; 3], calm, 14.0));
    // Plucked again and again it stays within 4 % of its length.
    for _ in 0..30 {
        stage.scene.pluck(id, 0.4, 1.0, stage.now_us);
        stage.wait(0.02);
        let (bend, ..) = look(&mut stage);
        assert!(bend.iter().map(|v| v.abs()).sum::<f32>() <= 20.01);
    }
}

#[test]
fn a_string_created_and_plucked_at_once_vibrates_within_its_length() {
    let mut stage = Stage::default();
    let id = string(&mut stage, 100.0);
    stage.scene.pluck(id, 0.5, 1.0, stage.now_us);
    stage.track();
    let Prim::Glow { bend, .. } = stage.draw()[0] else {
        panic!("no string")
    };
    assert!(bend.iter().any(|v| *v != 0.0));
    assert!(
        bend.iter().map(|v| v.abs()).sum::<f32>() <= 4.01,
        "{bend:?}"
    );
}

#[test]
fn a_string_between_two_hands_goes_when_one_of_them_does() {
    let mut stage = Stage::default();
    let pinch = |role| Point::new(PointNode::Pinch(role, Finger::Index));
    let ends = vec![Prop::From(pinch(Role::Left)), Prop::To(pinch(Role::Right))];
    let id = stage.item(1000, Kind::String, ends);
    stage.pinch(Role::Left, [300.0, 500.0], 0.1);
    stage.pinch(Role::Right, [900.0, 500.0], 0.1);
    stage.track();
    close(stage.at(id), [600.0, 500.0]);
    stage.lose(Role::Left);
    stage.track();
    assert!(!stage.view(id).visible);
    // Holding keeps the lost end where it was while the other one still moves.
    stage
        .scene
        .set(id, vec![Prop::OnAnchorLost(AnchorLost::Hold)]);
    stage.pinch(Role::Right, [1100.0, 500.0], 0.1);
    stage.track();
    close(stage.at(id), [700.0, 500.0]);
}

#[test]
fn a_burst_draws_above_everything_and_ends() {
    let mut stage = Stage::default();
    stage.block(1000, fixed(100.0, 100.0));
    stage.track();
    let burst = Burst {
        at: [100.0, 100.0],
        color: [1.0, 0.9, 0.4, 1.0],
        count: 20,
        speed: 300.0,
        life: 0.5,
        size: 3.0,
        gravity: 200.0,
    };
    stage.scene.burst(burst, stage.now_us);
    stage.now_us += 50_000;
    let prims = stage.draw();
    assert!(matches!(prims[0], Prim::Rect(_)));
    assert_eq!(prims.len(), 41);
    stage.wait(0.6);
    assert_eq!(stage.draw().len(), 1);
    assert!(!stage.scene.animating());
}

#[test]
fn an_item_follows_an_item_made_before_it_without_delay() {
    let mut stage = Stage::default();
    let first = stage.block(1000, palm(Role::Right));
    let second = stage.block(1001, Point::new(PointNode::Item(first)));
    for x in [300.0, 500.0] {
        stage.open(Role::Right, [x, 600.0]);
        stage.track();
        close(stage.at(second), [x, 600.0]);
    }
    stage.scene.remove(first, 0.0, stage.now_us);
    stage.track();
    assert!(!stage.view(second).visible);
}

#[test]
fn a_hidden_item_does_not_keep_the_display_awake() {
    let mut stage = Stage::default();
    let level = handos_model::signal::Cell::new(0.5);
    let props = vec![
        Prop::At(fixed(10.0, 10.0)),
        Prop::Scale(Num::new(NumNode::Cell(level))),
    ];
    let item = stage.item(1000, Kind::Rect, props);
    stage.draw();
    assert!(stage.scene.animating());
    stage
        .scene
        .set(item, vec![Prop::Visible(Bool::Const(false))]);
    stage.draw();
    assert!(!stage.scene.animating());
}

#[test]
fn there_is_a_limit_to_the_number_of_items() {
    let mut stage = Stage::default();
    for id in 0..2100 {
        stage.block(1000 + id, fixed(1.0, 1.0));
    }
    stage.track();
    assert_eq!(stage.world.items.len(), 2002);
    // A grab on an item that was refused is dead at once.
    stage.grab(5000, Id(3099), Role::Left.into(), false);
    assert_eq!(stage.scene.take_dead_grabs(), [Id(5000)]);
}

#[test]
fn an_older_string_follows_a_newer_item_on_the_same_frame() {
    let mut stage = Stage::default();
    let line = string(&mut stage, 500.0);
    let source = stage.block(1001, palm(Role::Right));
    let end = Point::new(PointNode::Item(source)).offset([num(10.0), num(0.0)]);
    stage.scene.set(line, vec![Prop::To(end)]);
    for x in [300.0, 500.0] {
        stage.open(Role::Right, [x, 600.0]);
        stage.track();
        close(stage.at(line), [(x + 110.0) / 2.0, 350.0]);
    }
    stage.scene.remove(source, 0.4, stage.now_us);
    stage.track();
    assert!(!stage.view(line).visible);
}

#[test]
fn circular_anchors_do_not_walk_across_the_screen() {
    let mut stage = Stage::default();
    let a = stage.block(1000, fixed(400.0, 200.0));
    let follow = |id| Point::new(PointNode::Item(id)).offset([num(20.0), num(0.0)]);
    let b = stage.block(1001, follow(a));
    stage.track();
    stage.scene.set(a, vec![Prop::At(follow(b))]);
    stage.track();
    let positions = [stage.at(a), stage.at(b)];
    stage.frames(5);
    assert_eq!([stage.at(a), stage.at(b)], positions);
    stage.scene.set(a, vec![Prop::At(fixed(600.0, 300.0))]);
    stage.track();
    close(stage.at(b), [620.0, 300.0]);
}

#[test]
fn a_newly_plucked_string_obeys_its_length_on_the_first_draw() {
    for length in [0.0, 10.0] {
        let mut stage = Stage::default();
        let id = string(&mut stage, length);
        stage.scene.pluck(id, 0.5, 1.0, stage.now_us);
        let Prim::Glow { bend, .. } = stage.draw()[0] else {
            panic!("no string")
        };
        assert!(bend.iter().map(|v| v.abs()).sum::<f32>() <= length * 0.04 + 0.001);
    }
}

#[test]
fn a_zero_lifetime_burst_does_not_flash() {
    let mut stage = Stage::default();
    stage.scene.burst(
        Burst {
            at: [100.0; 2],
            color: [1.0; 4],
            count: 10,
            speed: 10.0,
            gravity: 0.0,
            life: 0.0,
            size: 2.0,
        },
        stage.now_us,
    );
    assert!(stage.draw().is_empty());
    assert!(!stage.scene.animating());
}

#[test]
fn a_default_border_animates_from_white() {
    let mut stage = Stage::default();
    let item = stage.block(1000, fixed(100.0, 100.0));
    stage.track();
    stage.scene.animate(
        item,
        vec![Prop::Stroke(Some([1.0, 0.0, 0.0, 1.0]))],
        1.0,
        Easing::Linear,
        stage.now_us,
    );
    stage.now_us += 500_000;
    assert_eq!(rects(&stage.draw())[0].border, [1.0, 0.5, 0.5, 1.0]);
}

#[test]
fn animating_an_item_without_an_explicit_anchor_starts_where_it_is() {
    let mut stage = Stage::default();
    let item = stage.item(1000, Kind::Rect, vec![offset(10.0, 0.0)]);
    stage.track();
    stage.scene.animate(
        item,
        vec![Prop::At(fixed(200.0, 200.0))],
        1.0,
        Easing::Linear,
        stage.now_us,
    );
    stage.now_us += 500_000;
    close(rects(&stage.draw())[0].center, [510.0, 400.0]);
}

#[test]
fn a_bad_property_cannot_hide_a_rect_or_keep_the_display_running() {
    let mut stage = Stage::default();
    let id = stage.block(1000, fixed(800.0, 600.0));
    stage.scene.set(
        id,
        vec![
            Prop::Points(vec![Vertex::At(palm(Role::Left))]),
            Prop::Sweep(Num::new(NumNode::Cell(Default::default()))),
        ],
    );
    stage.track();
    assert!(stage.view(id).visible);
    stage.draw();
    assert!(!stage.scene.animating());
}

#[test]
fn an_extreme_rotation_tween_never_draws_nan() {
    let mut stage = Stage::default();
    let id = stage.block(1000, fixed(800.0, 600.0));
    stage.scene.set(id, vec![Prop::Rotation(num(f32::MAX))]);
    stage.scene.animate(
        id,
        vec![Prop::Rotation(num(-f32::MAX))],
        1.0,
        Easing::Linear,
        stage.now_us,
    );
    stage.now_us += 500_000;
    assert!(finite(&stage.draw()));
}

#[test]
fn releasing_a_process_preserves_a_child_it_handed_on() {
    let mut stage = Stage::default();
    let child = stage.block(1000, fixed(800.0, 600.0));
    let group = stage.item(1001, Kind::Group, vec![Prop::Children(vec![child])]);
    stage.scene.own(group, FLOW);
    stage.track();
    stage.scene.own(child, SCRIPT);
    stage.scene.release(FLOW, 0.0, stage.now_us);
    stage.track();
    assert!(stage.view(child).visible);
    assert!(!stage.world.items.contains_key(&group));
}

#[test]
fn groups_can_nest_up_to_the_scene_limit() {
    let mut stage = Stage::default();
    let mut parent = stage.item(1000, Kind::Group, vec![]);
    for id in 1001..2999 {
        let next = stage.item(id, Kind::Group, vec![]);
        stage.scene.set(parent, vec![Prop::Children(vec![next])]);
        parent = next;
    }
    let child = stage.block(2999, fixed(100.0, 100.0));
    stage.scene.set(parent, vec![Prop::Children(vec![child])]);
    stage.track();
    close(stage.at(child), [800.0, 600.0]);
    assert_eq!(stage.view(Id(1000)).bounds, stage.view(child).bounds);
}

#[test]
fn a_string_does_not_follow_the_last_position_of_an_unanchored_item() {
    let mut stage = Stage::default();
    let source = stage.block(1000, palm(Role::Right));
    let line = stage.item(
        1001,
        Kind::String,
        vec![
            Prop::From(Point::new(PointNode::Item(source))),
            Prop::To(fixed(600.0, 600.0)),
        ],
    );
    stage.open(Role::Right, [800.0, 600.0]);
    stage.track();
    assert!(stage.view(line).visible);
    stage.lose(Role::Right);
    stage.track();
    assert!(!stage.view(line).visible);
    stage.open(Role::Right, [400.0, 600.0]);
    stage.track();
    close(stage.at(line), [500.0, 600.0]);
}

#[test]
#[ignore = "dev profile timing, run with --ignored --nocapture"]
fn a_scene_frame_with_strings_words_and_sparkles() {
    let mut stage = Stage::default();
    stage.open(Role::Left, [400.0, 600.0]);
    stage.open(Role::Right, [1200.0, 600.0]);
    for i in 0..20 {
        stage.item(
            1000 + i,
            Kind::Text,
            vec![
                Prop::Text(format!("word {i}")),
                Prop::At(palm(if i % 2 == 0 { Role::Left } else { Role::Right })),
                offset(i as f32 * 15.0, 0.0),
            ],
        );
    }
    for i in 0..6 {
        stage.item(
            1100 + i,
            Kind::String,
            vec![
                Prop::From(palm(Role::Left)),
                Prop::To(palm(Role::Right)),
                offset(0.0, i as f32 * 30.0),
            ],
        );
    }
    stage.track();
    let mut out = handos_render::DisplayList::default();
    let mut elapsed = std::time::Duration::ZERO;
    // Each batch starts with one fresh burst. Even the shortest lived particles survive it.
    for batch in 0..101 {
        stage.now_us += 2_000_000;
        for i in 0..3 {
            stage.scene.pluck(Id(1100 + i), 0.5, 1.0, stage.now_us);
        }
        stage.scene.burst(
            Burst {
                at: [800.0, 600.0],
                color: [1.0; 4],
                count: 200,
                speed: 500.0,
                life: 2.0,
                size: 5.0,
                gravity: 200.0,
            },
            stage.now_us,
        );
        let start = std::time::Instant::now();
        for _ in 0..25 {
            stage.track();
            out.0.clear();
            stage
                .scene
                .render(&stage.world, stage.now_us, &mut Chars, &mut out);
            std::hint::black_box(&out);
        }
        if batch > 0 {
            elapsed += start.elapsed();
        }
    }
    assert_eq!(
        out.0
            .iter()
            .filter(|p| matches!(p, Prim::Glow { bend, .. } if *bend != [0.0;3]))
            .count(),
        3
    );
    assert_eq!(
        out.0
            .iter()
            .filter(|p| matches!(p, Prim::Dot { .. }))
            .count(),
        400 + 84
    );
    eprintln!("track + views + render, mean {:?}", elapsed / 2500);
}

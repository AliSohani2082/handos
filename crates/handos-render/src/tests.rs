//! What the software rasteriser and the text engine put on screen.

use std::sync::Arc;

use handos_model::{
    P2, Rgba,
    item::{ImageData, TextAlign},
};

use crate::{
    Canvas, DisplayList, Measure, Panel, Prim, TextEngine, TextRun,
    bitmap::Images,
    instance::{Frame, MAX_INSTANCES},
    showcase,
    type_engine::PIXEL_BUDGET,
};

const SIDE: u32 = 120;
const RED: Rgba = [1.0, 0.0, 0.0, 1.0];
const GREEN: Rgba = [0.0, 1.0, 0.0, 1.0];
const BLUE: Rgba = [0.0, 0.0, 1.0, 1.0];
const WHITE: Rgba = [1.0; 4];
const CLEAR: Rgba = [0.0; 4];

fn draw(prims: impl IntoIterator<Item = Prim>) -> Canvas {
    let mut canvas = Canvas::new(SIDE, SIDE);
    canvas.draw(&prims.into_iter().collect(), 1.0, &mut TextEngine::new());
    canvas
}

fn at(canvas: &Canvas, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIDE + x) * 4) as usize;
    canvas.pixels()[i..i + 4].try_into().unwrap()
}

fn alpha(canvas: &Canvas, x: u32, y: u32) -> u8 {
    at(canvas, x, y)[3]
}

/// Every pixel with any ink, as `(x, y, alpha)`.
fn ink(canvas: &Canvas, width: u32) -> impl Iterator<Item = (u32, u32, u8)> + '_ {
    let pixels = canvas.pixels().as_chunks::<4>().0.iter().enumerate();
    pixels
        .filter(|(_, p)| p[3] > 0)
        .map(move |(i, p)| (i as u32 % width, i as u32 / width, p[3]))
}

/// `[left, top, right, bottom]` of the inked pixels, edges included.
fn ink_box(canvas: &Canvas, width: u32) -> Option<[u32; 4]> {
    ink(canvas, width).fold(None, |b, (x, y, _)| {
        let [l, t, r, m] = b.unwrap_or([x, y, x + 1, y + 1]);
        Some([l.min(x), t.min(y), r.max(x + 1), m.max(y + 1)])
    })
}

fn panel(center: P2, size: P2) -> Panel {
    Panel {
        center,
        size,
        rotation: 0.0,
        radius: 0.0,
        fill: RED,
        border: CLEAR,
        border_width: 0.0,
        glow: 0.0,
    }
}

fn line(a: P2, b: P2, width: f32, rgba: Rgba) -> Prim {
    Prim::Line { a, b, width, rgba }
}

fn string(a: P2, b: P2, glow: f32, bend: [f32; 3]) -> Prim {
    Prim::Glow {
        a,
        b,
        width: 4.0,
        glow,
        bend,
        rgba: BLUE,
    }
}

fn band(waist: f32) -> Prim {
    Prim::Band {
        a: [20.0, 60.0],
        b: [100.0, 60.0],
        ra: 12.0,
        rb: 8.0,
        waist,
        rgba: GREEN,
    }
}

/// Left half red and right half blue.
fn two_colours(width: u32, height: u32) -> Arc<ImageData> {
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|i| {
            if i % width < width / 2 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        })
        .collect();
    Arc::new(ImageData::new(width, height, pixels).unwrap())
}

fn image(image: Arc<ImageData>, size: P2) -> Prim {
    Prim::Image {
        image,
        center: [60.0, 60.0],
        size,
        rotation: 0.0,
        radius: 0.0,
        opacity: 1.0,
        crop: [0.0, 0.0, 1.0, 1.0],
    }
}

#[test]
fn a_line_has_its_width_colour_and_round_ends() {
    let c = draw([line([30.0, 60.0], [90.0, 60.0], 10.0, RED)]);
    assert_eq!(at(&c, 60, 60), [255, 0, 0, 255]);
    assert_eq!(alpha(&c, 60, 56), 255);
    assert_eq!(alpha(&c, 60, 66), 0);
    assert_eq!(alpha(&c, 26, 60), 255, "the cap reaches past the end");
    assert_eq!(alpha(&c, 25, 55), 0, "the cap is round, not square");
}

#[test]
fn a_dot_is_a_disc_and_translucent_colour_is_premultiplied() {
    let c = draw([Prim::Dot {
        at: [60.0, 60.0],
        radius: 10.0,
        rgba: [1.0, 0.5, 0.0, 0.5],
    }]);
    assert_eq!(at(&c, 60, 60), [128, 64, 0, 128]);
    assert_eq!(alpha(&c, 68, 68), 0);
}

#[test]
fn a_glowing_string_has_a_pale_core_and_a_halo_that_dies_out() {
    let c = draw([string([10.0, 60.0], [110.0, 60.0], 20.0, [0.0; 3])]);
    let core = at(&c, 60, 60);
    assert_eq!(core[3], 255);
    assert!(
        core[0] > 60 && core[2] == 255,
        "whiter than pure blue: {core:?}"
    );
    let halo: Vec<u8> = (63..82).map(|y| alpha(&c, 60, y)).collect();
    assert!(halo.windows(2).all(|w| w[0] >= w[1]), "{halo:?}");
    assert!(halo[0] > 80 && halo[0] < 200, "{halo:?}");
    assert_eq!(alpha(&c, 60, 83), 0, "nothing beyond the reach of the glow");
}

#[test]
fn a_band_is_thinnest_halfway() {
    let height = |c: &Canvas, x| (0..SIDE).filter(|&y| alpha(c, x, y) > 127).count();
    let c = draw([band(0.8)]);
    assert!(height(&c, 60) < height(&c, 95));
    assert!(height(&c, 95) < height(&c, 25));
    assert!(height(&draw([band(0.0)]), 60) > height(&c, 60));
    assert_eq!(alpha(&c, 10, 60), 255, "the disc at a is round");
    assert_eq!(alpha(&c, 6, 60), 0);
}

#[test]
fn a_rect_has_an_inside_border_rounded_corners_and_turns() {
    let c = draw([Prim::Rect(Panel {
        radius: 15.0,
        border: GREEN,
        border_width: 4.0,
        ..panel([60.0, 60.0], [80.0, 40.0])
    })]);
    assert_eq!(at(&c, 60, 60), [255, 0, 0, 255]);
    assert_eq!(at(&c, 60, 41), [0, 255, 0, 255]);
    assert_eq!(alpha(&c, 60, 38), 0, "the border does not grow the box");
    assert_eq!(alpha(&c, 21, 41), 0, "the corner is cut");

    let turned = draw([Prim::Rect(Panel {
        rotation: std::f32::consts::FRAC_PI_2,
        ..panel([60.0, 60.0], [80.0, 20.0])
    })]);
    assert_eq!(alpha(&turned, 60, 25), 255);
    assert_eq!(alpha(&turned, 25, 60), 0);
}

#[test]
fn a_corner_radius_is_held_to_half_the_shorter_side() {
    let c = draw([Prim::Rect(Panel {
        radius: 500.0,
        ..panel([60.0, 60.0], [80.0, 20.0])
    })]);
    assert_eq!(alpha(&c, 60, 60), 255);
    assert_eq!(alpha(&c, 22, 60), 255);
    assert_eq!(alpha(&c, 22, 52), 0);
}

#[test]
fn an_ellipse_keeps_its_border_width_when_it_is_long() {
    let c = draw([Prim::Ellipse {
        panel: Panel {
            fill: CLEAR,
            border: WHITE,
            border_width: 6.0,
            ..panel([60.0, 60.0], [110.0, 30.0])
        },
        sweep: 1.0,
    }]);
    let thick = |x: u32, range: std::ops::Range<u32>| -> u32 {
        range.map(|y| u32::from(alpha(&c, x, y))).sum::<u32>() / 255
    };
    assert!(
        (5..=7).contains(&thick(60, 40..60)),
        "{}",
        thick(60, 40..60)
    );
    let side: u32 = (0..30).map(|x| u32::from(alpha(&c, x, 60))).sum::<u32>() / 255;
    assert!((5..=7).contains(&side), "{side}");
    assert_eq!(alpha(&c, 60, 60), 0);
    assert_eq!(alpha(&c, 8, 47), 0);
}

#[test]
fn a_sweep_draws_the_border_clockwise_from_the_top_over_a_whole_fill() {
    let ring = |sweep| {
        draw([Prim::Ellipse {
            panel: Panel {
                fill: RED,
                border: GREEN,
                border_width: 8.0,
                ..panel([60.0, 60.0], [80.0, 80.0])
            },
            sweep,
        }])
    };
    // Top right, bottom right, bottom left and top left of the border.
    let at_quarters =
        |c: &Canvas| [[85, 35], [85, 85], [35, 85], [35, 35]].map(|[x, y]| at(c, x, y)[1] == 255);
    assert_eq!(at_quarters(&ring(0.0)), [false; 4]);
    assert_eq!(at_quarters(&ring(0.25)), [true, false, false, false]);
    assert_eq!(at_quarters(&ring(0.5)), [true, true, false, false]);
    assert_eq!(at_quarters(&ring(0.75)), [true, true, true, false]);
    assert_eq!(at_quarters(&ring(1.0)), [true; 4]);
    assert_eq!(at(&ring(0.25), 35, 85), [255, 0, 0, 255], "the fill stays");
}

#[test]
fn an_image_is_cropped_rounded_turned_and_faded() {
    let source = two_colours(40, 40);
    let whole = draw([image(source.clone(), [80.0, 80.0])]);
    assert_eq!(at(&whole, 30, 60), [255, 0, 0, 255]);
    assert_eq!(at(&whole, 90, 60), [0, 0, 255, 255]);
    assert_eq!(alpha(&whole, 10, 60), 0);

    let Prim::Image { .. } = image(source.clone(), [80.0, 80.0]) else {
        unreachable!()
    };
    let changed = draw([Prim::Image {
        image: source,
        center: [60.0, 60.0],
        size: [80.0, 80.0],
        rotation: std::f32::consts::PI,
        radius: 30.0,
        opacity: 0.5,
        crop: [0.5, 0.0, 1.0, 1.0],
    }]);
    assert_eq!(at(&changed, 30, 60), [0, 0, 128, 128], "only the blue half");
    assert_eq!(at(&changed, 90, 60), [0, 0, 128, 128]);
    assert_eq!(alpha(&changed, 22, 22), 0, "the corner is cut");
}

#[test]
fn a_thumbnail_of_fine_stripes_is_their_average() {
    let pixels: Vec<u8> = (0..512u32 * 512)
        .flat_map(|i| [if i % 2 == 0 { 255 } else { 0 }, 0, 0, 255])
        .collect();
    let stripes = Arc::new(ImageData::new(512, 512, pixels).unwrap());
    let c = draw([image(stripes, [32.0, 32.0])]);
    for x in 46..74 {
        assert!(at(&c, x, 60)[0].abs_diff(128) <= 2, "{:?}", at(&c, x, 60));
    }
}

#[test]
fn no_image_copy_is_wider_than_a_texture_may_be() {
    let wide = ImageData::new(8192, 2, vec![255; 8192 * 2 * 4]).unwrap();
    let copy = Images::default()
        .get(&wide, [8192.0, 2.0], [0.0, 0.0, 1.0, 1.0])
        .unwrap();
    assert_eq!((copy.width, copy.height), (4096, 2));
}

#[test]
fn later_prims_cover_earlier_ones_whatever_they_are() {
    let dot = |rgba| Prim::Dot {
        at: [60.0, 60.0],
        radius: 8.0,
        rgba,
    };
    let picture = image(two_colours(8, 8), [60.0, 60.0]);
    let block = |rgba| text_prim(run("████", 30.0), [60.0, 60.0], rgba);
    let middle = |prims: Vec<Prim>| at(&draw(prims), 55, 60);
    assert_eq!(middle(vec![dot(GREEN), picture.clone()]), [255, 0, 0, 255]);
    assert_eq!(middle(vec![picture.clone(), dot(GREEN)]), [0, 255, 0, 255]);
    let mut engine = TextEngine::new();
    if engine
        .glyphs(&run("█", 30.0))
        .iter()
        .any(|g| g.glyph_id == 0)
    {
        eprintln!("skipping the text layers, no font has a full block");
        return;
    }
    let sandwich = vec![dot(GREEN), block(BLUE), picture.clone()];
    assert_eq!(middle(sandwich), [255, 0, 0, 255]);
    assert_eq!(middle(vec![picture, block(BLUE)]), [0, 0, 255, 255]);
    assert_eq!(
        middle(vec![block(BLUE), dot(GREEN), block(RED)]),
        [255, 0, 0, 255]
    );
}

#[test]
fn fading_a_prim_fades_its_pixels() {
    let full = draw([line([30.0, 60.0], [90.0, 60.0], 10.0, RED)]);
    let half = draw([line([30.0, 60.0], [90.0, 60.0], 10.0, RED).faded(0.5)]);
    assert_eq!(at(&half, 60, 60), [128, 0, 0, 128]);
    assert_eq!(alpha(&full, 60, 60), 255);
    let gone = draw([image(two_colours(8, 8), [40.0, 40.0]).faded(0.0)]);
    assert_eq!(ink_box(&gone, SIDE), None);
}

#[test]
fn a_bend_moves_the_middle_of_a_string_to_its_right() {
    let c = draw([string([10.0, 40.0], [110.0, 40.0], 0.0, [30.0, 0.0, 0.0])]);
    assert_eq!(
        alpha(&c, 60, 70),
        255,
        "right of left-to-right is downwards"
    );
    assert_eq!(alpha(&c, 60, 40), 0);
    assert_eq!(alpha(&c, 10, 40), 255, "the ends stay");
    let down = draw([string([80.0, 10.0], [80.0, 110.0], 0.0, [30.0, 0.0, 0.0])]);
    assert_eq!(alpha(&down, 50, 60), 255, "right of downwards is leftwards");
}

/// How far a pixel centre is from the true bent centre line, by walking along it.
fn distance_to_string(p: P2, a: P2, b: P2, bend: [f32; 3]) -> f32 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let length = along[0].hypot(along[1]);
    let right = [-along[1] / length, along[0] / length];
    (0..=4000)
        .map(|i| {
            let t = i as f32 / 4000.0;
            let off: f32 = (0..3)
                .map(|k| bend[k] * ((k + 1) as f32 * std::f32::consts::PI * t).sin())
                .sum();
            (p[0] - a[0] - along[0] * t - right[0] * off)
                .hypot(p[1] - a[1] - along[1] * t - right[1] * off)
        })
        .fold(f32::MAX, f32::min)
}

#[test]
fn a_steeply_bent_string_is_equally_thick_everywhere() {
    for bend in [[35.0, 0.0, 0.0], [14.0, -12.0, 11.0], [0.0, 0.0, 30.0]] {
        let (a, b) = ([10.0, 45.0], [110.0, 75.0]);
        let c = draw([string(a, b, 0.0, bend)]);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let d = distance_to_string([x as f32 + 0.5, y as f32 + 0.5], a, b, bend);
                if d < 1.0 {
                    assert!(alpha(&c, x, y) > 200, "a gap at {x},{y} of {bend:?}");
                }
                if d > 4.0 {
                    assert_eq!(alpha(&c, x, y), 0, "stray ink at {x},{y} of {bend:?}");
                }
            }
        }
    }
}

#[test]
fn a_short_plucked_string_throws_no_halo_where_it_is_not() {
    // Ten times the swing the scene allows a string this short.
    let (a, b, bend) = ([30.0, 40.0], [90.0, 40.0], [14.0, -7.0, 4.0]);
    let c = draw([string(a, b, 20.0, bend)]);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let d = distance_to_string([x as f32 + 0.5, y as f32 + 0.5], a, b, bend) - 2.0;
            let level = (1.0 - d.max(0.0) / 20.0).max(0.0);
            let halo = 0.55 * level * level * level * 255.0;
            if d > 1.0 {
                let got = f32::from(alpha(&c, x, y));
                assert!((got - halo).abs() < 16.0, "{got} for {halo} at {x},{y}");
            }
        }
    }
}

#[test]
fn shapes_stay_inside_their_bounds() {
    let shapes = [
        line([30.0, 40.0], [85.0, 77.0], 9.0, RED),
        Prim::Dot {
            at: [60.5, 60.25],
            radius: 7.3,
            rgba: RED,
        },
        string([40.0, 70.0], [80.0, 52.0], 12.0, [9.0, -6.0, 4.0]),
        string([60.0, 60.0], [60.0, 60.0], 12.0, [9.0, 0.0, 0.0]),
        string([30.0, 60.0], [90.0, 60.0], -30.0, [0.0; 3]),
        band(0.5),
        Prim::Rect(Panel {
            rotation: 0.7,
            radius: 6.0,
            border: GREEN,
            border_width: 3.0,
            glow: 11.0,
            ..panel([60.0, 60.0], [50.0, 24.0])
        }),
        Prim::Ellipse {
            panel: Panel {
                rotation: -1.1,
                border: GREEN,
                border_width: 5.0,
                glow: 9.0,
                ..panel([58.0, 62.0], [62.0, 18.0])
            },
            sweep: 0.7,
        },
        Prim::Image {
            image: two_colours(9, 9),
            center: [60.0, 60.0],
            size: [41.0, 23.0],
            rotation: 0.5,
            radius: 0.0,
            opacity: 1.0,
            crop: [0.0, 0.0, 1.0, 1.0],
        },
    ];
    for shape in shapes {
        let [l, t, r, b] = shape.bounds();
        let c = draw([shape.clone()]);
        assert!(ink_box(&c, SIDE).is_some(), "{shape:?} drew nothing");
        for (x, y, _) in ink(&c, SIDE) {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            assert!(x >= l && x <= r && y >= t && y <= b, "{shape:?} at {x},{y}");
        }
    }
}

#[test]
fn zero_sized_and_nonsense_prims_draw_nothing_and_never_panic() {
    let nan = f32::NAN;
    let huge = f32::MAX;
    let dot = |at, radius| Prim::Dot {
        at,
        radius,
        rgba: RED,
    };
    let text = |scale, rotation, center| Prim::Text {
        run: Arc::new(run("hi", 20.0)),
        center,
        scale,
        rotation,
        rgba: RED,
    };
    let invisible = [
        dot([60.0, 60.0], 0.0),
        dot([60.0, 60.0], -4.0),
        dot([nan, 60.0], 4.0),
        dot([60.0, 60.0], f32::INFINITY),
        line([nan, nan], [1.0, 1.0], 4.0, RED),
        line([10.0, 10.0], [50.0, 50.0], 4.0, [nan; 4]),
        string([60.0, 60.0], [nan, 60.0], 5.0, [0.0; 3]),
        string([10.0, 60.0], [90.0, 60.0], 5.0, [nan, 0.0, 0.0]),
        Prim::Rect(panel([60.0, 60.0], [0.0, 30.0])),
        Prim::Rect(panel([60.0, 60.0], [-30.0, 30.0])),
        Prim::Rect(Panel {
            rotation: nan,
            ..panel([60.0, 60.0], [30.0, 30.0])
        }),
        Prim::Ellipse {
            panel: panel([60.0, 60.0], [30.0, 0.0]),
            sweep: 0.5,
        },
        image(two_colours(4, 4), [0.0, 10.0]),
        image(two_colours(4, 4), [nan, 10.0]),
        image(
            Arc::new(ImageData {
                id: 0,
                width: 100,
                height: 100,
                scale: 1.0,
                rgba: Arc::from([0u8; 4]),
            }),
            [40.0, 40.0],
        ),
        text(0.0, 0.0, [60.0, 60.0]),
        text(nan, 0.0, [60.0, 60.0]),
        text(1.0, nan, [60.0, 60.0]),
        text(1.0, 0.0, [nan, 60.0]),
    ];
    for prim in invisible {
        assert_eq!(ink_box(&draw([prim.clone()]), SIDE), None, "{prim:?}");
    }
    // These may draw something; they only have to come back.
    draw([
        dot([huge, -huge], huge),
        line([-huge, 0.0], [huge, 0.0], 4.0, RED),
        string([0.0, 60.0], [0.001, 60.0], huge, [huge, -huge, huge]),
        Prim::Rect(panel([0.0, 0.0], [huge, huge])),
        Prim::Ellipse {
            panel: panel([0.0, 0.0], [1e30, 1e-30]),
            sweep: nan,
        },
        image(two_colours(4, 4), [1e30, 1e-30]),
        text(1e30, 1e30, [60.0, 60.0]),
    ]);
}

#[test]
fn an_empty_canvas_an_empty_list_and_a_bad_scale_are_harmless() {
    let mut engine = TextEngine::new();
    for (w, h) in [(0, 0), (0, 10), (u32::MAX, u32::MAX)] {
        let mut canvas = Canvas::new(w, h);
        canvas.draw(&showcase::scene(), 1.0, &mut engine);
        assert!(canvas.pixels().is_empty());
    }
    let mut canvas = Canvas::new(SIDE, SIDE);
    canvas.draw(&showcase::scene(), 1.0, &mut engine);
    canvas.draw(&DisplayList::default(), 1.0, &mut engine);
    assert_eq!(ink_box(&canvas, SIDE), None, "an empty list clears");
    for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        canvas.draw(&showcase::scene(), scale, &mut engine);
        assert_eq!(ink_box(&canvas, SIDE), None, "scale {scale}");
    }
}

#[test]
fn a_huge_list_is_cut_off_and_not_fatal() {
    let dot = Prim::Dot {
        at: [5.0, 5.0],
        radius: 1.0,
        rgba: RED,
    };
    let list = DisplayList(vec![dot; MAX_INSTANCES + 10]);
    let mut frame = Frame::default();
    frame.prepare(&list, 1.0, &mut TextEngine::new());
    assert_eq!(frame.instances.len(), MAX_INSTANCES);
    assert_eq!(frame.batches.len(), 1);
}

#[test]
fn the_scale_places_and_sizes_shapes() {
    let mut canvas = Canvas::new(SIDE, SIDE);
    let list = DisplayList(vec![Prim::Rect(panel([30.0, 30.0], [20.0, 20.0]))]);
    canvas.draw(&list, 2.0, &mut TextEngine::new());
    assert_eq!(ink_box(&canvas, SIDE), Some([40, 40, 80, 80]));
}

#[test]
fn compositing_puts_an_opaque_background_behind() {
    let c = draw([line([30.0, 60.0], [90.0, 60.0], 10.0, [1.0, 0.0, 0.0, 0.5])]);
    let mut out = [0, 0, 200, 255].repeat(c.pixels().len() / 4);
    c.over(&mut out);
    let i = ((60 * SIDE + 60) * 4) as usize;
    assert_eq!(out[i..i + 4], [128, 0, 100, 255]);
    assert_eq!(out[..4], [0, 0, 200, 255]);
    assert_eq!(alpha(&c, 60, 60), 128, "the frame itself is left alone");
}

fn run(text: &str, size: f32) -> TextRun {
    TextRun {
        text: text.into(),
        font: None,
        size,
        max_width: None,
        align: TextAlign::Left,
    }
}

fn text_prim(run: TextRun, center: P2, rgba: Rgba) -> Prim {
    Prim::Text {
        run: Arc::new(run),
        center,
        scale: 1.0,
        rotation: 0.0,
        rgba,
    }
}

/// `false`, with a message, when no font has every letter of `text`.
fn readable(engine: &mut TextEngine, text: &str) -> bool {
    let glyphs = engine.glyphs(&run(text, 20.0));
    let found = !glyphs.is_empty() && glyphs.iter().all(|g| g.glyph_id != 0);
    if !found {
        eprintln!("skipping, no font here has the glyphs of {text:?}");
    }
    found
}

#[test]
fn a_note_name_has_a_width_and_draws() {
    let mut engine = TextEngine::new();
    if !readable(&mut engine, "E♭5") {
        return;
    }
    let note = run("E♭5", 24.0);
    let [w, h] = engine.measure(&note);
    assert!(w > 24.0 && w < 72.0, "{w}");
    assert!((h - 24.0 * 1.3).abs() < 0.5, "{h}");
    let c = draw([text_prim(note, [60.0, 60.0], GREEN)]);
    let [l, t, r, b] = ink_box(&c, SIDE).unwrap();
    assert!(l as f32 >= 60.0 - w / 2.0 - 1.0 && r as f32 <= 60.0 + w / 2.0 + 1.0);
    assert!(t as f32 >= 60.0 - h / 2.0 - 1.0 && b as f32 <= 60.0 + h / 2.0 + 1.0);
    assert!(ink(&c, SIDE).any(|(x, y, a)| a == 255 && at(&c, x, y) == [0, 255, 0, 255]));
}

#[test]
fn persian_letters_join_and_run_right_to_left() {
    let mut engine = TextEngine::new();
    if !readable(&mut engine, "سلام") {
        return;
    }
    let word = engine.glyphs(&run("سلام", 30.0));
    let apart: Vec<u16> = "سلام"
        .chars()
        .flat_map(|c| engine.glyphs(&run(&c.to_string(), 30.0)))
        .map(|g| g.glyph_id)
        .collect();
    assert!(
        word.iter().any(|g| !apart.contains(&g.glyph_id)),
        "no joined form: {apart:?}"
    );
    let x_of = |byte| word.iter().find(|g| g.start == byte).unwrap().x;
    assert!(x_of(0) > x_of(2), "the first letter is on the right");

    // Mixed with Latin and digits, each keeps its own direction.
    let mixed = engine.glyphs(&run("ab سلام 12", 30.0));
    let x_of = |byte| mixed.iter().find(|g| g.start == byte).unwrap().x;
    assert!(x_of(0) < x_of(1) && x_of(12) < x_of(13));
    assert!(x_of(3) > x_of(5));
}

#[test]
fn wrapped_text_is_narrower_taller_and_inside_its_box() {
    let mut engine = TextEngine::new();
    for text in [
        "one two three four five six",
        "این یک متن فارسی بلند است که می‌شکند",
    ] {
        if !readable(&mut engine, "a") || !readable(&mut engine, "متن") {
            return;
        }
        let long = run(text, 14.0);
        let [one, line] = engine.measure(&long);
        for align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
            let wrapped = TextRun {
                max_width: Some(90.0),
                align,
                ..long.clone()
            };
            let [w, h] = engine.measure(&wrapped);
            assert!(w <= 90.0 && w < one && h >= 2.0 * line - 0.5, "{w} {h}");
            let c = draw([text_prim(wrapped, [60.0, 60.0], WHITE)]);
            let [l, _, r, _] = ink_box(&c, SIDE).unwrap();
            assert!(
                l as f32 >= 60.0 - w / 2.0 - 2.0 && r as f32 <= 60.0 + w / 2.0 + 2.0,
                "{text}: {l}..{r} in a block {w} wide"
            );
        }
    }
}

#[test]
fn a_short_line_is_aligned_within_the_block() {
    let mut engine = TextEngine::new();
    if !readable(&mut engine, "Wi") {
        return;
    }
    // The left edge of the second line.
    let mut start = |align| {
        let lines = TextRun {
            align,
            ..run("WWWWWW\ni", 14.0)
        };
        let glyphs = engine.glyphs(&lines);
        glyphs.last().unwrap().x
    };
    let [left, center, right] =
        [TextAlign::Left, TextAlign::Center, TextAlign::Right].map(&mut start);
    assert_eq!(left, 0.0);
    assert!(left < center && center < right);
    assert!((center * 2.0 - right).abs() < 0.01);
}

#[test]
fn text_that_only_moves_fades_or_turns_is_neither_shaped_nor_painted_again() {
    let mut engine = TextEngine::new();
    if !readable(&mut engine, "moving") {
        return;
    }
    let mut frame = Frame::default();
    let label = Arc::new(run("moving", 20.0));
    let mut show = |engine: &mut TextEngine, center, scale, rotation, rgba| {
        let prim = Prim::Text {
            run: label.clone(),
            center,
            scale,
            rotation,
            rgba,
        };
        frame.prepare(&DisplayList(vec![prim]), 1.0, engine);
        frame.batches[0].bitmap.clone().unwrap()
    };
    let first = show(&mut engine, [60.0, 60.0], 1.0, 0.0, RED);
    let (shapes, paints) = (engine.shapes, engine.paints);
    let moved = show(&mut engine, [20.3, 90.7], 1.0, 0.4, [0.0, 1.0, 0.0, 0.2]);
    assert_eq!((engine.shapes, engine.paints), (shapes, paints));
    assert!(Arc::ptr_eq(&first, &moved));

    // A new size paints again but does not shape again, and sizes are quantised.
    for i in 0..1000 {
        let scale = 1.0 + i as f32 * 0.001;
        show(&mut engine, [60.0, 60.0], scale, 0.0, RED);
    }
    assert_eq!(engine.shapes, shapes);
    assert!(engine.paints - paints <= 81, "{}", engine.paints - paints);
}

#[test]
fn text_stays_sharp_at_a_fractional_output_scale() {
    let mut engine = TextEngine::new();
    if !readable(&mut engine, "sharp") {
        return;
    }
    let mut frame = Frame::default();
    let list = DisplayList(vec![text_prim(run("sharp", 13.0), [60.0, 60.0], RED)]);
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        frame.prepare(&list, scale, &mut engine);
        let quad = frame.instances[0];
        let bitmap = frame.batches[0].bitmap.as_ref().unwrap();
        assert_eq!(quad.half[0] * 2.0, bitmap.width as f32, "at {scale}");
        assert_eq!((quad.center[0] - quad.half[0]).fract(), 0.0, "at {scale}");
    }
}

#[test]
fn the_glyph_cache_stays_within_its_budget() {
    let mut engine = TextEngine::new();
    if !readable(&mut engine, "W") {
        return;
    }
    let mut frame = Frame::default();
    for i in 0..40 {
        let text = format!("{}{}", i, "W".repeat(30));
        let list = DisplayList(vec![text_prim(run(&text, 90.0), [0.0; 2], RED)]);
        frame.prepare(&list, 1.0, &mut engine);
        assert!(engine.pixel_bytes() <= PIXEL_BUDGET);
    }
    assert!(engine.pixel_bytes() > PIXEL_BUDGET / 2, "it did fill up");

    // A block larger than the whole cache is drawn from a smaller mask, painted only once.
    let wall = run(&"WWWWWWWWWW ".repeat(40), 200.0);
    let wall = TextRun {
        max_width: Some(2000.0),
        ..wall
    };
    let list = DisplayList(vec![text_prim(wall, [0.0; 2], RED)]);
    frame.prepare(&list, 1.0, &mut engine);
    assert!(!frame.instances.is_empty());
    assert!(engine.pixel_bytes() <= PIXEL_BUDGET);
    let paints = engine.paints;
    frame.prepare(&list, 1.0, &mut engine);
    assert_eq!(engine.paints, paints);
}

#[test]
fn a_missing_font_family_or_glyph_still_leaves_something_readable() {
    let mut engine = TextEngine::new();
    if !readable(&mut engine, "hello") {
        return;
    }
    let lost = TextRun {
        font: Some("No Such Family 7".into()),
        ..run("hello", 20.0)
    };
    assert!(engine.measure(&lost)[0] > 0.0);
    assert!(ink_box(&draw([text_prim(lost, [60.0, 60.0], RED)]), SIDE).is_some());
    // A private-use character that no font is likely to have.
    draw([text_prim(run("\u{10FFFD}", 20.0), [60.0, 60.0], RED)]);
}

#[test]
fn empty_and_nonsense_runs_measure_nothing_or_something_finite() {
    let mut engine = TextEngine::new();
    for nonsense in [
        run("", 20.0),
        run("x", 0.0),
        run("x", -3.0),
        run("x", f32::NAN),
        run("x", f32::INFINITY),
        run(&"x".repeat(100_000), 20.0),
        TextRun {
            max_width: Some(f32::NAN),
            ..run("x", 20.0)
        },
        TextRun {
            max_width: Some(0.0),
            ..run("x", 20.0)
        },
    ] {
        assert_eq!(engine.measure(&nonsense), [0.0; 2]);
        draw([text_prim(nonsense, [60.0, 60.0], RED)]);
    }
    for odd in [
        run("\n\n", 20.0),
        run("   ", 20.0),
        run("a\u{202E}b\0\t\u{301}\u{301}", 20.0),
        run("x", 16384.0),
        run("words that must wrap", 0.01),
        TextRun {
            max_width: Some(0.001),
            ..run("words that must wrap", 20.0)
        },
    ] {
        assert!(engine.measure(&odd).iter().all(|n| n.is_finite()));
        draw([text_prim(odd, [60.0, 60.0], RED)]);
    }
}

/// The load the brief sets: two skeletons, four glow strings, ten labels and a hundred dots.
fn busy_scene() -> DisplayList {
    let points: [P2; 21] = std::array::from_fn(|i| {
        let finger = (i.saturating_sub(1) / 4) as f32;
        let joint = ((i + 3) % 4) as f32;
        [260.0 + finger * 38.0, 560.0 - joint * 55.0 - finger * 6.0]
    });
    let mut list = DisplayList::default();
    for shift in [0.0, 560.0] {
        let hand = points.map(|[x, y]| [x + shift, y]);
        list.extend(crate::skeleton(&hand, crate::Style::overlay()));
    }
    list.extend((0..4).map(|i| {
        let y = 120.0 + 90.0 * i as f32;
        string([200.0, y], [1080.0, y + 60.0], 20.0, [24.0, -9.0, 4.0])
    }));
    list.extend((0..10).map(|i| {
        let center = [90.0 + 120.0 * i as f32, 60.0];
        text_prim(run(&format!("Label {i}"), 20.0), center, WHITE)
    }));
    list.extend((0..100).map(|i| Prim::Dot {
        at: [(i * 97 % 1280) as f32, (i * 53 % 720) as f32],
        radius: 3.0,
        rgba: WHITE,
    }));
    list
}

#[test]
#[ignore = "prints how long a software frame takes"]
fn time_software_frames() {
    let mut engine = TextEngine::new();
    let mut canvas = Canvas::new(1280, 720);
    let showcase_scale = 1280.0 / showcase::SIZE[0] as f32;
    for (name, list, scale) in [
        ("showcase", showcase::scene(), showcase_scale),
        ("busy", busy_scene(), 1.0),
    ] {
        canvas.draw(&list, scale, &mut engine);
        let start = std::time::Instant::now();
        for _ in 0..20 {
            canvas.draw(&list, scale, &mut engine);
        }
        let each = start.elapsed() / 20;
        eprintln!("{name}: {each:?} a frame");
    }
}

//! The corner hands: each visible hand drawn small, upright and still in its wrist-fixed frame
//! (`handos_hands::local`), so only the fingers move. The right hand sits in the top-right
//! corner, the left in the top-left. Lines from the thumb tip to the index and middle tips show
//! how close each pinch is, and turn green while that click (left: index, right: middle) is on.

use handos_hands::{
    Role,
    local::{Local, fixed_palm},
};
use handos_platform::Prim;
use handos_render::{Style, skeleton, text::text_centered};

/// One pinch as the widget shows it: strength 0 (open) to 1 (closed), and whether it is on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PinchView {
    pub strength: Option<f32>,
    pub active: bool,
}

const PANEL: [f32; 4] = [0.05, 0.06, 0.08, 0.72];
const GREY: [f32; 4] = [0.75, 0.78, 0.82, 0.9];
const YELLOW: [f32; 4] = [1.0, 0.85, 0.25, 1.0];
const GREEN: [f32; 4] = [0.3, 0.9, 0.45, 1.0];
const DIM: [f32; 4] = [0.6, 0.63, 0.68, 0.7];
/// Wrist to middle fingertip of an open hand, in hand units, with room to spare.
const HAND_HEIGHT_HU: f32 = 3.2;

fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// One hand on an output `size` logical pixels big. `clicks`: this hand moves the pointer, so its
/// pinches are left and right clicks.
pub(crate) fn corner(
    local: &Local,
    role: Role,
    pinches: [PinchView; 2],
    clicks: bool,
    size: [f32; 2],
) -> Vec<Prim> {
    let [w, h] = size;
    let s = (h / 1080.0).clamp(0.5, 3.0);
    let (pw, ph) = (210.0 * s, 260.0 * s);
    let margin = 16.0 * s;
    // Below the mode badge in the top right corner, which is as big on a small screen.
    let top = 48.0 * s.max(1.0);
    let left = match role {
        Role::Right => w - pw - margin,
        Role::Left => margin,
    };
    let cx = left + pw / 2.0;
    let mut out = vec![Prim::Line {
        a: [cx, top + pw / 2.0],
        b: [cx, top + ph - pw / 2.0],
        width: pw,
        rgba: PANEL,
    }];
    // Upright: the wrist low in the panel, the middle knuckle straight above it. A left hand
    // was mirrored into the frame; mirror it back so it looks like a left hand.
    let k = ph * 0.6 / HAND_HEIGHT_HU;
    let wrist = [cx, top + ph * 0.71];
    let flip = if role == Role::Left { -1.0 } else { 1.0 };
    let at = |p: [f32; 3]| [wrist[0] + flip * k * p[0], wrist[1] - k * p[1]];
    // The palm is drawn rigid (the measured one wobbles with the depth estimate); only the
    // fingers move.
    let shown = fixed_palm(local);
    let points: [[f32; 2]; 21] = std::array::from_fn(|i| at(shown[i]));
    let style = Style {
        line_width: 2.0,
        joint_radius: 2.5,
        outline_width: 1.0,
        ..Style::overlay()
    }
    .scaled(s);
    out.extend(skeleton(&points, style));
    for (i, tip) in [8usize, 12].into_iter().enumerate() {
        let view = pinches[i];
        let strength = view.strength.unwrap_or(0.0);
        let (rgba, width) = if view.active {
            (GREEN, 5.0 * s)
        } else {
            (mix(GREY, YELLOW, strength), 2.5 * s)
        };
        out.push(Prim::Line {
            a: points[4],
            b: points[tip],
            width,
            rgba,
        });
    }
    let labels: [(&str, PinchView); 2] = if clicks {
        [("LEFT CLICK", pinches[0]), ("RIGHT CLICK", pinches[1])]
    } else {
        [("INDEX", pinches[0]), ("MIDDLE", pinches[1])]
    };
    for (row, (label, view)) in labels.into_iter().enumerate() {
        let rgba = if view.active { GREEN } else { DIM };
        let percent = view
            .strength
            .map_or(String::from("--"), |v| format!("{:.0}%", v * 100.0));
        out.extend(text_centered(
            &format!("{label} {percent}"),
            cx,
            top + ph * 0.77 + row as f32 * 18.0 * s,
            11.0 * s,
            rgba,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use handos_hands::local::PALM;

    use super::*;

    /// An upright open hand in local units.
    fn hand() -> Local {
        let mut l = [[0.0; 3]; 21];
        for (f, x) in [-1.0f32, -0.5, 0.0, 0.5, 0.9].into_iter().enumerate() {
            for j in 0..4 {
                l[1 + f * 4 + j] = [x, 1.0 + j as f32 * 0.8, 0.0];
            }
        }
        l
    }

    fn edges(role: Role) -> (f32, f32) {
        let prims = corner(
            &hand(),
            role,
            [PinchView::default(); 2],
            true,
            [1920.0, 1080.0],
        );
        let xs: Vec<f32> = prims
            .iter()
            .map(|p| match *p {
                Prim::Line { a, .. } => a[0],
                Prim::Dot { at, .. } => at[0],
                _ => unreachable!("the widget draws lines and dots"),
            })
            .collect();
        (
            xs.iter().copied().fold(f32::MAX, f32::min),
            xs.iter().copied().fold(f32::MIN, f32::max),
        )
    }

    #[test]
    fn the_right_hand_sits_top_right_and_the_left_top_left() {
        let (lo, _) = edges(Role::Right);
        assert!(lo > 1920.0 - 240.0, "{lo}");
        let (_, hi) = edges(Role::Left);
        assert!(hi < 240.0, "{hi}");
    }

    #[test]
    fn the_hand_stands_upright_with_the_fingers_above_the_wrist() {
        let prims = corner(
            &hand(),
            Role::Right,
            [PinchView::default(); 2],
            true,
            [1920.0, 1080.0],
        );
        let dots: Vec<[f32; 2]> = prims
            .iter()
            .filter_map(|p| match *p {
                Prim::Dot { at, .. } => Some(at),
                _ => None,
            })
            .collect();
        // The last 21 dots are the joints, in landmark order: the middle tip above the wrist.
        let joints = &dots[dots.len() - 21..];
        assert!(joints[12][1] < joints[0][1]);
    }

    /// The joint dots (the last 21 dots) of a corner hand.
    fn joints(local: &Local) -> Vec<[f32; 2]> {
        let prims = corner(
            local,
            Role::Right,
            [PinchView::default(); 2],
            true,
            [1920.0, 1080.0],
        );
        let dots: Vec<[f32; 2]> = prims
            .iter()
            .filter_map(|p| match *p {
                Prim::Dot { at, .. } => Some(at),
                _ => None,
            })
            .collect();
        dots[dots.len() - 21..].to_vec()
    }

    #[test]
    fn the_palm_stays_put_while_the_measured_one_wobbles() {
        let still = joints(&hand());
        let mut wobbly = hand();
        wobbly[5][0] += 0.2;
        wobbly[17][1] -= 0.3;
        wobbly[1][0] -= 0.15;
        wobbly[8][1] += 0.5; // and a finger really moves
        let moved = joints(&wobbly);
        for &i in &PALM {
            assert_eq!(still[i], moved[i], "palm point {i} moved");
        }
        assert_ne!(still[8], moved[8], "the finger still moves");
    }

    #[test]
    fn an_active_pinch_turns_its_line_green() {
        let on = PinchView {
            strength: Some(1.0),
            active: true,
        };
        let prims = corner(
            &hand(),
            Role::Right,
            [on, PinchView::default()],
            true,
            [1920.0, 1080.0],
        );
        assert!(
            prims
                .iter()
                .any(|p| matches!(*p, Prim::Line { rgba, .. } if rgba == GREEN))
        );
        assert!(prims.len() < 4096);
    }
}

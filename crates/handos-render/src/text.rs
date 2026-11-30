//! A tiny stroke font for on-screen guidance (calibration), drawn with `Prim::Line`.
//!
//! Uppercase ASCII letters, digits and a little punctuation on a 4×6 grid; lowercase is drawn
//! as uppercase and anything else as a small box. This is a stopgap until M3's shaped text: no
//! kerning, no shaping, no scripts other than Latin.

use crate::Prim;

/// Glyph advance in grid units (4 wide plus 2 spacing); a glyph is 6 units tall.
const ADVANCE: f32 = 6.0;
const HEIGHT: f32 = 6.0;

/// Strokes as `x,y x,y …` polylines separated by `|`, on a grid 0..4 wide and 0..6 tall
/// (y grows downwards, the baseline is at 6).
const GLYPHS: &[(char, &str)] = &[
    ('A', "0,6 0,2 2,0 4,2 4,6|0,4 4,4"),
    ('B', "0,3 0,0 3,0 4,1 4,2 3,3 0,3 0,6 3,6 4,5 4,4 3,3"),
    ('C', "4,1 3,0 1,0 0,1 0,5 1,6 3,6 4,5"),
    ('D', "0,0 0,6 2,6 4,4 4,2 2,0 0,0"),
    ('E', "4,0 0,0 0,6 4,6|0,3 3,3"),
    ('F', "4,0 0,0 0,6|0,3 3,3"),
    ('G', "4,1 3,0 1,0 0,1 0,5 1,6 3,6 4,5 4,3 2,3"),
    ('H', "0,0 0,6|4,0 4,6|0,3 4,3"),
    ('I', "1,0 3,0|2,0 2,6|1,6 3,6"),
    ('J', "4,0 4,5 3,6 1,6 0,5"),
    ('K', "0,0 0,6|4,0 0,4|1,3 4,6"),
    ('L', "0,0 0,6 4,6"),
    ('M', "0,6 0,0 2,3 4,0 4,6"),
    ('N', "0,6 0,0 4,6 4,0"),
    ('O', "1,0 3,0 4,1 4,5 3,6 1,6 0,5 0,1 1,0"),
    ('P', "0,6 0,0 3,0 4,1 4,2 3,3 0,3"),
    ('Q', "1,0 3,0 4,1 4,5 3,6 1,6 0,5 0,1 1,0|2,4 4,6"),
    ('R', "0,6 0,0 3,0 4,1 4,2 3,3 0,3|2,3 4,6"),
    ('S', "4,1 3,0 1,0 0,1 0,2 1,3 3,3 4,4 4,5 3,6 1,6 0,5"),
    ('T', "0,0 4,0|2,0 2,6"),
    ('U', "0,0 0,5 1,6 3,6 4,5 4,0"),
    ('V', "0,0 2,6 4,0"),
    ('W', "0,0 1,6 2,3 3,6 4,0"),
    ('X', "0,0 4,6|4,0 0,6"),
    ('Y', "0,0 2,3 4,0|2,3 2,6"),
    ('Z', "0,0 4,0 0,6 4,6"),
    ('0', "1,0 3,0 4,1 4,5 3,6 1,6 0,5 0,1 1,0|4,1 0,5"),
    ('1', "1,1 2,0 2,6|1,6 3,6"),
    ('2', "0,1 1,0 3,0 4,1 4,2 0,6 4,6"),
    ('3', "0,1 1,0 3,0 4,1 4,2 3,3 4,4 4,5 3,6 1,6 0,5|1,3 3,3"),
    ('4', "3,6 3,0 0,4 4,4"),
    ('5', "4,0 0,0 0,3 3,3 4,4 4,5 3,6 0,6"),
    ('6', "4,1 3,0 1,0 0,1 0,5 1,6 3,6 4,5 4,4 3,3 0,3"),
    ('7', "0,0 4,0 1,6"),
    (
        '8',
        "1,3 0,2 0,1 1,0 3,0 4,1 4,2 3,3 1,3 0,4 0,5 1,6 3,6 4,5 4,4 3,3",
    ),
    ('9', "4,3 1,3 0,2 0,1 1,0 3,0 4,1 4,5 3,6 1,6 0,5"),
    ('.', "2,5.7 2,6"),
    (',', "2,5.5 1.4,7"),
    (':', "2,1.7 2,2|2,5.7 2,6"),
    ('-', "1,3 3,3"),
    ('+', "2,1.5 2,4.5|0.5,3 3.5,3"),
    ('=', "0.5,2 3.5,2|0.5,4 3.5,4"),
    ('/', "4,0 0,6"),
    ('?', "0,1 1,0 3,0 4,1 4,2 2,3.5 2,4.3|2,5.7 2,6"),
    ('!', "2,0 2,4|2,5.7 2,6"),
    ('\'', "2,0 2,1.5"),
    ('"', "1,0 1,1.5|3,0 3,1.5"),
    ('(', "3,0 2,1 2,5 3,6"),
    (')', "1,0 2,1 2,5 1,6"),
    ('<', "4,0 0,3 4,6"),
    ('>', "0,0 4,3 0,6"),
    ('%', "0,6 4,0|0,0 1,0 1,1 0,1 0,0|3,5 4,5 4,6 3,6 3,5"),
];

/// Drawn for characters the font lacks.
const MISSING: &str = "0.5,1 3.5,1 3.5,6 0.5,6 0.5,1";

fn strokes(c: char) -> Option<&'static str> {
    if c == ' ' {
        return Some("");
    }
    let upper = c.to_ascii_uppercase();
    GLYPHS
        .iter()
        .find(|(g, _)| *g == upper)
        .map(|(_, s)| *s)
        .or(Some(MISSING))
}

fn polylines(spec: &str) -> impl Iterator<Item = Vec<[f32; 2]>> + '_ {
    spec.split('|')
        .filter(|s| !s.trim().is_empty())
        .map(|stroke| {
            stroke
                .split_whitespace()
                .filter_map(|point| {
                    let (x, y) = point.split_once(',')?;
                    Some([x.parse().ok()?, y.parse().ok()?])
                })
                .collect()
        })
}

/// Width in logical pixels of `text` at cap height `size`.
pub fn text_width(text: &str, size: f32) -> f32 {
    let n = text.chars().count() as f32;
    if n == 0.0 {
        return 0.0;
    }
    let unit = size / HEIGHT;
    (n * ADVANCE - 2.0) * unit
}

/// Stroke width that reads well at cap height `size`.
pub fn stroke_width(size: f32) -> f32 {
    (size / 8.0).max(1.5)
}

/// `text` with its top left at `origin`, letters `size` px tall.
pub fn text(text: &str, origin: [f32; 2], size: f32, rgba: [f32; 4]) -> Vec<Prim> {
    let unit = size / HEIGHT;
    let width = stroke_width(size);
    let mut out = Vec::new();
    for (i, c) in text.chars().enumerate() {
        let Some(spec) = strokes(c) else { continue };
        let x0 = origin[0] + i as f32 * ADVANCE * unit;
        for line in polylines(spec) {
            for pair in line.windows(2) {
                let p = |q: [f32; 2]| [x0 + q[0] * unit, origin[1] + q[1] * unit];
                out.push(Prim::Line {
                    a: p(pair[0]),
                    b: p(pair[1]),
                    width,
                    rgba,
                });
            }
        }
    }
    out
}

/// `text` centred horizontally on `centre_x`, top at `top`.
pub fn text_centered(text_: &str, centre_x: f32, top: f32, size: f32, rgba: [f32; 4]) -> Vec<Prim> {
    text(
        text_,
        [centre_x - text_width(text_, size) / 2.0, top],
        size,
        rgba,
    )
}

/// Splits `text` into lines no wider than `max_width` at cap height `size`.
pub fn wrap(text: &str, size: f32, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if text_width(&candidate, size) <= max_width || line.is_empty() {
            line = candidate;
        } else {
            lines.push(std::mem::replace(&mut line, word.to_owned()));
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_parses_into_points_on_its_grid() {
        for (c, spec) in GLYPHS {
            let lines: Vec<_> = polylines(spec).collect();
            assert!(!lines.is_empty(), "{c}");
            for line in lines {
                assert!(line.len() >= 2, "{c}: a stroke needs two points");
                for [x, y] in line {
                    assert!((0.0..=4.0).contains(&x) && (0.0..=7.0).contains(&y), "{c}");
                }
            }
        }
    }

    #[test]
    fn letters_digits_and_lowercase_are_covered() {
        for c in ('A'..='Z').chain('0'..='9').chain('a'..='z') {
            assert_ne!(strokes(c), Some(MISSING), "{c}");
        }
        assert_eq!(strokes('#'), Some(MISSING));
        assert!(text(" ", [0.0, 0.0], 12.0, [1.0; 4]).is_empty());
    }

    #[test]
    fn text_is_placed_and_measured_on_the_grid() {
        // "I" at 60 px: unit 10, so its stem runs x = 20 from y = 0 to 60.
        let prims = text("I", [0.0, 0.0], 60.0, [1.0; 4]);
        assert!(prims.contains(&Prim::Line {
            a: [20.0, 0.0],
            b: [20.0, 60.0],
            width: stroke_width(60.0),
            rgba: [1.0; 4],
        }));
        assert_eq!(text_width("AB", 60.0), 100.0);
        assert_eq!(text_width("", 60.0), 0.0);
    }

    #[test]
    fn wrapping_keeps_lines_within_the_width() {
        let lines = wrap("MOVE YOUR RIGHT HAND TO THE LEFT", 12.0, 120.0);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| text_width(l, 12.0) <= 120.0));
        assert_eq!(lines.join(" "), "MOVE YOUR RIGHT HAND TO THE LEFT");
    }
}

//! A picture from the camera, and how a turned square of it becomes the input of a network.

use crate::network::{Picture, accelerated};

/// Red, green, blue and one byte that nobody reads, for every pixel.
#[derive(Clone, Debug, Default)]
pub struct Rgb {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

impl Rgb {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![[0; 4]; width * height],
        }
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        if (width, height) != (self.width, self.height) {
            *self = Self::new(width, height);
        }
    }

    /// The mean of all colours, from 0 to 255.
    pub fn brightness(&self) -> f32 {
        let sum: u64 = self
            .pixels
            .iter()
            .map(|&[r, g, b, _]| u64::from(r) + u64::from(g) + u64::from(b))
            .sum();
        sum as f32 / (3 * self.pixels.len().max(1)) as f32
    }

    /// From pairs of pixels that share their colour, as most cameras deliver them: both their brightness,
    /// and in between what is needed for blue and for red. `stride` is the length of a row in bytes.
    pub fn fill_from_yuyv(&mut self, bytes: &[u8], stride: usize) {
        accelerated(
            #[inline(always)]
            || {
                let rows = self
                    .pixels
                    .chunks_exact_mut(self.width.max(1))
                    .zip(bytes.chunks(stride.max(1)));
                for (row, bytes) in rows {
                    for (pair, &[y0, u, y1, v]) in row
                        .as_chunks_mut::<2>()
                        .0
                        .iter_mut()
                        .zip(bytes.as_chunks().0)
                    {
                        *pair = [colour(y0, u, v), colour(y1, u, v)];
                    }
                }
            },
        );
    }
}

/// The colour of a pixel in the video range of BT.601, which is what cameras use.
#[inline(always)]
fn colour(y: u8, u: u8, v: u8) -> [u8; 4] {
    let (y, u, v) = (
        298 * (i32::from(y) - 16) + 128,
        i32::from(u) - 128,
        i32::from(v) - 128,
    );
    let part = |value: i32| (value >> 8).clamp(0, 255) as u8;
    [
        part(y + 409 * v),
        part(y - 100 * u - 208 * v),
        part(y + 516 * u),
        0,
    ]
}

/// A square in a picture, in its pixels. At an angle of 0 it stands upright.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Square {
    pub centre: [f32; 2],
    pub side: f32,
    /// Clockwise, as the picture's second axis points down.
    pub angle: f32,
}

impl Square {
    /// The place in the picture of a point in the square, which goes from 0 to 1 on both axes.
    pub fn place(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let (sin, cos) = self.angle.sin_cos();
        let (x, y) = ((x - 0.5) * self.side, (y - 0.5) * self.side);
        [
            self.centre[0] + cos * x - sin * y,
            self.centre[1] + sin * x + cos * y,
        ]
    }
}

/// What is outside of the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outside {
    Black,
    /// The nearest pixel of the picture.
    Edge,
}

/// Fills a network's input with a square of the picture, from 0 for black to 1 for white.
///
/// Like MediaPipe, which the networks were made for, it takes the corner of each pixel for its middle.
pub fn cut(picture: &Rgb, square: Square, outside: Outside, into: &mut Picture) {
    if picture.width < 2 || picture.height < 2 {
        return;
    }
    accelerated(
        #[inline(always)]
        || {
            let side = into.side() as f32;
            let [left, top] = square.place([0.0, 0.0]);
            let (sin, cos) = square.angle.sin_cos();
            let (across, down) = (cos * square.side / side, sin * square.side / side);
            let edge = [(picture.width - 1) as f32, (picture.height - 1) as f32];
            let last = [picture.width as i32 - 2, picture.height as i32 - 2];
            let mut colours = vec![[0.0; 4]; into.side()];
            for (row, out) in into.rows_mut().enumerate() {
                let start = [left - down * row as f32, top + across * row as f32];
                for (column, colour) in colours.iter_mut().enumerate() {
                    let (x, y) = (
                        start[0] + across * column as f32,
                        start[1] + down * column as f32,
                    );
                    let inside = x >= 0.0 && y >= 0.0 && x <= edge[0] && y <= edge[1];
                    let bright = if inside || outside == Outside::Edge {
                        1.0 / 255.0
                    } else {
                        0.0
                    };
                    *colour = mix(
                        picture,
                        last,
                        x.max(0.0).min(edge[0]),
                        y.max(0.0).min(edge[1]),
                        bright,
                    );
                }
                for (out, [r, g, b, _]) in out.iter_mut().zip(&colours) {
                    *out = [*r, *g, *b];
                }
            }
        },
    );
}

/// The colour between four pixels, times `bright`. The point has to lie within the picture, and the first of
/// the pixels is no further than `last`.
///
/// It is written for the compiler, which makes single instructions of simple steps with all four numbers of
/// a pixel.
#[inline(always)]
fn mix(picture: &Rgb, last: [i32; 2], x: f32, y: f32, bright: f32) -> [f32; 4] {
    let (left, top) = ((x as i32).min(last[0]), (y as i32).min(last[1]));
    let (right, below) = (x - left as f32, (y - top as f32) * bright);
    let above = bright - below;
    let at = top as usize * picture.width + left as usize;
    let pixels = |at: usize| picture.pixels.get(at..).and_then(<[_]>::first_chunk::<2>);
    let (Some([a, b]), Some([c, d])) = (pixels(at), pixels(at + picture.width)) else {
        return [0.0; 4];
    };
    let shares = [
        above - above * right,
        above * right,
        below - below * right,
        below * right,
    ];
    std::array::from_fn(|i| {
        f32::from(a[i]) * shares[0]
            + f32::from(b[i]) * shares[1]
            + f32::from(c[i]) * shares[2]
            + f32::from(d[i]) * shares[3]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::Picture;

    fn picture(width: usize, height: usize) -> Rgb {
        let mut picture = Rgb::new(width, height);
        let mut noise = 1_u32;
        for pixel in &mut picture.pixels {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *pixel = noise.to_be_bytes();
        }
        picture
    }

    /// What the colour at a place is, in plain words.
    fn colour_at(picture: &Rgb, x: f32, y: f32, outside: Outside) -> [f32; 3] {
        let (right, bottom) = ((picture.width - 1) as f32, (picture.height - 1) as f32);
        if outside == Outside::Black && !(0.0..=right).contains(&x) | !(0.0..=bottom).contains(&y) {
            return [0.0; 3];
        }
        let (x, y) = (x.clamp(0.0, right), y.clamp(0.0, bottom));
        let value = |x: f32, y: f32, channel: usize| {
            let (x, y) = (x.min(right) as usize, y.min(bottom) as usize);
            f32::from(picture.pixels[y * picture.width + x][channel]) / 255.0
        };
        [0, 1, 2].map(|channel| {
            let (across, down) = (x.fract(), y.fract());
            let row =
                |y| value(x, y, channel) * (1.0 - across) + value(x + 1.0, y, channel) * across;
            row(y) * (1.0 - down) + row(y + 1.0) * down
        })
    }

    #[test]
    fn a_turned_square_is_cut_out() {
        let rgb = picture(50, 40);
        for outside in [Outside::Black, Outside::Edge] {
            for (side, angle) in [(20.0, 0.0), (20.0, 1.0), (70.0, -2.5)] {
                let square = Square {
                    centre: [24.0, 21.0],
                    side,
                    angle,
                };
                let mut cut_out = Picture::new(30);
                cut(&rgb, square, outside, &mut cut_out);
                for (row, pixels) in cut_out.rows_mut().enumerate() {
                    for (column, pixel) in pixels.iter().enumerate() {
                        let [x, y] = square.place([column as f32 / 30.0, row as f32 / 30.0]);
                        let wanted = colour_at(&rgb, x, y, outside);
                        // The edge is where rounding decides.
                        let edge = x
                            .abs()
                            .min((x - 49.0).abs())
                            .min(y.abs())
                            .min((y - 39.0).abs())
                            < 1e-3;
                        for (got, wanted) in pixel.iter().zip(wanted) {
                            assert!(
                                edge || (got - wanted).abs() < 1e-3,
                                "{pixel:?} {wanted:?} at {x} {y}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn colours_of_a_camera_are_read() {
        let mut picture = Rgb::new(4, 2);
        // White and black, grey and red, with a row that is longer than the picture.
        let row = [235, 128, 16, 128, 126, 128, 81, 128, 9, 9];
        let red = [81, 90, 81, 240, 81, 90, 81, 240];
        picture.fill_from_yuyv(&[&row[..], &red].concat(), 10);
        let [white, black, grey, _, first, second, ..] = picture.pixels[..] else {
            unreachable!()
        };
        assert_eq!(
            [white, black, grey],
            [[255, 255, 255, 0], [0; 4], [128, 128, 128, 0]]
        );
        assert_eq!([first, second], [[255, 0, 0, 0]; 2]);
        assert!((picture.brightness() - (255.0 + 128.0 + 76.0 + 4.0 * 85.0) / 8.0).abs() < 1.0);
    }
}

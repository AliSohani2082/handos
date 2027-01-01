//! What a network does to the rows of its layers.
//!
//! Everything here is `inline(always)`: only within a function that was compiled for them do the
//! instructions of [`Simd`] become instructions, see [`super::Network::run`].

#![allow(
    clippy::needless_range_loop,
    clippy::too_many_arguments,
    reason = "a loop up to a constant becomes registers, and none of the arguments belong together"
)]

use super::{
    INPUT_MARGIN, Layer, Picture,
    simd::{HalfLane, LANE, Lane, Simd, widen},
};

/// The layers that a step reads: all memory except for the layer that it writes.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub before: &'a [Lane],
    pub after: &'a [Lane],
    /// Where `after` begins.
    pub resume: usize,
}

impl<'a> Source<'a> {
    #[inline(always)]
    fn get(self, at: usize, len: usize) -> &'a [Lane] {
        if at < self.before.len() {
            &self.before[at..at + len]
        } else {
            &self.after[at - self.resume..][..len]
        }
    }

    /// One lane of the pixels of a row, with the margins. Rows above and below the layer are zero.
    #[inline(always)]
    fn line(self, layer: &Layer, y: isize, lane: usize) -> &'a [Lane] {
        let y = y.cast_unsigned();
        let at = if y < layer.rows {
            layer.at + layer.line(y, lane)
        } else {
            0
        };
        self.get(at, layer.pitch())
    }

    /// The same without the margins.
    #[inline(always)]
    pub fn pixels(self, layer: &Layer, y: usize, lane: usize) -> &'a [Lane] {
        &self.line(layer, y.cast_signed(), lane)[layer.margin..][..layer.columns]
    }

    /// All lanes of a row, one after the other. The pixels begin after the margin.
    #[inline(always)]
    fn row(self, layer: &Layer, y: usize) -> &'a [Lane] {
        self.get(layer.at + layer.line(y, 0), layer.row_len())
    }
}

/// What happens to every number before it is stored: below zero it is multiplied, and it is cut at `most`.
pub struct Finish {
    pub slopes: Vec<Lane>,
    pub most: f32,
}

#[inline(always)]
fn finish<S: Simd>(simd: S, finish: Option<&Finish>, lane: usize, v: S::V) -> S::V {
    match finish {
        Some(finish) => simd.min(
            simd.lean(v, simd.load(&finish.slopes[lane])),
            simd.splat(finish.most),
        ),
        None => v,
    }
}

/// `count` things in groups of at most `most`, which are as equal in size as can be.
#[derive(Clone, Copy)]
struct Groups {
    count: usize,
    size: usize,
    /// So many of them have one more.
    larger: usize,
}

impl Groups {
    #[inline(always)]
    fn new(count: usize, most: usize) -> Self {
        let groups = count.div_ceil(most);
        Self {
            count: groups,
            size: count / groups,
            larger: count % groups,
        }
    }

    /// Where each group begins, and how many it has.
    #[inline(always)]
    fn iter(self) -> impl Iterator<Item = (usize, usize)> {
        let mut next = 0;
        (0..self.count).map(move |i| {
            let (start, size) = (next, self.size + usize::from(i < self.larger));
            next += size;
            (start, size)
        })
    }
}

/// Compiles a call once for every size that a group can have, and makes the one for `$n`.
macro_rules! for_size {
    ($n:expr, $size:ident in [$($value:literal)+], $call:expr) => {
        match $n {
            $($value => {
                const $size: usize = $value;
                $call
            })+
            n => unreachable!("a group of {n}"),
        }
    };
}

/// The weights from every channel of a pixel to every channel of the pixel it becomes.
///
/// They lie as they are read: a panel for every two lanes of the result, with the constants first and then
/// two lanes for each channel that goes in.
pub struct Weights {
    pub depth: usize,
    pub lanes: usize,
    store: Store,
}

enum Store {
    Whole(Vec<Lane>),
    /// Takes half the memory, and time to widen: for weights that serve many pixels at once.
    Half(Vec<HalfLane>),
}

/// The most lanes that are computed together.
const PANEL: usize = 2;

impl Weights {
    /// From the bits of half-precision numbers in the order of the file: all of the first channel that
    /// comes out, then all of the second.
    pub fn new(weights: &[u16], constants: &[u16], half: bool) -> Self {
        let (channels, depth) = (constants.len(), weights.len() / constants.len());
        let lanes = channels.div_ceil(LANE);
        let mut store = Vec::with_capacity(lanes * (depth + 1));
        for start in (0..lanes).step_by(PANEL) {
            for input in 0..=depth {
                for lane in start..(start + PANEL).min(lanes) {
                    store.push(HalfLane(std::array::from_fn(|i| match lane * LANE + i {
                        channel if channel >= channels => 0,
                        channel if input == 0 => constants[channel],
                        channel => weights[channel * depth + input - 1],
                    })));
                }
            }
        }
        let store = if half {
            Store::Half(store)
        } else {
            Store::Whole(store.iter().map(|lane| Lane(lane.0.map(widen))).collect())
        };
        Self {
            depth,
            lanes,
            store,
        }
    }

    /// How much there is to read for one pixel, in bytes.
    pub fn size(&self) -> usize {
        match &self.store {
            Store::Whole(store) => size_of_val(&store[..]),
            Store::Half(store) => size_of_val(&store[..]),
        }
    }

    /// How many lanes [`Self::panel`] needs to widen into.
    pub fn room(&self) -> usize {
        match self.store {
            Store::Whole(_) => 0,
            Store::Half(_) => PANEL * (self.depth + 1),
        }
    }

    #[inline(always)]
    fn panel<'a, S: Simd>(
        &'a self,
        simd: S,
        start: usize,
        wide: usize,
        room: &'a mut [Lane],
    ) -> &'a [Lane] {
        let range = start * (self.depth + 1)..(start + wide) * (self.depth + 1);
        match &self.store {
            Store::Whole(store) => &store[range],
            Store::Half(store) => {
                let room = &mut room[..range.len()];
                for (to, from) in room.iter_mut().zip(&store[range]) {
                    simd.store(simd.widen(from), to);
                }
                room
            }
        }
    }
}

/// The heart of it all: `COUNT` pixels, `WIDE` lanes of each. With six and two, the sums and what is needed
/// to add to them just fill the registers of a processor with sixteen.
///
/// `input` has the first eight channels of the pixels, then the next eight, and so on.
#[inline(always)]
fn sums<'a, S: Simd, const COUNT: usize, const WIDE: usize>(
    simd: S,
    panel: &[Lane],
    mut input: impl Iterator<Item = &'a [Lane]>,
) -> [[S::V; COUNT]; WIDE] {
    let mut sums = [[simd.splat(0.0); COUNT]; WIDE];
    for lane in 0..WIDE {
        sums[lane] = [simd.load(&panel[lane]); COUNT];
    }
    let (weights, _) = panel[WIDE..].as_chunks::<WIDE>();
    let (weights, rest) = weights.as_chunks::<LANE>();
    for (weights, pixels) in weights.iter().zip(&mut input) {
        let pixels = &pixels[..COUNT];
        for channel in 0..LANE {
            add_channel(simd, pixels, channel, &weights[channel], &mut sums);
        }
    }
    for (weights, pixels) in rest.chunks(LANE).zip(input) {
        let pixels = &pixels[..COUNT];
        for (channel, weights) in weights.iter().enumerate() {
            add_channel(simd, pixels, channel, weights, &mut sums);
        }
    }
    sums
}

#[inline(always)]
fn add_channel<S: Simd, const COUNT: usize, const WIDE: usize>(
    simd: S,
    pixels: &[Lane],
    channel: usize,
    weights: &[Lane; WIDE],
    sums: &mut [[S::V; COUNT]; WIDE],
) {
    let mut each = [simd.splat(0.0); WIDE];
    for lane in 0..WIDE {
        each[lane] = simd.load(&weights[lane]);
    }
    for i in 0..COUNT {
        let x = simd.splat(pixels[i].0[channel % LANE]);
        for lane in 0..WIDE {
            sums[lane][i] = simd.mul_add(x, each[lane], sums[lane][i]);
        }
    }
}

/// Adds `plus` to the lanes from `start` on, finishes and stores them.
#[inline(always)]
fn store<'a, 'b, S: Simd, const COUNT: usize, const WIDE: usize>(
    simd: S,
    sums: [[S::V; COUNT]; WIDE],
    mut plus: Option<impl Iterator<Item = &'a [Lane]>>,
    after: Option<&Finish>,
    start: usize,
    out: impl Iterator<Item = &'b mut [Lane]>,
) {
    for ((lane, sums), out) in (start..).zip(sums).zip(out) {
        let out = &mut out[..COUNT];
        let mut sums = sums;
        if let Some(plus) = plus.as_mut().and_then(Iterator::next) {
            let plus = &plus[..COUNT];
            for i in 0..COUNT {
                sums[i] = simd.add(sums[i], simd.load(&plus[i]));
            }
        }
        if let Some(after) = after {
            let (slope, most) = (simd.load(&after.slopes[lane]), simd.splat(after.most));
            for sum in &mut sums {
                *sum = simd.min(simd.lean(*sum, slope), most);
            }
        }
        for i in 0..COUNT {
            simd.store(sums[i], &mut out[i]);
        }
    }
}

/// For steps that add no other layer.
const NOTHING: Option<std::iter::Empty<&[Lane]>> = None;

/// Which rows a step makes at once.
#[derive(Clone, Copy, Debug)]
pub struct Turn {
    pub y: usize,
    pub rows: usize,
}

/// Every pixel becomes another pixel, whatever is around it. That of `plus` is added to it.
#[inline(always)]
pub fn pointwise<S: Simd>(
    simd: S,
    weights: &Weights,
    source: Source,
    input: &Layer,
    plus: Option<&Layer>,
    turn: Turn,
    after: Option<&Finish>,
    out: &mut [Lane],
    output: &Layer,
    room: &mut [Lane],
) {
    let groups = Groups::new(output.columns, 6);
    for start in (0..weights.lanes).step_by(PANEL) {
        let wide = PANEL.min(weights.lanes - start);
        let panel = weights.panel(simd, start, wide, room);
        for y in turn.y..turn.y + turn.rows {
            let row = source.row(input, y);
            let out = &mut out[output.place(y, start)..];
            let plus = plus.map(|plus| {
                let lanes = plus.lanes.saturating_sub(start) * plus.pitch();
                (plus, &source.row(plus, y)[plus.row_len() - lanes..])
            });
            for (x, count) in groups.iter() {
                let pixels = row[input.margin + x..].chunks(input.pitch());
                let plus = plus.map(|(plus, row)| {
                    row.get(plus.margin + x..)
                        .unwrap_or(&[])
                        .chunks(plus.pitch())
                });
                let out = out[x..].chunks_mut(output.pitch());
                for_size!(count, COUNT in [1 2 3 4 5 6], if wide == PANEL {
                    store(simd, sums::<S, COUNT, PANEL>(simd, panel, pixels), plus, after, start, out);
                } else {
                    store(simd, sums::<S, COUNT, 1>(simd, panel, pixels), plus, after, start, out);
                });
            }
        }
    }
}

/// A square of pixels that moves over a layer.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub side: usize,
    pub step: usize,
    /// How far it reaches over the edge at first.
    pub before: usize,
}

/// Every window of the picture becomes a pixel.
#[inline(always)]
pub fn from_picture<S: Simd, const SIDE: usize>(
    simd: S,
    weights: &Weights,
    window: Window,
    picture: &Picture,
    y: usize,
    after: Option<&Finish>,
    out: &mut [Lane],
    output: &Layer,
    room: &mut [Lane],
) {
    let mut rows: [&[[f32; 3]]; SIDE] = [&[]; SIDE];
    for (i, row) in rows.iter_mut().enumerate() {
        *row = &picture.row(y * window.step + INPUT_MARGIN - window.before + i)
            [INPUT_MARGIN - window.before..];
    }
    for (x, count) in Groups::new(output.columns, 6).iter() {
        // The numbers of the windows as if they were the channels of pixels.
        let mut windows = [[Lane([0.0; LANE]); 6]; WINDOW];
        for i in 0..count {
            let mut values = [[[0.0; 3]; SIDE]; SIDE];
            for (values, row) in values.iter_mut().zip(rows) {
                if let Some(row) = row[(x + i) * window.step..].first_chunk() {
                    *values = *row;
                }
            }
            for (channels, windows) in values
                .as_flattened()
                .as_flattened()
                .chunks(LANE)
                .zip(&mut windows)
            {
                windows[i].0[..channels.len()].copy_from_slice(channels);
            }
        }
        for start in (0..weights.lanes).step_by(PANEL) {
            let wide = PANEL.min(weights.lanes - start);
            let panel = weights.panel(simd, start, wide, room);
            let windows = windows.iter().map(|pixels| &pixels[..]);
            let out = out[output.place(y, start) + x..].chunks_mut(output.pitch());
            for_size!(count, COUNT in [1 2 3 4 5 6], if wide == PANEL {
                store(simd, sums::<S, COUNT, PANEL>(simd, panel, windows), NOTHING, after, start, out);
            } else {
                store(simd, sums::<S, COUNT, 1>(simd, panel, windows), NOTHING, after, start, out);
            });
        }
    }
}

/// How many lanes the largest window has, 5 × 5 pixels of three colours.
const WINDOW: usize = 75_usize.div_ceil(LANE);

/// Every channel for itself: from its values in a window around each pixel. `weights` has, for every lane,
/// the constant and then the window's weights.
#[inline(always)]
pub fn depthwise<S: Simd, const SIDE: usize, const STEP: usize>(
    simd: S,
    weights: &[Lane],
    window: Window,
    source: Source,
    input: &Layer,
    turn: Turn,
    after: Option<&Finish>,
    out: &mut [Lane],
    output: &Layer,
) {
    let groups = Groups::new(output.columns, 8);
    for (lane, weights) in weights.chunks_exact(1 + SIDE * SIDE).enumerate() {
        for y in turn.y..turn.y + turn.rows {
            let mut rows: [&[Lane]; SIDE] = [&[]; SIDE];
            for (i, row) in rows.iter_mut().enumerate() {
                let y = (y * STEP + i).cast_signed() - window.before.cast_signed();
                *row = &source.line(input, y, lane)[input.margin - window.before..];
            }
            let out = &mut out[output.place(y, lane)..][..output.columns];
            for (x, count) in groups.iter() {
                for_size!(count, COUNT in [1 2 3 4 5 6 7 8], {
                    let sums = around::<S, COUNT, SIDE, STEP>(simd, &rows, x * STEP, weights);
                    store(simd, [sums], NOTHING, after, lane, std::iter::once(&mut out[x..]));
                });
            }
        }
    }
}

#[inline(always)]
fn around<S: Simd, const COUNT: usize, const SIDE: usize, const STEP: usize>(
    simd: S,
    rows: &[&[Lane]; SIDE],
    x: usize,
    weights: &[Lane],
) -> [S::V; COUNT] {
    let mut sums = [simd.load(&weights[0]); COUNT];
    for (row, weights) in rows.iter().zip(weights[1..].as_chunks::<SIDE>().0) {
        for across in 0..SIDE {
            let weight = simd.load(&weights[across]);
            let row = &row[x + across..][..(COUNT - 1) * STEP + 1];
            for i in 0..COUNT {
                sums[i] = simd.mul_add(weight, simd.load(&row[i * STEP]), sums[i]);
            }
        }
    }
    sums
}

/// The sum of two layers. The second one may have fewer channels.
#[inline(always)]
pub fn add<S: Simd>(
    simd: S,
    source: Source,
    inputs: [&Layer; 2],
    y: usize,
    after: Option<&Finish>,
    out: &mut [Lane],
    output: &Layer,
) {
    for lane in 0..output.lanes {
        let out = out[output.place(y, lane)..].iter_mut();
        let a = source.pixels(inputs[0], y, lane);
        if lane < inputs[1].lanes {
            for ((out, a), b) in out.zip(a).zip(source.pixels(inputs[1], y, lane)) {
                simd.store(
                    finish(simd, after, lane, simd.add(simd.load(a), simd.load(b))),
                    out,
                );
            }
        } else {
            for (out, a) in out.zip(a) {
                simd.store(finish(simd, after, lane, simd.load(a)), out);
            }
        }
    }
}

/// The largest of every four pixels.
#[inline(always)]
pub fn pool<S: Simd>(
    simd: S,
    source: Source,
    input: &Layer,
    y: usize,
    out: &mut [Lane],
    output: &Layer,
) {
    for lane in 0..output.lanes {
        let (above, _) = source.pixels(input, 2 * y, lane).as_chunks::<2>();
        let (below, _) = source.pixels(input, 2 * y + 1, lane).as_chunks::<2>();
        for ((out, above), below) in out[output.place(y, lane)..]
            .iter_mut()
            .zip(above)
            .zip(below)
        {
            let above = simd.max(simd.load(&above[0]), simd.load(&above[1]));
            let below = simd.max(simd.load(&below[0]), simd.load(&below[1]));
            simd.store(simd.max(above, below), out);
        }
    }
}

/// Between which two pixels a pixel of a layer twice the size lies. It is three times as near to the first.
#[inline(always)]
fn between(i: usize, count: usize) -> [usize; 2] {
    [
        i / 2,
        if i % 2 == 0 {
            (i / 2).saturating_sub(1)
        } else {
            (i / 2 + 1).min(count - 1)
        },
    ]
}

/// Twice as many rows and columns.
#[inline(always)]
pub fn enlarge<S: Simd>(
    simd: S,
    source: Source,
    input: &Layer,
    y: usize,
    out: &mut [Lane],
    output: &Layer,
) {
    let [near, far] = between(y, input.rows);
    for lane in 0..output.lanes {
        let rows = [
            (source.pixels(input, near, lane), 0.75),
            (source.pixels(input, far, lane), 0.25),
        ];
        let out = &mut out[output.place(y, lane)..][..output.columns];
        for (x, out) in out.iter_mut().enumerate() {
            let mut v = simd.splat(0.0);
            for (row, share) in rows {
                for (x, more) in between(x, input.columns).into_iter().zip([0.75, 0.25]) {
                    v = simd.mul_add(simd.load(&row[x]), simd.splat(share * more), v);
                }
            }
            simd.store(v, out);
        }
    }
}

/// One pixel: the mean of all.
#[inline(always)]
pub fn mean<S: Simd>(simd: S, source: Source, input: &Layer, out: &mut [Lane], output: &Layer) {
    let share = simd.splat(1.0 / (input.rows * input.columns) as f32);
    for lane in 0..output.lanes {
        let mut sum = simd.splat(0.0);
        for y in 0..input.rows {
            for v in source.pixels(input, y, lane) {
                sum = simd.mul_add(simd.load(v), share, sum);
            }
        }
        simd.store(sum, &mut out[output.place(0, lane)]);
    }
}

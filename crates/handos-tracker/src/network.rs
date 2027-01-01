//! Runs a TensorFlow Lite model of the kind that finds hands: small convolutions over pictures.
//!
//! What it does with what it reads:
//!
//! * A layer lies in memory row by row. A row has the first eight channels of its pixels, one [`Lane`] each,
//!   then the next eight, and so on.
//! * Steps that follow each other take turns, row by row, as long as the rows and weights that they need
//!   fit the processor's cache together. A layer that only such steps use keeps no more rows than that.
//! * All other layers share one block of memory: a layer takes the place of those that nobody needs any more.

mod kernels;
mod simd;
mod tflite;

use std::{collections::HashMap, ops::Range};

use anyhow::{Context, Result, bail, ensure};
use bytemuck::Zeroable;

use kernels::{Finish, Source, Turn, Weights, Window};
#[cfg(target_arch = "x86_64")]
use simd::Avx2;
use simd::{LANE, Lane, Plain, Simd};
use tflite::{Graph, Numbers, Operation, Table};

/// Runs something that the compiler can make faster with the instructions of this processor.
#[inline(always)]
pub fn accelerated<R>(work: impl FnOnce() -> R) -> R {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2,fma,f16c")]
        fn with_avx2<R>(work: impl FnOnce() -> R) -> R {
            work()
        }
        if Avx2::detect().is_some() {
            #[allow(
                unsafe_code,
                reason = "calls a function that was compiled for these instructions"
            )]
            // SAFETY: the processor has them.
            unsafe {
                return with_avx2(work);
            }
        }
    }
    work()
}

/// How many bytes the rows and weights of steps that take turns may need together. The smallest second
/// cache of a processor that has AVX2 is 256 KB. The network of the tests is small, too.
const CACHE: usize = if cfg!(test) { 16 << 10 } else { 160 << 10 };

/// How far a window reaches over the edge of a layer.
const MARGIN: usize = 2;
/// The same for the picture.
const INPUT_MARGIN: usize = 2;

/// Red, green and blue of a square picture, with an edge of zeros around it.
pub struct Picture {
    side: usize,
    values: Vec<f32>,
}

impl Picture {
    pub fn new(side: usize) -> Self {
        let whole = side + 2 * INPUT_MARGIN;
        Self {
            side,
            values: vec![0.0; whole * whole * 3],
        }
    }

    pub fn side(&self) -> usize {
        self.side
    }

    /// A row with its edge, where the first rows are edge too.
    fn row(&self, y: usize) -> &[[f32; 3]] {
        let len = (self.side + 2 * INPUT_MARGIN) * 3;
        self.values[y * len..][..len].as_chunks().0
    }

    /// The pixels of the picture, one row after the other.
    pub fn rows(&self) -> impl Iterator<Item = &[[f32; 3]]> {
        (0..self.side).map(|y| &self.row(INPUT_MARGIN + y)[INPUT_MARGIN..][..self.side])
    }

    pub fn rows_mut(&mut self) -> impl Iterator<Item = &mut [[f32; 3]]> {
        let len = (self.side + 2 * INPUT_MARGIN) * 3;
        self.values[INPUT_MARGIN * len..][..self.side * len]
            .chunks_exact_mut(len)
            .map(|row| row[INPUT_MARGIN * 3..][..self.side * 3].as_chunks_mut().0)
    }
}

/// Where a layer lies.
#[derive(Clone, Copy, Debug)]
struct Layer {
    rows: usize,
    columns: usize,
    channels: usize,
    lanes: usize,
    /// Zeros on both sides of a row, in pixels.
    margin: usize,
    /// So many rows are in memory: each takes the place of the one so many before it.
    kept: usize,
    at: usize,
}

impl Layer {
    /// From one lane of a row to the next.
    #[inline(always)]
    fn pitch(&self) -> usize {
        self.columns + 2 * self.margin
    }

    #[inline(always)]
    fn row_len(&self) -> usize {
        self.pitch() * self.lanes
    }

    /// Where a lane of a row begins, from the beginning of the layer.
    #[inline(always)]
    fn line(&self, y: usize, lane: usize) -> usize {
        // Almost all layers keep all rows, and a division takes long.
        let y = if y < self.kept { y } else { y % self.kept };
        y * self.row_len() + lane * self.pitch()
    }

    /// The same without the margin.
    #[inline(always)]
    fn place(&self, y: usize, lane: usize) -> usize {
        self.line(y, lane) + self.margin
    }

    fn len(&self) -> usize {
        self.kept * self.row_len()
    }

    fn row_size(&self) -> usize {
        self.row_len() * size_of::<Lane>()
    }
}

enum Work {
    FromPicture(Weights, Window),
    Pointwise(Weights),
    Depthwise(Vec<Lane>, Window),
    /// Of the input and `plus`.
    Add,
    Pool,
    Enlarge,
    Mean,
}

struct Step {
    work: Work,
    input: usize,
    /// A layer that is added before `after`. It may have fewer channels.
    plus: Option<usize>,
    output: usize,
    after: Option<Finish>,
}

/// A step makes the rows of its layer from `y` on.
#[derive(Clone, Copy, Debug)]
struct Go {
    step: usize,
    turn: Turn,
}

/// One result of the model: the numbers of these layers after each other.
struct Output {
    layers: Vec<usize>,
    /// A chance between 0 and 1, of which the last layer has the logarithm of the odds.
    chance: bool,
}

pub struct Network {
    layers: Vec<Layer>,
    steps: Vec<Step>,
    plan: Vec<Go>,
    outputs: Vec<Output>,
    side: usize,
    /// How many zeros there are for rows above and below a layer.
    zeros: usize,
    room: usize,
    memory: usize,
}

/// What a network needs while it runs. Several can share it, one after the other.
#[derive(Default)]
pub struct Memory {
    lanes: Vec<Lane>,
    room: Vec<Lane>,
}

impl Memory {
    fn reserve(&mut self, network: &Network) {
        self.lanes
            .resize(self.lanes.len().max(network.memory), Lane::zeroed());
        self.room
            .resize(self.room.len().max(network.room), Lane::zeroed());
    }
}

impl Network {
    pub fn new(file: &[u8]) -> Result<Self> {
        let mut plan = Reader::read(&Graph::read(file)?)?;
        plan.schedule();
        Ok(plan.network)
    }

    pub fn picture(&self) -> Picture {
        Picture::new(self.side)
    }

    pub fn outputs(&self) -> usize {
        self.outputs.len()
    }

    pub fn run(&self, picture: &Picture, memory: &mut Memory) {
        assert_eq!(picture.side, self.side, "a picture of another size");
        memory.reserve(self);
        #[cfg(target_arch = "x86_64")]
        if let Some(simd) = Avx2::detect() {
            #[allow(
                unsafe_code,
                reason = "calls a function that was compiled for these instructions"
            )]
            // SAFETY: the value proves that the processor has them.
            unsafe {
                self.run_avx2(simd, picture, memory);
            }
            return;
        }
        self.go(Plain, picture, memory);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma,f16c")]
    fn run_avx2(&self, simd: Avx2, picture: &Picture, memory: &mut Memory) {
        self.go(simd, picture, memory);
    }

    #[inline(always)]
    fn go<S: Simd>(&self, simd: S, picture: &Picture, memory: &mut Memory) {
        memory.lanes[..self.zeros].fill(Lane::zeroed());
        for go in &self.plan {
            let step = &self.steps[go.step];
            let (input, output) = (&self.layers[step.input], &self.layers[step.output]);
            let (before, rest) = memory.lanes.split_at_mut(output.at);
            let (out, after) = rest.split_at_mut(output.len());
            let source = Source {
                before,
                after,
                resume: output.at + output.len(),
            };
            let (y, finish) = (go.turn.y, step.after.as_ref());
            if output.margin > 0 {
                for y in y..y + go.turn.rows {
                    for line in out[output.line(y, 0)..][..output.row_len()]
                        .chunks_exact_mut(output.pitch())
                    {
                        line[..output.margin].fill(Lane::zeroed());
                        line[output.margin + output.columns..].fill(Lane::zeroed());
                    }
                }
            }
            match &step.work {
                Work::FromPicture(weights, window) if window.side == 3 => {
                    kernels::from_picture::<S, 3>(
                        simd,
                        weights,
                        *window,
                        picture,
                        y,
                        finish,
                        out,
                        output,
                        &mut memory.room,
                    );
                }
                Work::FromPicture(weights, window) => {
                    kernels::from_picture::<S, 5>(
                        simd,
                        weights,
                        *window,
                        picture,
                        y,
                        finish,
                        out,
                        output,
                        &mut memory.room,
                    );
                }
                Work::Pointwise(weights) => {
                    let plus = step.plus.map(|plus| &self.layers[plus]);
                    kernels::pointwise(
                        simd,
                        weights,
                        source,
                        input,
                        plus,
                        go.turn,
                        finish,
                        out,
                        output,
                        &mut memory.room,
                    );
                }
                Work::Depthwise(weights, window) => match (window.side, window.step) {
                    (3, 1) => kernels::depthwise::<S, 3, 1>(
                        simd, weights, *window, source, input, go.turn, finish, out, output,
                    ),
                    (3, _) => kernels::depthwise::<S, 3, 2>(
                        simd, weights, *window, source, input, go.turn, finish, out, output,
                    ),
                    (_, 1) => kernels::depthwise::<S, 5, 1>(
                        simd, weights, *window, source, input, go.turn, finish, out, output,
                    ),
                    (_, _) => kernels::depthwise::<S, 5, 2>(
                        simd, weights, *window, source, input, go.turn, finish, out, output,
                    ),
                },
                Work::Add => {
                    let other = &self.layers[step.plus.unwrap_or(step.input)];
                    kernels::add(simd, source, [input, other], y, finish, out, output);
                }
                Work::Pool => kernels::pool(simd, source, input, y, out, output),
                Work::Enlarge => kernels::enlarge(simd, source, input, y, out, output),
                Work::Mean => kernels::mean(simd, source, input, out, output),
            }
        }
    }

    /// The numbers of a result after [`Self::run`].
    pub fn output<'a>(
        &'a self,
        memory: &'a Memory,
        index: usize,
    ) -> impl Iterator<Item = f32> + 'a {
        let output = &self.outputs[index];
        let source = Source {
            before: &memory.lanes,
            after: &[],
            resume: 0,
        };
        output.layers.iter().flat_map(move |&layer| {
            let layer = &self.layers[layer];
            let places = (0..layer.rows)
                .flat_map(|y| (0..layer.columns).map(move |x| (y, x)))
                .flat_map(|(y, x)| (0..layer.channels).map(move |channel| (y, x, channel)));
            places.map(move |(y, x, channel)| {
                let v = source.pixels(layer, y, channel / LANE)[x].0[channel % LANE];
                if output.chance {
                    1.0 / (1.0 + (-v).exp())
                } else {
                    v
                }
            })
        })
    }
}

/// What a tensor of the file has become.
#[derive(Clone)]
enum Value {
    Picture,
    Layers(Vec<usize>),
    /// Numbers that belong to the model: which tensor has them.
    Constant(usize),
    Chance(usize),
}

struct Reader {
    network: Network,
}

const ADD: i32 = 0;
const CONCATENATION: i32 = 2;
const CONV_2D: i32 = 3;
const DEPTHWISE_CONV_2D: i32 = 4;
const DEQUANTIZE: i32 = 6;
const FULLY_CONNECTED: i32 = 9;
const LOGISTIC: i32 = 14;
const MAX_POOL_2D: i32 = 17;
const RESHAPE: i32 = 22;
const RESIZE_BILINEAR: i32 = 23;
const PAD: i32 = 34;
const MEAN: i32 = 40;
const PRELU: i32 = 54;

/// The window of a convolution or a pool: `options` has the padding and the steps in its first fields.
fn window(options: Table, side: usize, input: usize, output: usize) -> Result<Window> {
    ensure!(
        options.byte(0)? == 0,
        "a window that does not reach over the edge"
    );
    let step = options.number(1)? as usize;
    ensure!(
        step > 0 && options.number(2)? as usize == step && input.div_ceil(step) == output,
        "a window's steps"
    );
    Ok(Window {
        side,
        step,
        before: ((output - 1) * step + side).saturating_sub(input) / 2,
    })
}

impl Reader {
    fn read(graph: &Graph) -> Result<Self> {
        let side = match graph.tensors.get(graph.input).map(|t| &t.shape[..]) {
            Some(&[1, rows, columns, 3]) if rows == columns => rows,
            _ => bail!("the model does not take a square picture"),
        };
        let mut reader = Self {
            network: Network {
                layers: Vec::new(),
                steps: Vec::new(),
                plan: Vec::new(),
                outputs: Vec::new(),
                side,
                zeros: 0,
                room: 0,
                memory: 0,
            },
        };
        let mut values = HashMap::from([(graph.input, Value::Picture)]);
        for (i, tensor) in graph.tensors.iter().enumerate() {
            if !tensor.data.is_empty() {
                values.insert(i, Value::Constant(i));
            }
        }
        for operation in &graph.operations {
            let value = reader
                .step(graph, operation, &values)
                .with_context(|| format!("operation {} of the model", operation.code))?;
            values.insert(operation.output, value);
        }
        for output in &graph.outputs {
            reader.network.outputs.push(match values.get(output) {
                Some(Value::Layers(layers)) => Output {
                    layers: layers.clone(),
                    chance: false,
                },
                Some(Value::Chance(layer)) => Output {
                    layers: vec![*layer],
                    chance: true,
                },
                _ => bail!("the model does not compute its result"),
            });
        }
        Ok(reader)
    }

    /// Adds what an operation does.
    fn step(
        &mut self,
        graph: &Graph,
        operation: &Operation,
        values: &HashMap<usize, Value>,
    ) -> Result<Value> {
        let value = |i: usize| {
            operation
                .inputs
                .get(i)
                .and_then(|i| values.get(i))
                .context("an input is missing")
        };
        let layer = |i: usize| match value(i)? {
            Value::Layers(layers) if layers.len() == 1 => Ok(layers[0]),
            _ => bail!("input {i} is no layer"),
        };
        // The bits of half-precision numbers, and their shape.
        let constant = |i: usize| match value(i)? {
            Value::Constant(i) if graph.tensors[*i].numbers == Numbers::Half => {
                let (numbers, _) = graph.tensors[*i].data.as_chunks();
                let numbers: Vec<u16> = numbers
                    .iter()
                    .map(|&bytes| u16::from_le_bytes(bytes))
                    .collect();
                ensure!(
                    numbers.len() == graph.tensors[*i].shape.iter().product::<usize>(),
                    "the number of weights"
                );
                Ok((numbers, &graph.tensors[*i].shape[..]))
            }
            _ => bail!("input {i} is not in half precision"),
        };
        let options = || operation.options.context("the options are missing");
        // A picture's rows, columns and channels.
        let shape = |i: usize| match graph.tensors.get(i).map(|t| &t.shape[..]) {
            Some(&[1, rows, columns, channels]) => Ok([rows, columns, channels]),
            Some(&[1, channels]) => Ok([1, 1, channels]),
            _ => bail!("the shape of tensor {i}"),
        };

        Ok(match operation.code {
            DEQUANTIZE => value(0)?.clone(),
            CONV_2D => {
                let (weights, kernel) = constant(1)?;
                let (constants, _) = constant(2)?;
                let [rows, columns, channels] = shape(operation.output)?;
                let &[out, height, side, depth] = kernel else {
                    bail!("the shape of a kernel")
                };
                ensure!(
                    height == side && out == channels && constants.len() == out,
                    "the shape of a kernel"
                );
                let options = options()?;
                ensure!(
                    options.number(4)?.max(1) == 1 && options.number(5)?.max(1) == 1,
                    "a window with gaps"
                );
                let after = activation(options.byte(3)?, channels)?;
                if let Value::Picture = value(0)? {
                    ensure!(
                        depth == 3 && (side == 3 || side == 5),
                        "the window over the picture"
                    );
                    let window = window(options, side, self.network.side, rows)?;
                    let weights = Weights::new(&weights, &constants, false);
                    self.add(
                        Work::FromPicture(weights, window),
                        0,
                        [rows, columns, channels],
                        after,
                    )
                } else {
                    let input = layer(0)?;
                    ensure!(
                        side == 1 && options.number(1)? == 1 && options.number(2)? == 1,
                        "a window"
                    );
                    ensure!(
                        depth == self.network.layers[input].channels,
                        "the channels of a kernel"
                    );
                    let half = weights.len() * size_of::<f32>() > CACHE / 2;
                    let weights = Weights::new(&weights, &constants, half);
                    self.add(
                        Work::Pointwise(weights),
                        input,
                        [rows, columns, channels],
                        after,
                    )
                }
            }
            FULLY_CONNECTED => {
                let input = layer(0)?;
                let (weights, kernel) = constant(1)?;
                let (constants, _) = constant(2)?;
                ensure!(
                    kernel == [constants.len(), self.network.layers[input].channels],
                    "the shape of a kernel"
                );
                let after = activation(options()?.byte(0)?, constants.len())?;
                let weights = Weights::new(&weights, &constants, true);
                self.add(
                    Work::Pointwise(weights),
                    input,
                    shape(operation.output)?,
                    after,
                )
            }
            DEPTHWISE_CONV_2D => {
                let input = layer(0)?;
                let (weights, kernel) = constant(1)?;
                let (constants, _) = constant(2)?;
                let [rows, columns, channels] = shape(operation.output)?;
                let &[1, height, side, depth] = kernel else {
                    bail!("the shape of a kernel")
                };
                ensure!(
                    height == side
                        && (side == 3 || side == 5)
                        && depth == channels
                        && constants.len() == channels
                        && self.network.layers[input].channels == channels,
                    "the shape of a kernel"
                );
                let options = options()?;
                ensure!(
                    options.number(5)?.max(1) == 1 && options.number(6)?.max(1) == 1,
                    "a window with gaps"
                );
                let window = window(options, side, self.network.layers[input].rows, rows)?;
                let after = activation(options.byte(4)?, channels)?;
                let lanes = lanes(channels, 1 + side * side, |channel, i| match i {
                    0 => simd::widen(constants[channel]),
                    i => simd::widen(weights[(i - 1) * channels + channel]),
                });
                self.network.layers[input].margin = MARGIN;
                self.add(
                    Work::Depthwise(lanes, window),
                    input,
                    [rows, columns, channels],
                    after,
                )
            }
            ADD => {
                let (a, b) = (layer(0)?, layer(1)?);
                let output = shape(operation.output)?;
                ensure!(options()?.byte(0)? == 0, "what follows a sum");
                let all = |layer: usize| self.network.layers[layer].channels == output[2];
                // A convolution adds the other layer itself, if nobody else needs its result.
                let alone = |layer: usize, i: usize| {
                    let once = graph
                        .operations
                        .iter()
                        .flat_map(|o| &o.inputs)
                        .filter(|&&t| t == operation.inputs[i]);
                    let fits = |step: &Step| {
                        step.output == layer
                            && step.plus.is_none()
                            && step.after.is_none()
                            && matches!(step.work, Work::Pointwise(_))
                    };
                    let step = self.network.steps.iter().position(fits)?;
                    (all(layer) && once.count() == 1).then_some(step)
                };
                let convolution = alone(b, 1)
                    .map(|step| (step, a))
                    .or_else(|| alone(a, 0).map(|step| (step, b)));
                if let Some((step, plus)) = convolution {
                    let mut step = self.network.steps.remove(step);
                    step.plus = Some(plus);
                    let output = step.output;
                    self.network.steps.push(step);
                    return Ok(Value::Layers(vec![output]));
                }
                // The one that has all channels goes first.
                let (a, b) = if all(a) { (a, b) } else { (b, a) };
                ensure!(all(a), "the channels of a sum");
                let sum = self.add(Work::Add, a, output, None);
                if let Some(step) = self.network.steps.last_mut() {
                    step.plus = Some(b);
                }
                sum
            }
            PRELU => {
                let input = layer(0)?;
                let (slopes, _) = constant(1)?;
                let step = self
                    .network
                    .steps
                    .last_mut()
                    .filter(|step| step.output == input);
                let step = step.context("it does not follow the step before it")?;
                ensure!(
                    step.after.is_none() && slopes.len() == self.network.layers[input].channels,
                    "its place"
                );
                let slopes = lanes(slopes.len(), 1, |channel, _| simd::widen(slopes[channel]));
                step.after = Some(Finish {
                    slopes,
                    most: f32::INFINITY,
                });
                Value::Layers(vec![input])
            }
            MAX_POOL_2D => {
                let input = layer(0)?;
                let options = options()?;
                let [rows, columns, channels] = shape(operation.output)?;
                let window = window(options, 2, self.network.layers[input].rows, rows)?;
                ensure!(
                    window.step == 2
                        && window.before == 0
                        && options.number(3)? == 2
                        && options.number(4)? == 2
                        && options.byte(5)? == 0
                        && self.network.layers[input].rows == 2 * rows,
                    "a pool of another size"
                );
                self.add(Work::Pool, input, [rows, columns, channels], None)
            }
            RESIZE_BILINEAR => {
                let input = layer(0)?;
                let options = options()?;
                let output = shape(operation.output)?;
                let Layer { rows, columns, .. } = self.network.layers[input];
                ensure!(
                    options.byte(2)? == 0 && options.byte(3)? == 1,
                    "how a layer is enlarged"
                );
                ensure!(
                    output[..2] == [2 * rows, 2 * columns],
                    "how much a layer is enlarged"
                );
                self.add(Work::Enlarge, input, output, None)
            }
            MEAN => {
                let input = layer(0)?;
                let output = shape(operation.output)?;
                ensure!(
                    output[..2] == [1, 1],
                    "a mean of something else than all pixels"
                );
                self.add(Work::Mean, input, output, None)
            }
            LOGISTIC => Value::Chance(layer(0)?),
            // More channels, all zero. Whoever adds to such a layer sees that it has fewer.
            PAD => {
                let ([rows, columns, channels], from) =
                    (shape(operation.output)?, shape(operation.inputs[0])?);
                ensure!(
                    from[..2] == [rows, columns] && from[2] <= channels,
                    "zeros around a layer"
                );
                Value::Layers(vec![layer(0)?])
            }
            RESHAPE => value(0)?.clone(),
            CONCATENATION => {
                ensure!(
                    options()?.number(0)? == 1,
                    "layers that are joined pixel by pixel"
                );
                let mut layers = Vec::new();
                for i in 0..operation.inputs.len() {
                    layers.push(layer(i)?);
                }
                Value::Layers(layers)
            }
            _ => bail!("not known here"),
        })
    }

    fn add(&mut self, work: Work, input: usize, shape: [usize; 3], after: Option<Finish>) -> Value {
        let [rows, columns, channels] = shape;
        let output = self.network.layers.len();
        let lanes = channels.div_ceil(LANE);
        self.network.layers.push(Layer {
            rows,
            columns,
            channels,
            lanes,
            margin: 0,
            kept: rows,
            at: 0,
        });
        self.network.steps.push(Step {
            work,
            input,
            plus: None,
            output,
            after,
        });
        Value::Layers(vec![output])
    }
}

/// What a convolution does to its sums, by its number in the file.
fn activation(number: i32, channels: usize) -> Result<Option<Finish>> {
    Ok(match number {
        0 => None,
        3 => Some(Finish {
            slopes: vec![Lane::zeroed(); channels.div_ceil(LANE)],
            most: 6.0,
        }),
        _ => bail!("activation {number}"),
    })
}

/// `each` numbers for every channel, eight channels side by side.
fn lanes(channels: usize, each: usize, number: impl Fn(usize, usize) -> f32) -> Vec<Lane> {
    let lane = |lane: usize, i: usize| {
        Lane(std::array::from_fn(|c| {
            let channel = lane * LANE + c;
            if channel < channels {
                number(channel, i)
            } else {
                0.0
            }
        }))
    };
    let number_of = channels.div_ceil(LANE);
    (0..number_of)
        .flat_map(|l| (0..each).map(move |i| (l, i)))
        .map(|(l, i)| lane(l, i))
        .collect()
}

impl Step {
    /// The layers that it reads.
    fn inputs(&self) -> impl Iterator<Item = usize> {
        let first = (!matches!(self.work, Work::FromPicture(..))).then_some(self.input);
        first.into_iter().chain(self.plus)
    }

    /// Which rows it reads for a turn, of a layer with so many rows.
    fn needs(&self, turn: Turn, rows: usize) -> Range<usize> {
        let (first, last) = (turn.y, turn.y + turn.rows - 1);
        match &self.work {
            Work::Depthwise(_, window) => {
                let end = (last * window.step + window.side).saturating_sub(window.before);
                (first * window.step).saturating_sub(window.before)..end.min(rows)
            }
            Work::Pool => 2 * first..2 * last + 2,
            Work::Enlarge => (first / 2).saturating_sub(1)..(last / 2 + 2).min(rows),
            Work::Mean => 0..rows,
            _ => first..last + 1,
        }
    }

    fn weights(&self) -> usize {
        match &self.work {
            Work::FromPicture(weights, _) | Work::Pointwise(weights) => weights.size(),
            Work::Depthwise(weights, _) => size_of_val(&weights[..]),
            _ => 0,
        }
    }

    /// Whether its weights have to be widened, which only pays for many pixels at once.
    fn heavy(&self) -> bool {
        matches!(&self.work, Work::Pointwise(weights) if weights.room() > 0)
    }
}

/// Steps that take turns.
struct Group {
    plan: Vec<Go>,
    /// How many rows each layer has to keep that only these steps use.
    kept: HashMap<usize, usize>,
    /// How many bytes they need at the same time.
    size: usize,
}

impl Reader {
    /// Decides in which order the rows are computed, and where they lie.
    fn schedule(&mut self) {
        let steps = self.network.steps.len();
        // The last step that reads each layer.
        let mut last = vec![0; self.network.layers.len()];
        for (i, step) in self.network.steps.iter().enumerate() {
            for input in step.inputs() {
                last[input] = i;
            }
        }
        for output in &self.network.outputs {
            for &layer in &output.layers {
                last[layer] = steps;
            }
        }

        let mut groups = Vec::new();
        let mut start = 0;
        while start < steps {
            let (mut end, mut best) = (start + 1, self.group(start..start + 1, &last));
            for more in start + 2..=steps {
                if self.network.steps[start..more].iter().any(Step::heavy) {
                    break;
                }
                let group = self.group(start..more, &last);
                if group.size <= CACHE {
                    (end, best) = (more, group);
                } else if group.size > 4 * CACHE {
                    break;
                }
            }
            groups.push((start..end, best));
            start = end;
        }

        let network = &mut self.network;
        network.zeros = network.layers.iter().map(Layer::pitch).max().unwrap_or(0);
        let rooms = network.steps.iter().map(|step| match &step.work {
            Work::FromPicture(weights, _) | Work::Pointwise(weights) => weights.room(),
            _ => 0,
        });
        network.room = rooms.max().unwrap_or(0);
        // The largest layers choose their place first.
        let mut live = Vec::new();
        for (g, (range, group)) in groups.iter().enumerate() {
            for step in range.clone() {
                let layer = network.steps[step].output;
                if let Some(&kept) = group.kept.get(&layer) {
                    network.layers[layer].kept = kept;
                }
                let end = groups
                    .iter()
                    .position(|(range, _)| range.contains(&last[layer]))
                    .unwrap_or(groups.len());
                live.push((layer, g..end + 1));
            }
        }
        live.sort_by_key(|(layer, _)| std::cmp::Reverse(network.layers[*layer].len()));
        let mut placed: Vec<(Range<usize>, Range<usize>)> = Vec::new();
        for (layer, time) in live {
            let len = network.layers[layer].len();
            let mut others: Vec<_> = placed
                .iter()
                .filter(|(_, other)| other.start < time.end && time.start < other.end)
                .map(|(place, _)| place.clone())
                .collect();
            others.sort_by_key(|place| place.start);
            let mut at = network.zeros;
            for other in others {
                if at + len <= other.start {
                    break;
                }
                at = at.max(other.end);
            }
            network.layers[layer].at = at;
            network.memory = network.memory.max(at + len);
            placed.push((at..at + len, time));
        }
        network.plan = groups
            .into_iter()
            .flat_map(|(_, group)| group.plan)
            .collect();
    }

    /// Lets these steps take turns: every row is made when the next step needs it.
    fn group(&self, range: Range<usize>, last: &[usize]) -> Group {
        let (steps, layers) = (&self.network.steps, &self.network.layers);
        let maker: HashMap<usize, usize> = range.clone().map(|i| (steps[i].output, i)).collect();
        let mut made = vec![0; range.len()];
        let mut group = Group {
            plan: Vec::new(),
            kept: HashMap::new(),
            size: 0,
        };
        let alone = range.len() == 1;
        let turn = |i: usize| {
            let step = &steps[i];
            let rows = layers[step.output].rows;
            match step.work {
                Work::Depthwise(..) => 1,
                // The weights are read once for all rows whose pixels fit the cache.
                Work::Pointwise(_) if alone => {
                    let turns = (layers[step.input].row_size() * rows)
                        .div_ceil(CACHE)
                        .min(rows);
                    rows.div_ceil(turns)
                }
                _ => 1,
            }
        };

        // What is still to do, the most urgent last: a step and how many rows it has to have made.
        let mut open: Vec<(usize, usize)> = Vec::new();
        for i in range.clone().rev() {
            if last[steps[i].output] >= range.end || i + 1 == range.end {
                let rows = layers[steps[i].output].rows;
                open.extend((0..rows).rev().map(|y| (i, y + 1)));
            }
        }
        while let Some(&(i, wanted)) = open.last() {
            let done = made[i - range.start];
            if done >= wanted {
                open.pop();
                continue;
            }
            let rows = layers[steps[i].output].rows;
            let go = Turn {
                y: done,
                rows: turn(i).min(rows - done),
            };
            let missing = steps[i].inputs().find_map(|input| {
                let maker = *maker.get(&input)?;
                let needs = steps[i].needs(go, layers[input].rows).end;
                (made[maker - range.start] < needs).then_some((maker, needs))
            });
            if let Some(missing) = missing {
                open.push(missing);
                continue;
            }
            for input in steps[i].inputs() {
                let needs = steps[i].needs(go, layers[input].rows);
                let newest = maker
                    .get(&input)
                    .map_or(needs.end, |maker| made[maker - range.start]);
                let kept = group.kept.entry(input).or_insert(0);
                *kept = (*kept).max(newest - needs.start);
            }
            made[i - range.start] += go.rows;
            group.plan.push(Go { step: i, turn: go });
        }

        for i in range.clone() {
            group.size += steps[i].weights();
            let output = steps[i].output;
            if !group.kept.contains_key(&output) {
                group.size += layers[output].row_size();
            }
        }
        group.size += group
            .kept
            .iter()
            .map(|(&layer, kept)| kept * layers[layer].row_size())
            .sum::<usize>();
        group
            .kept
            .retain(|layer, _| maker.contains_key(layer) && last[*layer] < range.end);
        group
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// See `tests/golden/make.py`.
    const NETWORK: &[u8] = include_bytes!("../tests/golden/network.tflite");
    const RESULTS: &[u8] = include_bytes!("../tests/golden/results.bin");

    fn picture(network: &Network) -> Picture {
        let mut picture = network.picture();
        for (y, row) in picture.rows_mut().enumerate() {
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel =
                    [0, 1, 2].map(|c| ((x * 37 + y * 91 + c * 53 + x * y) % 256) as f32 / 255.0);
            }
        }
        picture
    }

    fn check(network: &Network, memory: &Memory) {
        let results: Vec<f32> = (0..network.outputs())
            .flat_map(|i| network.output(memory, i))
            .collect();
        let wanted = RESULTS
            .as_chunks()
            .0
            .iter()
            .map(|&bytes| f32::from_le_bytes(bytes));
        assert_eq!(results.len(), wanted.len());
        for (i, (result, wanted)) in results.iter().zip(wanted).enumerate() {
            assert!(
                (result - wanted).abs() < 1e-4,
                "number {i} is {result} instead of {wanted}"
            );
        }
    }

    #[test]
    fn a_network_has_the_same_results_as_in_google_s_engine() {
        let network = Network::new(NETWORK).unwrap();
        let picture = picture(&network);
        // Whatever another network left there has no effect.
        let mut memory = Memory::default();
        memory.reserve(&network);
        memory.lanes.fill(Lane([f32::NAN; LANE]));
        memory.room.fill(Lane([f32::NAN; LANE]));
        network.run(&picture, &mut memory);
        check(&network, &memory);
        network.go(Plain, &picture, &mut memory);
        check(&network, &memory);
    }

    #[test]
    fn steps_take_turns_and_layers_share_their_memory() {
        let network = Network::new(NETWORK).unwrap();
        let rows: usize = network.layers.iter().map(|layer| layer.rows).sum();
        assert!(
            network.plan.len() < rows,
            "steps with large weights make several rows at once"
        );
        assert!(network.layers.iter().any(|layer| layer.kept < layer.rows));
        let all: usize = network.layers.iter().map(Layer::len).sum();
        assert!(network.memory < all / 2, "{} of {all}", network.memory);
    }

    #[test]
    fn another_kind_of_model_is_refused() {
        assert!(Network::new(b"").is_err());
        assert!(Network::new(&NETWORK[..NETWORK.len() / 2]).is_err());
    }
}

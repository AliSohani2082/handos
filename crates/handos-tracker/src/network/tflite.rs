//! Reads a TensorFlow Lite model, as far as the two hand models need it.
//!
//! The file is a "flatbuffer": tables that begin with the distance to a list of where their fields are.
//! The numbers of the fields below are their places in TensorFlow Lite's `schema.fbs`.

use anyhow::{Context, Result, bail};

#[derive(Clone, Copy)]
pub struct Table<'a> {
    file: &'a [u8],
    at: usize,
}

fn read<const N: usize>(file: &[u8], at: usize) -> Result<[u8; N]> {
    let bytes = file.get(at..).and_then(|rest| rest.first_chunk());
    bytes.copied().context("the model file is damaged")
}

fn read_u32(file: &[u8], at: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(read(file, at)?) as usize)
}

impl<'a> Table<'a> {
    fn root(file: &'a [u8]) -> Result<Self> {
        let at = read_u32(file, 0)?;
        Ok(Self { file, at })
    }

    fn field(self, number: usize) -> Result<Option<usize>> {
        let back = i32::from_le_bytes(read(self.file, self.at)?);
        let list = self
            .at
            .checked_add_signed(-(back as isize))
            .context("the model file is damaged")?;
        let place = 4 + 2 * number;
        if place >= usize::from(u16::from_le_bytes(read(self.file, list)?)) {
            return Ok(None);
        }
        let offset = u16::from_le_bytes(read(self.file, list + place)?);
        Ok((offset != 0).then(|| self.at + usize::from(offset)))
    }

    /// A number of one byte: a choice, a yes or no.
    pub fn byte(self, number: usize) -> Result<i32> {
        let Some(at) = self.field(number)? else {
            return Ok(0);
        };
        Ok(i8::from_le_bytes(read(self.file, at)?).into())
    }

    pub fn number(self, number: usize) -> Result<i32> {
        let Some(at) = self.field(number)? else {
            return Ok(0);
        };
        Ok(i32::from_le_bytes(read(self.file, at)?))
    }

    fn pointer(self, number: usize) -> Result<Option<usize>> {
        let Some(at) = self.field(number)? else {
            return Ok(None);
        };
        Ok(Some(at + read_u32(self.file, at)?))
    }

    pub fn table(self, number: usize) -> Result<Option<Self>> {
        Ok(self.pointer(number)?.map(|at| Self { at, ..self }))
    }

    fn bytes(self, number: usize) -> Result<&'a [u8]> {
        let Some(at) = self.pointer(number)? else {
            return Ok(&[]);
        };
        let len = read_u32(self.file, at)?;
        self.file
            .get(at + 4..at + 4 + len)
            .context("the model file is damaged")
    }

    fn numbers(self, number: usize) -> Result<Vec<i32>> {
        let Some(at) = self.pointer(number)? else {
            return Ok(Vec::new());
        };
        let item = |i| Ok(i32::from_le_bytes(read(self.file, at + 4 + 4 * i)?));
        (0..read_u32(self.file, at)?).map(item).collect()
    }

    fn tables(self, number: usize) -> Result<Vec<Self>> {
        let Some(at) = self.pointer(number)? else {
            return Ok(Vec::new());
        };
        let item = |i| {
            let at = at + 4 + 4 * i;
            Ok(Self {
                at: at + read_u32(self.file, at)?,
                ..self
            })
        };
        (0..read_u32(self.file, at)?).map(item).collect()
    }
}

/// What kind of numbers a tensor has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Numbers {
    Whole,
    Half,
    Other,
}

pub struct Tensor<'a> {
    pub shape: Vec<usize>,
    pub numbers: Numbers,
    /// Empty where the model computes it.
    pub data: &'a [u8],
}

pub struct Operation<'a> {
    pub code: i32,
    pub inputs: Vec<usize>,
    pub output: usize,
    pub options: Option<Table<'a>>,
}

pub struct Graph<'a> {
    pub tensors: Vec<Tensor<'a>>,
    pub operations: Vec<Operation<'a>>,
    pub input: usize,
    pub outputs: Vec<usize>,
}

fn sizes(numbers: Vec<i32>) -> Result<Vec<usize>> {
    numbers
        .into_iter()
        .map(|n| usize::try_from(n).context("the model leaves something open"))
        .collect()
}

impl<'a> Graph<'a> {
    pub fn read(file: &'a [u8]) -> Result<Self> {
        if file.get(4..8) != Some(b"TFL3") {
            bail!("this is no TensorFlow Lite model");
        }
        let model = Table::root(file)?;
        // Codes above 127 did not fit in the first field and got one of their own.
        let codes = model.tables(1)?;
        let codes: Vec<i32> = codes
            .into_iter()
            .map(|code| Ok(code.byte(0)?.max(code.number(3)?)))
            .collect::<Result<_>>()?;
        let buffers = model.tables(4)?;
        let graphs = model.tables(2)?;
        let [graph] = graphs[..] else {
            bail!("the model has {} graphs", graphs.len())
        };

        let tensor = |table: Table<'a>| {
            let buffer = usize::try_from(table.number(2)?)?;
            Ok(Tensor {
                shape: sizes(table.numbers(0)?)?,
                numbers: match table.byte(1)? {
                    0 => Numbers::Whole,
                    1 => Numbers::Half,
                    _ => Numbers::Other,
                },
                data: buffers
                    .get(buffer)
                    .context("the model file is damaged")?
                    .bytes(0)?,
            })
        };
        let operation = |table: Table<'a>| {
            let outputs = sizes(table.numbers(2)?)?;
            let [output] = outputs[..] else {
                bail!("an operation has {} results", outputs.len())
            };
            Ok(Operation {
                code: *codes
                    .get(table.number(0)? as usize)
                    .context("the model file is damaged")?,
                inputs: sizes(table.numbers(1)?)?,
                output,
                options: table.table(4)?,
            })
        };
        let inputs = sizes(graph.numbers(1)?)?;
        let [input] = inputs[..] else {
            bail!("the model has {} inputs", inputs.len())
        };
        Ok(Self {
            tensors: graph
                .tables(0)?
                .into_iter()
                .map(tensor)
                .collect::<Result<_>>()?,
            operations: graph
                .tables(3)?
                .into_iter()
                .map(operation)
                .collect::<Result<_>>()?,
            input,
            outputs: sizes(graph.numbers(2)?)?,
        })
    }
}

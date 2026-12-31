//! The default sound devices, through `cpal` or, failing that, an external program.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use cpal::{
    BufferSize, Device, ErrorKind, FromSample, I24, Sample, SampleFormat, SizedSample, Stream,
    StreamConfig, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use super::pipe::{self, Pipe};

/// What the audio threads report. They only ever set these.
#[derive(Default)]
pub struct Health {
    /// The device is gone or needs to be opened again.
    pub broken: AtomicBool,
    /// Times the buffer ran empty.
    pub gaps: AtomicU32,
}

impl Health {
    fn heard(&self, kind: ErrorKind) {
        match kind {
            ErrorKind::Xrun => {
                self.gaps.fetch_add(1, Ordering::Relaxed);
            }
            ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {}
            _ => self.broken.store(true, Ordering::Relaxed),
        }
    }
}

/// An open device; dropping it closes it.
pub enum Open {
    Stream(Stream),
    Pipe { _pipe: Pipe },
}

impl Open {
    pub fn buffer_frames(&self) -> Option<usize> {
        match self {
            Self::Stream(stream) => stream.buffer_size().ok().map(|frames| frames as usize),
            Self::Pipe { .. } => None,
        }
    }

    /// Keeps the device but stops its clock. `false`: it cannot, so close it instead.
    pub fn pause(&self) -> bool {
        match self {
            Self::Stream(stream) => stream.pause().is_ok(),
            Self::Pipe { .. } => false,
        }
    }

    pub fn resume(&self) -> bool {
        match self {
            Self::Stream(stream) => stream.play().is_ok(),
            Self::Pipe { .. } => true,
        }
    }
}

/// Writes interleaved stereo.
pub type Fill = Box<dyn FnMut(&mut [f32]) + Send>;
/// Takes mono samples.
pub type Take = Box<dyn FnMut(&[f32]) + Send>;

/// Opens the default output with buffers of about `period` frames. `source` makes what fills them,
/// for the sample rate it is given; it is asked again for every attempt.
pub fn open_output(
    period: u32,
    health: &Arc<Health>,
    source: &mut dyn FnMut(u32) -> Fill,
) -> Result<Open, String> {
    let native = guarded(|| {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("no output device")?;
        let native = device.default_output_config().map_err(text)?;
        let preferred = device
            .supported_output_configs()
            .ok()
            .and_then(|mut configs| {
                configs.find_map(|config| {
                    (config.channels() == native.channels()
                        && config.sample_format() == native.sample_format())
                    .then(|| config.try_with_sample_rate(pipe::RATE))
                    .flatten()
                })
            });
        let mut open = |config: StreamConfig, format| {
            let fill = source(config.sample_rate);
            let stream = output(&device, config, format, fill, health.clone())?;
            stream.play().map_err(text)?;
            Ok(Open::Stream(stream))
        };
        let open_at = |config: &SupportedStreamConfig, open: &mut _| {
            let period = (u64::from(period) * u64::from(config.sample_rate())
                / u64::from(pipe::RATE)) as u32;
            with_period(config, period.max(1), open)
        };
        if let Some(preferred) = preferred.as_ref()
            && preferred.sample_rate() != native.sample_rate()
            && let Ok(stream) = open_at(preferred, &mut open)
        {
            return Ok(stream);
        }
        open_at(&native, &mut open)
    });
    let mut problems = match native {
        Ok(open) => return Ok(open),
        Err(problem) => vec![format!("ALSA: {problem}")],
    };
    for command in pipe::PLAYERS {
        let gone = health.clone();
        let ended = move || gone.broken.store(true, Ordering::Relaxed);
        match pipe::play(command, source(pipe::RATE), ended) {
            Ok(pipe) => return Ok(Open::Pipe { _pipe: pipe }),
            Err(problem) => problems.push(problem),
        }
    }
    Err(problems.join("; "))
}

/// Opens the default microphone; `sink` makes what takes its samples, for their rate.
pub fn open_input(health: &Arc<Health>, sink: &mut dyn FnMut(u32) -> Take) -> Result<Open, String> {
    let native = guarded(|| {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or("no input device")?;
        let config = device.default_input_config().map_err(text)?;
        with_period(&config, config.sample_rate() / 100, |config, format| {
            let take = sink(config.sample_rate);
            let stream = input(&device, config, format, take, health.clone())?;
            stream.play().map_err(text)?;
            Ok(Open::Stream(stream))
        })
    });
    let mut problems = match native {
        Ok(open) => return Ok(open),
        Err(problem) => vec![format!("ALSA: {problem}")],
    };
    for command in pipe::RECORDERS {
        let gone = health.clone();
        let ended = move || gone.broken.store(true, Ordering::Relaxed);
        match pipe::record(command, sink(pipe::RATE), ended) {
            Ok(pipe) => return Ok(Open::Pipe { _pipe: pipe }),
            Err(problem) => problems.push(problem),
        }
    }
    Err(problems.join("; "))
}

fn text(err: cpal::Error) -> String {
    err.to_string()
}

/// `cpal` panics in a few places, for example when it cannot start a thread.
fn guarded<T>(open: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(open)).unwrap_or_else(|_| Err("the audio library failed".into()))
}

/// Tries the wanted period, then a longer one, then what the device prefers.
fn with_period(
    supported: &SupportedStreamConfig,
    period: u32,
    mut open: impl FnMut(StreamConfig, SampleFormat) -> Result<Open, String>,
) -> Result<Open, String> {
    let mut problem = String::new();
    for buffer_size in [
        BufferSize::Fixed(period),
        BufferSize::Fixed(period.saturating_mul(2)),
        BufferSize::Default,
    ] {
        let config = StreamConfig {
            channels: supported.channels(),
            sample_rate: supported.sample_rate(),
            buffer_size,
        };
        match open(config, supported.sample_format()) {
            Ok(open) => return Ok(open),
            Err(err) => problem = err,
        }
    }
    Err(problem)
}

/// Frames converted at a time; the callback's buffer may have any size.
const CHUNK: usize = 128;

fn output(
    device: &Device,
    config: StreamConfig,
    format: SampleFormat,
    fill: Fill,
    health: Arc<Health>,
) -> Result<Stream, String> {
    match format {
        SampleFormat::F32 => typed_output::<f32>(device, config, fill, health),
        SampleFormat::F64 => typed_output::<f64>(device, config, fill, health),
        SampleFormat::I32 => typed_output::<i32>(device, config, fill, health),
        SampleFormat::I24 => typed_output::<I24>(device, config, fill, health),
        SampleFormat::I16 => typed_output::<i16>(device, config, fill, health),
        SampleFormat::U8 => typed_output::<u8>(device, config, fill, health),
        other => Err(format!("the sample format {other} is not supported")),
    }
}

fn typed_output<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    mut fill: Fill,
    health: Arc<Health>,
) -> Result<Stream, String> {
    let channels = usize::from(config.channels.max(1));
    let mut stereo = [0.0_f32; 2 * CHUNK];
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                for out in out.chunks_mut(CHUNK * channels) {
                    let stereo = &mut stereo[..2 * (out.len() / channels)];
                    fill(stereo);
                    spread(stereo, out, channels);
                }
            },
            move |err: cpal::Error| health.heard(err.kind()),
            None,
        )
        .map_err(text)
}

/// Left and right on the first two channels, both on a single one.
fn spread<T: Sample + FromSample<f32>>(stereo: &[f32], out: &mut [T], channels: usize) {
    for (frame, out) in stereo
        .as_chunks::<2>()
        .0
        .iter()
        .zip(out.chunks_exact_mut(channels))
    {
        if let [only] = out {
            *only = T::from_sample(0.5 * (frame[0] + frame[1]));
            continue;
        }
        for (index, out) in out.iter_mut().enumerate() {
            *out = T::from_sample(frame.get(index).copied().unwrap_or(0.0));
        }
    }
}

fn input(
    device: &Device,
    config: StreamConfig,
    format: SampleFormat,
    take: Take,
    health: Arc<Health>,
) -> Result<Stream, String> {
    match format {
        SampleFormat::F32 => typed_input::<f32>(device, config, take, health),
        SampleFormat::F64 => typed_input::<f64>(device, config, take, health),
        SampleFormat::I32 => typed_input::<i32>(device, config, take, health),
        SampleFormat::I24 => typed_input::<I24>(device, config, take, health),
        SampleFormat::I16 => typed_input::<i16>(device, config, take, health),
        SampleFormat::U8 => typed_input::<u8>(device, config, take, health),
        other => Err(format!("the sample format {other} is not supported")),
    }
}

fn typed_input<T: SizedSample>(
    device: &Device,
    config: StreamConfig,
    mut take: Take,
    health: Arc<Health>,
) -> Result<Stream, String>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let mut mono = [0.0_f32; CHUNK];
    device
        .build_input_stream(
            config,
            move |samples: &[T], _: &cpal::InputCallbackInfo| {
                for samples in samples.chunks(CHUNK * channels) {
                    take(mix(samples, &mut mono, channels));
                }
            },
            move |err: cpal::Error| health.heard(err.kind()),
            None,
        )
        .map_err(text)
}

fn mix<'a, T: Sample>(samples: &[T], mono: &'a mut [f32], channels: usize) -> &'a [f32]
where
    f32: FromSample<T>,
{
    let mut len = 0;
    for (frame, mono) in samples.chunks_exact(channels).zip(mono.iter_mut()) {
        let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
        *mono = sum / channels as f32;
        len += 1;
    }
    &mono[..len]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_reaches_devices_with_any_number_of_channels() {
        let stereo = [0.5, -0.5, 1.0, 0.0];
        let mut out = [9.0_f32; 2];
        spread(&stereo, &mut out, 1);
        assert_eq!(out, [0.0, 0.5]);
        let mut out = [9.0_f32; 4];
        spread(&stereo, &mut out, 2);
        assert_eq!(out, stereo);
        let mut out = [9_i16; 8];
        spread(&stereo, &mut out, 4);
        assert_eq!(out, [16384, -16384, 0, 0, 32767, 0, 0, 0]);
    }

    #[test]
    fn every_channel_of_the_microphone_is_heard() {
        let mut mono = [0.0; 4];
        assert_eq!(mix(&[0.5_f32, 0.0, 1.0, 1.0], &mut mono, 2), [0.25, 1.0]);
        assert_eq!(mix(&[0_u8, 128], &mut mono, 1), [-1.0, 0.0]);
    }

    /// Whatever this machine has, opening must end with an answer and not with a panic.
    #[test]
    fn opening_the_devices_never_panics() {
        let health = Arc::new(Health::default());
        let output = open_output(256, &health, &mut |_| Box::new(|out| out.fill(0.0)));
        let input = open_input(&health, &mut |_| Box::new(|_| {}));
        for problem in [output.err(), input.err()].into_iter().flatten() {
            assert!(!problem.is_empty());
        }
    }
}

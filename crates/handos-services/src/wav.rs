//! Writes WAV files: 16-bit PCM.

/// A whole WAV file. `samples` are in -1..=1 (louder ones are clipped), interleaved when there is
/// more than one channel.
pub fn encode(sample_rate: u32, channels: u16, samples: &[f32]) -> Vec<u8> {
    const HEADER: usize = 44;
    // The format counts bytes in 32 bits; what does not fit is left out.
    let most = (u32::MAX as usize - HEADER) / 2;
    let samples = &samples[..samples.len().min(most)];
    let data = (samples.len() * 2) as u32;
    let frame = channels.saturating_mul(2);

    let mut out = Vec::with_capacity(HEADER + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(data + HEADER as u32 - 8).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&sample_rate.saturating_mul(frame.into()).to_le_bytes());
    out.extend_from_slice(&frame.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        // A cast turns NaN into 0.
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_describes_the_samples() {
        let file = encode(48_000, 2, &[0.0, 1.0, -1.0, 7.0, f32::NAN, 0.5]);
        assert_eq!(file.len(), 44 + 12);
        assert_eq!(&file[..4], b"RIFF");
        assert_eq!(file[4..8], 48_u32.to_le_bytes());
        assert_eq!(file[22..24], 2_u16.to_le_bytes());
        assert_eq!(file[24..28], 48_000_u32.to_le_bytes());
        assert_eq!(file[28..32], 192_000_u32.to_le_bytes());
        assert_eq!(file[40..44], 12_u32.to_le_bytes());
        let samples: Vec<i16> = file[44..]
            .chunks(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(samples, [0, 32767, -32767, 32767, 0, 16384]);
    }
}

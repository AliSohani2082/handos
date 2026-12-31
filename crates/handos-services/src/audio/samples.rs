//! Preallocated single-producer, single-consumer PCM queue for device callbacks.

use std::sync::{
    Arc,
    atomic::{AtomicU32, AtomicUsize, Ordering::*},
};

struct Ring {
    samples: Box<[AtomicU32]>,
    written: AtomicUsize,
    read: AtomicUsize,
}

pub struct Writer(Arc<Ring>);
pub struct Reader(Arc<Ring>);

pub fn queue(capacity: usize) -> (Writer, Reader) {
    let ring = Arc::new(Ring {
        samples: (0..capacity.next_power_of_two())
            .map(|_| AtomicU32::new(0))
            .collect(),
        written: AtomicUsize::new(0),
        read: AtomicUsize::new(0),
    });
    (Writer(ring.clone()), Reader(ring))
}

impl Writer {
    pub fn buffered(&self) -> usize {
        self.0
            .written
            .load(Relaxed)
            .wrapping_sub(self.0.read.load(Acquire))
    }

    /// The unwritten part was over capacity.
    pub fn push(&mut self, samples: &[f32]) {
        let ring = &self.0;
        let start = ring.written.load(Relaxed);
        let room = ring.samples.len() - self.buffered();
        let mask = ring.samples.len() - 1;
        let len = samples.len().min(room);
        for (i, sample) in samples[..len].iter().enumerate() {
            ring.samples[start.wrapping_add(i) & mask].store(sample.to_bits(), Relaxed);
        }
        ring.written.store(start.wrapping_add(len), Release);
    }
}

impl Reader {
    pub fn pop(&mut self, out: &mut [f32]) -> usize {
        let ring = &self.0;
        let start = ring.read.load(Relaxed);
        let ready = ring.written.load(Acquire).wrapping_sub(start);
        let mask = ring.samples.len() - 1;
        let len = out.len().min(ready);
        for (i, sample) in out[..len].iter_mut().enumerate() {
            *sample = f32::from_bits(ring.samples[start.wrapping_add(i) & mask].load(Relaxed));
        }
        ring.read.store(start.wrapping_add(len), Release);
        len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_buffer_keeps_fifo_order_across_wraparound() {
        let (mut tx, mut rx) = queue(4);
        tx.push(&[1., 2., 3., 4., 5.]);
        let mut out = [0.; 3];
        assert_eq!(rx.pop(&mut out), 3);
        assert_eq!(out, [1., 2., 3.]);
        tx.push(&[6., 7.]);
        assert_eq!(rx.pop(&mut out), 3);
        assert_eq!(out, [4., 6., 7.]);
        assert_eq!(rx.pop(&mut out), 0);
    }
}

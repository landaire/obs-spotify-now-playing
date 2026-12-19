use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use crate::analyzer::Analyzer;

/// Thread-safe queue that an audio thread pushes into and a graphics thread
/// drains. Keeps only the newest `capacity` mono samples, dropping the oldest,
/// so a stalled reader never grows memory.
#[derive(Debug)]
pub struct SampleQueue {
    samples: Mutex<VecDeque<f32>>,
    capacity: usize,
}

impl SampleQueue {
    pub fn new(capacity: usize) -> SampleQueue {
        SampleQueue { samples: Mutex::new(VecDeque::with_capacity(capacity)), capacity }
    }

    /// Mixes planar channels to mono by averaging and appends the result.
    /// Channels are expected to have equal lengths; extra samples of a longer
    /// channel are ignored.
    pub fn push_planar(&self, channels: &[&[f32]]) {
        let Some(frames) = channels.iter().map(|channel| channel.len()).min() else {
            return;
        };

        // Only the newest `capacity` frames of this call can survive.
        let skipped = frames.saturating_sub(self.capacity);
        let weight = 1.0 / channels.len() as f32;

        let mut samples = self.lock();
        let overflow = (samples.len() + frames - skipped).saturating_sub(self.capacity).min(samples.len());
        samples.drain(..overflow);

        for frame in skipped..frames {
            let sum: f32 = channels.iter().map(|channel| channel[frame]).sum();
            samples.push_back(sum * weight);
        }
    }

    /// Moves all queued samples into `analyzer`.
    pub fn drain_into(&self, analyzer: &mut Analyzer) {
        let mut samples = self.lock();
        let (front, back) = samples.as_slices();
        analyzer.push(front);
        analyzer.push(back);
        samples.clear();
    }

    /// A panic while holding the lock cannot leave the samples inconsistent
    /// in a way that matters for display, so poisoning is ignored.
    fn lock(&self) -> MutexGuard<'_, VecDeque<f32>> {
        self.samples.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    fn snapshot(&self) -> Vec<f32> {
        self.lock().iter().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planar_channels_mix_to_their_average() {
        let queue = SampleQueue::new(16);
        let left = [1.0, 0.5, -1.0];
        let right = [0.0, 0.5, 0.0];

        queue.push_planar(&[&left, &right]);

        assert_eq!(queue.snapshot(), [0.5, 0.5, -0.5]);
    }

    #[test]
    fn keeps_only_the_newest_samples() {
        let queue = SampleQueue::new(4);

        queue.push_planar(&[&[1.0, 2.0, 3.0]]);
        queue.push_planar(&[&[4.0, 5.0]]);
        assert_eq!(queue.snapshot(), [2.0, 3.0, 4.0, 5.0]);

        queue.push_planar(&[&[6.0, 7.0, 8.0, 9.0, 10.0, 11.0]]);
        assert_eq!(queue.snapshot(), [8.0, 9.0, 10.0, 11.0]);
    }

    #[test]
    fn no_channels_pushes_nothing() {
        let queue = SampleQueue::new(4);

        queue.push_planar(&[]);

        assert!(queue.snapshot().is_empty());
    }
}

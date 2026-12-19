use std::time::Duration;
use std::time::Instant;

/// Loudness over the last few seconds in fixed time steps of the caller's
/// clock, so it scrolls at the same speed at any frame rate.
pub(crate) struct LoudnessHistory {
    /// Ring of finished steps; `next` is the oldest.
    steps: Vec<f32>,
    next: usize,

    /// Start of the step being collected, None before the first frame.
    open_since: Option<Instant>,
    /// Loudest value seen in the open step.
    open_peak: f32,
}

impl LoudnessHistory {
    pub const STEP: Duration = Duration::from_millis(25);

    pub fn new(len: usize) -> LoudnessHistory {
        LoudnessHistory { steps: vec![0.0; len], next: 0, open_since: None, open_peak: 0.0 }
    }

    /// Records `value` at `now`, closing every step that ended by then. Steps
    /// that passed without a frame repeat `value`.
    pub fn record(&mut self, now: Instant, value: f32) {
        let Some(mut open_since) = self.open_since else {
            self.open_since = Some(now);
            self.open_peak = value;
            return;
        };

        // After a long gap only the newest `len` steps matter.
        let len = self.steps.len() as u32;
        let behind = now.saturating_duration_since(open_since).as_nanos() / Self::STEP.as_nanos();
        if behind > u128::from(len) {
            open_since = now - Self::STEP * len;
            self.open_peak = value;
        }

        if now.saturating_duration_since(open_since) < Self::STEP {
            self.open_peak = self.open_peak.max(value);
            return;
        }

        while now.saturating_duration_since(open_since) >= Self::STEP {
            self.steps[self.next] = self.open_peak;
            self.next = (self.next + 1) % self.steps.len();
            self.open_peak = value;
            open_since += Self::STEP;
        }
        self.open_since = Some(open_since);
    }

    /// Writes the finished steps into `out`, oldest first.
    pub fn write_to(&self, out: &mut Vec<f32>) {
        let (newer, older) = self.steps.split_at(self.next);
        out.clear();
        out.extend_from_slice(older);
        out.extend_from_slice(newer);
    }

    /// Fraction of the open step elapsed at `now`, 0.0..1.0. Call after
    /// `record` with the same `now`.
    pub fn phase(&self, now: Instant) -> f32 {
        let Some(open_since) = self.open_since else {
            return 0.0;
        };
        let elapsed = now.saturating_duration_since(open_since).as_secs_f32() / Self::STEP.as_secs_f32();

        elapsed.clamp(0.0, 1.0 - f32::EPSILON)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(history: &LoudnessHistory) -> usize {
        let mut steps = Vec::new();
        history.write_to(&mut steps);

        steps.iter().filter(|step| **step > 0.0).count()
    }

    #[test]
    fn steps_follow_time_not_frames() {
        let start = Instant::now();
        let mut counts = Vec::new();
        for frame_rate in [24u32, 60, 144] {
            let mut history = LoudnessHistory::new(120);
            history.record(start, 0.0);
            let frame = Duration::from_secs(1) / frame_rate;
            let mut now = start;
            while now < start + Duration::from_millis(1000) {
                now += frame;
                history.record(now, 0.8);
            }
            counts.push(filled(&history));
        }

        for count in counts {
            assert!((39..=41).contains(&count), "{count} steps for one second");
        }
    }

    #[test]
    fn newest_step_is_last() {
        let start = Instant::now();
        let mut history = LoudnessHistory::new(4);
        for (index, value) in [0.1, 0.2, 0.3, 0.4, 0.5, 0.6].into_iter().enumerate() {
            history.record(start + LoudnessHistory::STEP * index as u32, value);
        }

        let mut steps = Vec::new();
        history.write_to(&mut steps);
        assert_eq!(steps, [0.2, 0.3, 0.4, 0.5]);
    }

    #[test]
    fn phase_tracks_the_open_step() {
        let start = Instant::now();
        let mut history = LoudnessHistory::new(4);
        assert_eq!(history.phase(start), 0.0);

        history.record(start, 0.5);
        let quarter = start + Duration::from_micros(6250);
        history.record(quarter, 0.5);
        assert!((history.phase(quarter) - 0.25).abs() < 1e-3);

        // Closing a step starts the phase over.
        let next = start + Duration::from_micros(31_250);
        history.record(next, 0.5);
        assert!((history.phase(next) - 0.25).abs() < 1e-3);
    }

    #[test]
    fn long_gap_keeps_only_the_newest_steps() {
        let start = Instant::now();
        let mut history = LoudnessHistory::new(4);
        history.record(start, 0.5);
        history.record(start + Duration::from_secs(60), 0.0);

        assert_eq!(filled(&history), 0);
    }
}

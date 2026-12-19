use std::time::Duration;

use crate::reference::GATE_DB;
use crate::sample_rate::SampleRate;

/// Peak the automatic gain aims for.
const TARGET_PEAK: f32 = 0.9;

/// Most the automatic gain amplifies quiet audio: 36 dB.
const MAX_GAIN: f32 = 64.0;

/// Time constant of the gain rising again after loud audio.
const GAIN_RELEASE: Duration = Duration::from_millis(1500);

/// Audio time the waveform shows.
const SPAN: Duration = Duration::from_millis(20);

/// Picks a stable, gain-adjusted stretch of recent audio for the waveform.
pub(crate) struct WaveformShaper {
    /// Samples averaged into one waveform point.
    decimation: usize,
    points: usize,

    /// Decaying peak the gain follows. None until the first frame.
    envelope: Option<f32>,
}

impl WaveformShaper {
    pub fn new(sample_rate: SampleRate, points: usize) -> WaveformShaper {
        let span_samples = sample_rate.hertz() * SPAN.as_secs_f32();
        let decimation = ((span_samples / points as f32).round() as usize).max(1);

        WaveformShaper { decimation, points, envelope: None }
    }

    /// Samples of history `shape` needs: the shown span plus as much again to
    /// search for a zero crossing.
    pub fn history_len(&self) -> usize {
        2 * self.span()
    }

    fn span(&self) -> usize {
        self.decimation * self.points
    }

    /// Writes the waveform of `history` (oldest first, `history_len()` long)
    /// into `out`. `elapsed` is the time since the previous call, None for the
    /// first.
    pub fn shape(&mut self, history: &[f32], elapsed: Option<Duration>, out: &mut [f32]) {
        let span = self.span();
        let latest_start = history.len() - span;
        let start = rising_crossing(&history[..latest_start + 1]).unwrap_or(latest_start);
        let shown = &history[start..start + span];

        let peak = shown.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));

        // The peak of a sine at the gate level.
        if peak < 10f32.powf(GATE_DB / 20.0) {
            out.fill(0.0);
            return;
        }

        let envelope = match (self.envelope, elapsed) {
            (Some(envelope), Some(elapsed)) => {
                let decay = (-elapsed.as_secs_f32() / GAIN_RELEASE.as_secs_f32()).exp();
                peak.max(envelope * decay)
            }
            _ => peak,
        };
        self.envelope = Some(envelope);
        let gain = TARGET_PEAK / envelope.max(TARGET_PEAK / MAX_GAIN);

        let weight = gain / self.decimation as f32;
        for (point, chunk) in out.iter_mut().zip(shown.chunks_exact(self.decimation)) {
            *point = (chunk.iter().sum::<f32>() * weight).clamp(-1.0, 1.0);
        }
    }
}

/// Index of the latest rising zero crossing in `samples` that follows a dip
/// below a tenth of the peak, so small ripples around zero do not count.
fn rising_crossing(samples: &[f32]) -> Option<usize> {
    let peak = samples.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
    if peak <= 0.0 {
        return None;
    }

    let threshold = -0.1 * peak;
    let mut armed = false;
    let mut found = None;
    for index in 1..samples.len() {
        let sample = samples[index];
        if sample < threshold {
            armed = true;
            continue;
        }
        if armed && samples[index - 1] < 0.0 && sample >= 0.0 {
            found = Some(index);
            armed = false;
        }
    }

    found
}

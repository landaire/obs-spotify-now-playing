use std::time::Duration;
use std::time::Instant;

use crate::history::LoudnessHistory;
use crate::reference::LevelReference;
use crate::sample_rate::SampleRate;
use crate::spectrum;
use crate::spectrum::Spectrum;
use crate::waveform::WaveformShaper;

/// Points in `Analysis::waveform`.
pub const WAVEFORM_POINTS: usize = 256;

/// Bands in `Analysis::levels`.
pub const LEVEL_BANDS: usize = 48;

/// Steps in `Analysis::history`, three seconds.
pub const HISTORY_POINTS: usize = 120;

/// Without new samples for this long, the source counts as silent.
const STALE_AFTER: Duration = Duration::from_millis(100);

/// Time a level takes to fall from full scale to zero.
const RELEASE: Duration = Duration::from_millis(600);

/// Time the waveform of a silent source takes to flatten.
const WAVEFORM_FADE: Duration = Duration::from_millis(300);

/// Time constants of rising levels and loudness.
const LEVEL_ATTACK: Duration = Duration::from_millis(15);
const LOUDNESS_ATTACK: Duration = Duration::from_millis(60);

/// Audio the loudness is measured over.
const LOUDNESS_WINDOW: Duration = Duration::from_millis(50);

/// Levels mapped to 0.0. The history uses a narrower range so beats stand
/// out.
const LOUDNESS_FLOOR_DB: f32 = -60.0;
const HISTORY_FLOOR_DB: f32 = -30.0;

/// Waveform and levels of the audio for one drawn frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    /// `WAVEFORM_POINTS` points of the most recent audio, -1.0..=1.0, starting
    /// at a rising zero crossing so the trace holds still for steady tones,
    /// with automatic gain so quiet music still shows.
    pub waveform: Vec<f32>,

    /// `LEVEL_BANDS` frequency bands, log-spaced from 40 Hz to 16 kHz,
    /// 0.0..=1.0 over -60 dB..0 dB, rising fast and falling slower.
    pub levels: Vec<f32>,

    /// Overall loudness 0.0..=1.0 (RMS over -60 dB..0 dB), smoothed.
    pub loudness: f32,

    /// `HISTORY_POINTS` loudness values, 0.0..=1.0 over -30 dB..0 dB, one per
    /// 25 ms of the caller's clock, newest last.
    pub history: Vec<f32>,

    /// Fraction of the next history step elapsed, 0.0..1.0. Drawing the
    /// history shifted left by this many steps scrolls it smoothly.
    pub history_phase: f32,
}

impl Analysis {
    /// A silent analysis with full-length buffers, for `Analyzer::analyze_into`.
    pub fn new() -> Analysis {
        Analysis {
            waveform: vec![0.0; WAVEFORM_POINTS],
            levels: vec![0.0; LEVEL_BANDS],
            loudness: 0.0,
            history: vec![0.0; HISTORY_POINTS],
            history_phase: 0.0,
        }
    }
}

impl Default for Analysis {
    fn default() -> Analysis {
        Analysis::new()
    }
}

/// Turns a mono sample stream into per-frame waveform and levels.
pub struct Analyzer {
    sample_rate: SampleRate,

    /// Ring buffer of the newest samples; `write` is the next slot.
    history: Vec<f32>,
    write: usize,
    /// `history` unrolled oldest first.
    ordered: Vec<f32>,
    /// Samples pushed since the last analysis.
    pending: usize,

    spectrum: Spectrum,
    shaper: WaveformShaper,

    /// Values of the newest audio, before smoothing.
    waveform: Vec<f32>,
    level_targets: Vec<f32>,
    loudness_target: f32,

    levels: Vec<f32>,
    loudness: f32,

    last_analysis: Option<Instant>,
    last_samples_at: Option<Instant>,

    /// Loudness of the newest history step, before it is recorded.
    history_target: f32,
    loudness_history: LoudnessHistory,

    /// Boost of quiet input for levels, loudness and history.
    reference: LevelReference,
}

impl Analyzer {
    pub fn new(sample_rate: SampleRate) -> Analyzer {
        // About 85 ms at 44.1 and 48 kHz: 12 Hz bins for the bass bands.
        let fft_size = (sample_rate.get() as usize / 12).next_power_of_two().clamp(1024, 16384);
        let spectrum = Spectrum::new(sample_rate, fft_size, LEVEL_BANDS);
        let shaper = WaveformShaper::new(sample_rate, WAVEFORM_POINTS);
        let capacity = fft_size.max(shaper.history_len());

        Analyzer {
            sample_rate,
            history: vec![0.0; capacity],
            write: 0,
            ordered: vec![0.0; capacity],
            pending: 0,
            spectrum,
            shaper,
            waveform: vec![0.0; WAVEFORM_POINTS],
            level_targets: vec![0.0; LEVEL_BANDS],
            loudness_target: 0.0,
            levels: vec![0.0; LEVEL_BANDS],
            loudness: 0.0,
            last_analysis: None,
            last_samples_at: None,
            history_target: 0.0,
            loudness_history: LoudnessHistory::new(HISTORY_POINTS),
            reference: LevelReference::new(),
        }
    }

    /// Appends mono samples.
    pub fn push(&mut self, samples: &[f32]) {
        let capacity = self.history.len();
        let samples = &samples[samples.len().saturating_sub(capacity)..];
        self.pending = (self.pending + samples.len()).min(capacity);

        let first = samples.len().min(capacity - self.write);
        self.history[self.write..self.write + first].copy_from_slice(&samples[..first]);
        let rest = &samples[first..];
        self.history[..rest.len()].copy_from_slice(rest);
        self.write = (self.write + samples.len()) % capacity;
    }

    /// Waveform and levels for the frame drawn at `now`.
    #[cfg(test)]
    fn analyze(&mut self, now: Instant) -> Analysis {
        let mut analysis = Analysis::new();
        self.analyze_into(now, &mut analysis);

        analysis
    }

    /// Writes the waveform and levels for the frame drawn at `now` into
    /// `out`. Smoothing uses the time since the previous call, so the look
    /// does not depend on the frame rate.
    pub fn analyze_into(&mut self, now: Instant, out: &mut Analysis) {
        let elapsed = self.last_analysis.map(|last| now.saturating_duration_since(last));
        self.last_analysis = Some(now);

        if self.pending > 0 {
            self.pending = 0;
            self.last_samples_at = Some(now);
            self.measure(now, elapsed);
        }

        let silent_for = self.last_samples_at.map(|at| now.saturating_duration_since(at).saturating_sub(STALE_AFTER));
        let stale = silent_for.is_none_or(|duration| !duration.is_zero());
        let presence = match silent_for {
            Some(duration) => 1.0 - (duration.as_secs_f32() / WAVEFORM_FADE.as_secs_f32()).min(1.0),
            None => 0.0,
        };

        out.waveform.clear();
        out.waveform.extend(self.waveform.iter().map(|point| point * presence));

        for (level, target) in self.levels.iter_mut().zip(&self.level_targets) {
            let target = if stale { 0.0 } else { *target };
            *level = smooth(*level, target, elapsed, LEVEL_ATTACK);
        }
        out.levels.clone_from(&self.levels);

        let loudness_target = if stale { 0.0 } else { self.loudness_target };
        self.loudness = smooth(self.loudness, loudness_target, elapsed, LOUDNESS_ATTACK);
        out.loudness = self.loudness;

        self.loudness_history.record(now, if stale { 0.0 } else { self.history_target });
        self.loudness_history.write_to(&mut out.history);
        out.history_phase = self.loudness_history.phase(now);
    }

    /// Computes the unsmoothed values of the newest audio, boosted relative
    /// to the recent input level.
    fn measure(&mut self, now: Instant, elapsed: Option<Duration>) {
        let capacity = self.history.len();
        let (newer, older) = self.history.split_at(self.write);
        self.ordered[..older.len()].copy_from_slice(older);
        self.ordered[older.len()..].copy_from_slice(newer);

        let shaped = self.shaper.history_len();
        self.shaper.shape(&self.ordered[capacity - shaped..], elapsed, &mut self.waveform);

        // Relative to a full scale sine, which has a mean square of 0.5.
        let power = |duration: Duration| {
            let window = ((self.sample_rate.hertz() * duration.as_secs_f32()) as usize).clamp(1, capacity);
            let mean_square =
                self.ordered[capacity - window..].iter().map(|sample| sample * sample).sum::<f32>() / window as f32;

            mean_square * 2.0
        };
        let loudness_power = power(LOUDNESS_WINDOW);
        let step_power = power(LoudnessHistory::STEP);

        let Some(gain) = self.reference.update(now, 10.0 * loudness_power.log10()) else {
            self.level_targets.fill(0.0);
            self.loudness_target = 0.0;
            self.history_target = 0.0;
            return;
        };

        let fft_size = self.spectrum.size();
        self.spectrum.levels(&self.ordered[capacity - fft_size..], gain, &mut self.level_targets);
        self.loudness_target = spectrum::power_to_level(loudness_power * gain, LOUDNESS_FLOOR_DB);
        self.history_target = spectrum::power_to_level(step_power * gain, HISTORY_FLOOR_DB);
    }
}

/// Moves `current` toward `target`: exponentially with time constant
/// `attack` when rising, linearly from full scale to zero over `RELEASE`
/// when falling. The first frame, with no elapsed time, takes the target.
fn smooth(current: f32, target: f32, elapsed: Option<Duration>, attack: Duration) -> f32 {
    let Some(elapsed) = elapsed else {
        return target;
    };

    if target > current {
        let blend = 1.0 - (-elapsed.as_secs_f32() / attack.as_secs_f32()).exp();
        current + (target - current) * blend
    } else {
        (current - elapsed.as_secs_f32() / RELEASE.as_secs_f32()).max(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::SampleQueue;
    use crate::spectrum::BandEdges;

    const FRAME: Duration = Duration::from_nanos(16_666_667);

    fn rate() -> SampleRate {
        SampleRate::new(48_000).expect("nonzero rate")
    }

    /// `frames` video frames of a sine fed at the audio rate, one chunk per
    /// frame. Returns the time of the last frame.
    fn play_sine(analyzer: &mut Analyzer, start: Instant, frequency: f32, amplitude: f32, frames: u32) -> Instant {
        let per_frame = 800;
        let mut chunk = vec![0.0; per_frame];
        let mut now = start;
        for frame in 0..frames {
            for (offset, sample) in chunk.iter_mut().enumerate() {
                let index = frame as usize * per_frame + offset;
                let time = index as f32 / rate().hertz();
                *sample = amplitude * (std::f32::consts::TAU * frequency * time).sin();
            }
            analyzer.push(&chunk);
            now = start + FRAME * frame;
            analyzer.analyze(now);
        }

        now
    }

    #[test]
    fn sine_lights_its_band_most() {
        for frequency in [110.0, 1000.0, 6000.0] {
            let mut analyzer = Analyzer::new(rate());
            let now = play_sine(&mut analyzer, Instant::now(), frequency, 0.5, 30);
            let analysis = analyzer.analyze(now);

            let loudest = (0..LEVEL_BANDS)
                .max_by(|a, b| analysis.levels[*a].total_cmp(&analysis.levels[*b]))
                .expect("bands exist");
            let edges = BandEdges::new(loudest, LEVEL_BANDS);
            assert!(
                (edges.low..edges.high).contains(&frequency),
                "{frequency} Hz loudest in {} to {} Hz",
                edges.low,
                edges.high
            );
            assert!(analysis.levels[loudest] > 0.5, "{frequency} Hz at {}", analysis.levels[loudest]);
        }
    }

    #[test]
    fn silence_decays_to_zero_within_the_release() {
        let mut analyzer = Analyzer::new(rate());
        let start = Instant::now();
        let last_audio = play_sine(&mut analyzer, start, 440.0, 0.8, 30);

        let mut now = last_audio;
        let mut analysis = analyzer.analyze(now);
        assert!(analysis.loudness > 0.5);
        assert!(analysis.history.last().is_some_and(|step| *step > 0.5), "{:?}", analysis.history.last());
        assert!(analysis.waveform.iter().any(|point| point.abs() > 0.5));

        while now < last_audio + STALE_AFTER + RELEASE {
            now += FRAME;
            analyzer.analyze_into(now, &mut analysis);
        }

        assert!(analysis.levels.iter().all(|level| *level == 0.0), "{:?}", analysis.levels);
        assert!(analysis.waveform.iter().all(|point| *point == 0.0));
        assert_eq!(analysis.loudness, 0.0);

        // The history scrolls the audio out over its three seconds.
        assert!(analysis.history.iter().any(|step| *step > 0.5));
        let history_span = LoudnessHistory::STEP * HISTORY_POINTS as u32;
        while now < last_audio + STALE_AFTER + history_span + LoudnessHistory::STEP {
            now += FRAME;
            analyzer.analyze_into(now, &mut analysis);
        }
        assert!(analysis.history.iter().all(|step| *step == 0.0));
    }

    #[test]
    fn waveform_of_a_steady_sine_starts_rising_from_zero() {
        let mut analyzer = Analyzer::new(rate());
        let mut now = Instant::now();
        for frames in [20, 21, 25] {
            now = play_sine(&mut analyzer, now, 220.0, 0.5, frames);
            let analysis = analyzer.analyze(now);

            assert_eq!(analysis.waveform.len(), WAVEFORM_POINTS);
            assert!(analysis.waveform[0].abs() < 0.15, "starts at {}", analysis.waveform[0]);
            assert!(analysis.waveform[1] > analysis.waveform[0]);
        }
    }

    #[test]
    fn quiet_audio_is_amplified_within_the_gain_limit() {
        // -40 dBFS.
        let mut analyzer = Analyzer::new(rate());
        let now = play_sine(&mut analyzer, Instant::now(), 220.0, 0.01, 30);
        let analysis = analyzer.analyze(now);

        let peak = analysis.waveform.iter().fold(0.0f32, |peak, point| peak.max(point.abs()));
        assert!(peak > 0.55 && peak <= 0.01 * 64.0 + 0.01, "peak {peak}");
    }

    /// Loudness, loudest band, waveform peak and newest history step after
    /// two seconds of a 1 kHz sine at `amplitude`.
    fn adapted(amplitude: f32) -> [f32; 4] {
        let mut analyzer = Analyzer::new(rate());
        let now = play_sine(&mut analyzer, Instant::now(), 1000.0, amplitude, 120);
        let analysis = analyzer.analyze(now);
        let loudest = analysis.levels.iter().fold(0.0f32, |high, level| high.max(*level));
        let peak = analysis.waveform.iter().fold(0.0f32, |high, point| high.max(point.abs()));
        let newest = analysis.history.last().copied().unwrap_or(0.0);

        [analysis.loudness, loudest, peak, newest]
    }

    #[test]
    fn quiet_input_looks_like_loud_input_once_adapted() {
        // -40 dBFS and -6 dBFS.
        let quiet = adapted(0.01);
        let loud = adapted(0.5);

        for (quiet, loud) in quiet.into_iter().zip(loud) {
            assert!(quiet > 0.0 && loud > 0.0);
            assert!(quiet.max(loud) / quiet.min(loud) < 1.5, "quiet {quiet}, loud {loud}");
        }
    }

    #[test]
    fn input_below_the_gate_counts_as_silence() {
        // -80 dBFS: still arriving, but below the gate.
        let mut analyzer = Analyzer::new(rate());
        let start = Instant::now();
        let loud = play_sine(&mut analyzer, start, 1000.0, 0.5, 30);
        let now = play_sine(&mut analyzer, loud, 1000.0, 0.0001, 300);
        let analysis = analyzer.analyze(now);

        assert!(analysis.levels.iter().all(|level| *level == 0.0), "{:?}", analysis.levels);
        assert!(analysis.waveform.iter().all(|point| *point == 0.0));
        assert!(analysis.history.iter().all(|step| *step == 0.0));
        assert_eq!(analysis.loudness, 0.0);
    }

    #[test]
    fn loud_audio_after_quiet_audio_stays_in_range() {
        let mut analyzer = Analyzer::new(rate());
        let quiet = play_sine(&mut analyzer, Instant::now(), 1000.0, 0.01, 120);
        let mut now = quiet;
        for _ in 0..10 {
            now = play_sine(&mut analyzer, now, 1000.0, 0.9, 1);
            let analysis = analyzer.analyze(now);

            let values = analysis.levels.iter().chain(&analysis.history).chain([&analysis.loudness]);
            assert!(values.copied().all(|value| (0.0..=1.0).contains(&value)));
            assert!(analysis.waveform.iter().all(|point| point.abs() <= 1.0));
        }
    }

    #[test]
    fn queue_drains_into_the_analyzer() {
        let queue = SampleQueue::new(4096);
        let mut analyzer = Analyzer::new(rate());
        let tone: Vec<f32> =
            (0..2048).map(|index| 0.5 * (std::f32::consts::TAU * 1000.0 * index as f32 / 48_000.0).sin()).collect();

        queue.push_planar(&[&tone, &tone]);
        queue.drain_into(&mut analyzer);
        let analysis = analyzer.analyze(Instant::now());

        assert!(analysis.loudness > 0.5);
    }
}

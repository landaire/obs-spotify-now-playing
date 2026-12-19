use std::sync::Arc;

use rustfft::Fft;
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use crate::sample_rate::SampleRate;

/// Lowest and highest band edges in Hz.
const LOWEST_FREQUENCY: f32 = 40.0;
const HIGHEST_FREQUENCY: f32 = 16_000.0;

/// Band levels below this map to 0.0; full scale maps to 1.0.
const FLOOR_DB: f32 = -60.0;

/// Gain per octave relative to 1 kHz. Music has less energy per octave toward
/// the treble; the tilt makes typical mixes read evenly across the bands.
const TILT_DB_PER_OCTAVE: f32 = 3.0;

/// Hann-windowed FFT of the newest samples, summed into log-spaced bands.
pub(crate) struct Spectrum {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    buffer: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    bands: Vec<Band>,

    /// Converts a sum of squared bin magnitudes to power relative to a full
    /// scale sine.
    power_scale: f32,
}

/// Where a band takes its power from.
#[derive(Clone, Copy, Debug)]
enum BandSource {
    /// Sum over whole bins.
    Bins { start: usize, end: usize },

    /// A band narrower than two bins: the power interpolated at its center
    /// bin position.
    Interpolated { position: f32 },
}

#[derive(Clone, Copy, Debug)]
struct Band {
    source: BandSource,

    /// Linear power gain of the spectral tilt.
    tilt: f32,
}

impl Spectrum {
    /// `size` is the FFT length, a power of two.
    pub fn new(sample_rate: SampleRate, size: usize, band_count: usize) -> Spectrum {
        let fft = FftPlanner::new().plan_fft_forward(size);
        let scratch = vec![Complex::default(); fft.get_inplace_scratch_len()];
        let window = (0..size)
            .map(|index| {
                let phase = std::f32::consts::TAU * index as f32 / size as f32;
                0.5 - 0.5 * phase.cos()
            })
            .collect();

        let bin_width = sample_rate.hertz() / size as f32;
        let nyquist_bin = size / 2;
        let bands = (0..band_count)
            .map(|index| {
                let BandEdges { low, high } = BandEdges::new(index, band_count);
                let low_bin = low / bin_width;
                let high_bin = high / bin_width;
                let start = low_bin.ceil() as usize;
                let end = (high_bin.ceil() as usize).min(nyquist_bin);
                let source = if end >= start + 2 {
                    BandSource::Bins { start, end }
                } else {
                    let center = (low * high).sqrt() / bin_width;
                    BandSource::Interpolated { position: center.min((nyquist_bin - 1) as f32) }
                };
                let center = (low * high).sqrt();
                let tilt_db = TILT_DB_PER_OCTAVE * (center / 1000.0).log2();

                Band { source, tilt: 10f32.powf(tilt_db / 10.0) }
            })
            .collect();

        // A full scale sine windowed by Hann puts N/4 into its bin and N/8
        // into each neighbor: a squared sum of 3 N^2 / 32.
        let power_scale = 32.0 / (3.0 * (size * size) as f32);

        Spectrum { fft, window, buffer: vec![Complex::default(); size], scratch, bands, power_scale }
    }

    pub fn size(&self) -> usize {
        self.window.len()
    }

    /// Writes the level of each band, 0.0..=1.0, for `samples` (exactly
    /// `size()` long, oldest first) amplified by the power `gain` into
    /// `levels`.
    pub fn levels(&mut self, samples: &[f32], gain: f32, levels: &mut [f32]) {
        for ((slot, sample), weight) in self.buffer.iter_mut().zip(samples).zip(&self.window) {
            *slot = Complex::new(sample * weight, 0.0);
        }
        self.fft.process_with_scratch(&mut self.buffer, &mut self.scratch);

        let power = |bin: usize| self.buffer[bin].norm_sqr();
        for (level, band) in levels.iter_mut().zip(&self.bands) {
            let sum = match band.source {
                BandSource::Bins { start, end } => (start..end).map(power).sum::<f32>(),
                BandSource::Interpolated { position } => {
                    let lower = position.floor() as usize;
                    let fraction = position - lower as f32;
                    power(lower) * (1.0 - fraction) + power(lower + 1) * fraction
                }
            };

            *level = power_to_level(sum * self.power_scale * band.tilt * gain, FLOOR_DB);
        }
    }
}

/// Frequency range of one band in Hz.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BandEdges {
    pub low: f32,
    pub high: f32,
}

impl BandEdges {
    /// Edges of band `index` of `count`, log-spaced.
    pub fn new(index: usize, count: usize) -> BandEdges {
        let ratio = HIGHEST_FREQUENCY / LOWEST_FREQUENCY;
        let edge = |position: usize| LOWEST_FREQUENCY * ratio.powf(position as f32 / count as f32);

        BandEdges { low: edge(index), high: edge(index + 1) }
    }
}

/// Maps power relative to full scale onto 0.0..=1.0 in decibels, from
/// `floor_db` (negative) to 0 dB.
pub(crate) fn power_to_level(power: f32, floor_db: f32) -> f32 {
    if power <= 0.0 {
        return 0.0;
    }

    let decibels = 10.0 * power.log10();

    ((decibels - floor_db) / -floor_db).clamp(0.0, 1.0)
}

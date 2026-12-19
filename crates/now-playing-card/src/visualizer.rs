use tiny_skia::Pixmap;

use crate::color::Rgb;
use crate::paint::Area;
use crate::style::Layout;
use crate::style::Style;
use crate::style::VisualizerColors;
use crate::style::VisualizerMode;

/// Full height of the label bars in layout units.
pub(crate) const EQUALIZER_HEIGHT: f32 = 11.0;

/// Share of the area height a full-scale waveform or mirrored bar spans.
const CENTER_SPAN: f32 = 0.8;

/// One frame of audio for the visualizer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VisualizerFrame {
    /// The most recent audio, -1.0..=1.0, any number of points.
    pub waveform: Vec<f32>,

    /// Frequency band levels from bass to treble, 0.0..=1.0, any number of
    /// bands.
    pub levels: Vec<f32>,

    /// Overall loudness, 0.0..=1.0.
    pub loudness: f32,

    /// Loudness over the last seconds in fixed time steps, 0.0..=1.0, newest
    /// last, any number of steps.
    pub history: Vec<f32>,

    /// Fraction of the next history step elapsed, 0.0..1.0. The history is
    /// drawn shifted left by this many steps.
    pub history_phase: f32,
}

/// What a layout draws of the audio.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    /// Height of the visualizer area in layout units.
    pub height: f32,

    /// Opacity of the visualizer behind the text.
    alpha: f32,

    waveform_points: usize,
    history_bars: usize,
    spectrum_bars: usize,
    led_columns: usize,
    led_rows: usize,

    /// The layout has the label with four level bars.
    equalizer: bool,

    /// Widest visualizer area in layout units.
    width: f32,
}

impl Plan {
    pub fn new(layout: Layout) -> Plan {
        // The larger text areas of the card and tile cover more of the text,
        // so they draw fainter than the strip.
        match layout {
            Layout::Card => Plan {
                height: 96.0,
                alpha: 0.34,
                waveform_points: 160,
                history_bars: 96,
                spectrum_bars: 28,
                led_columns: 24,
                led_rows: 8,
                equalizer: true,
                width: 444.0,
            },
            Layout::Tile => Plan {
                height: 58.0,
                alpha: 0.34,
                waveform_points: 112,
                history_bars: 64,
                spectrum_bars: 20,
                led_columns: 16,
                led_rows: 5,
                equalizer: true,
                width: 268.0,
            },
            Layout::Strip => Plan {
                height: 56.0,
                alpha: 0.42,
                waveform_points: 192,
                history_bars: 120,
                spectrum_bars: 40,
                led_columns: 32,
                led_rows: 7,
                equalizer: false,
                width: 672.0,
            },
        }
    }
}

/// A frame resampled for one style and quantized to what is visible, so equal
/// signals draw equal pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Signal {
    /// Waveform points, loudness steps or band levels, depending on the mode.
    values: Vec<f32>,

    /// Scroll offset of the loudness history in steps, 0.0..1.0.
    phase: f32,

    /// Heights of the four label bars as fractions of their full height.
    /// None for layouts without the label.
    pub equalizer: Option<[f32; 4]>,
}

impl Signal {
    /// Replaces the contents with `frame` as drawn in `style`. Reuses the
    /// buffers.
    pub fn update(&mut self, style: &Style, frame: &VisualizerFrame) {
        /// Smallest label bar height while audio plays.
        const EQUALIZER_FLOOR: f32 = 0.2;

        let plan = Plan::new(style.layout);
        let scale = style.scale.factor();

        let mode = style.visualizer.mode;
        let (source, count) = match mode {
            VisualizerMode::Off => (&[][..], 0),
            VisualizerMode::Oscilloscope | VisualizerMode::MirroredWaveform => {
                (&frame.waveform[..], plan.waveform_points)
            }
            VisualizerMode::ScrollingLoudness => (&frame.history[..], plan.history_bars),
            VisualizerMode::SpectrumBars | VisualizerMode::MirroredSpectrum => (&frame.levels[..], plan.spectrum_bars),
            VisualizerMode::LedMeter => (&frame.levels[..], plan.led_columns),
        };
        self.values.resize(count, 0.0);
        match mode {
            // One bar per step, the newest steps that fit, so the bars can
            // glide by the step phase.
            VisualizerMode::ScrollingLoudness => {
                let shown = source.len().min(count);
                let (padding, steps) = self.values.split_at_mut(count - shown);
                padding.fill(0.0);
                steps.copy_from_slice(&source[source.len() - shown..]);
            }
            _ => resample(source, &mut self.values),
        }

        // Whole lit cells, or half a device pixel of the area height, which
        // no drawn extent exceeds.
        let steps = match mode {
            VisualizerMode::LedMeter => plan.led_rows as f32,
            _ => plan.height * scale * 2.0,
        };
        quantize(&mut self.values, steps);

        // The scroll offset in whole device pixels of the widest area. Silent
        // history holds still so the frame settles.
        self.phase = match mode {
            VisualizerMode::ScrollingLoudness if self.values.iter().any(|value| *value > 0.0) => {
                let step_pixels = (plan.width * scale / count as f32).ceil();
                (frame.history_phase.clamp(0.0, 1.0) * step_pixels).floor() / step_pixels
            }
            _ => 0.0,
        };

        self.equalizer = plan.equalizer.then(|| {
            let mut groups = [0.0; 4];
            resample(&frame.levels, &mut groups);
            let mut heights = groups.map(|level| EQUALIZER_FLOOR + (1.0 - EQUALIZER_FLOOR) * level.clamp(0.0, 1.0));
            quantize(&mut heights, EQUALIZER_HEIGHT * scale);

            heights
        });
    }
}

/// How to draw a signal.
#[derive(Clone, Copy, Debug)]
pub(crate) struct VisualizerPaint {
    pub mode: VisualizerMode,
    pub colors: VisualizerColors,

    /// Gradient ends of `VisualizerColors::Artwork`, left to right. `start`
    /// is the effective accent, which `VisualizerColors::Accent` uses alone.
    pub start: Rgb,
    pub end: Rgb,

    /// 1.0, or less to dim the paused look.
    pub opacity: f32,
    pub scale: f32,
    pub layout: Layout,
}

/// Color and opacity across the visualizer area.
struct Shading {
    left: f32,
    width: f32,
    start: [f32; 3],
    end: [f32; 3],
    alpha: f32,
}

impl Shading {
    /// Color at device x and the opacity there, before per-shape strength.
    fn at(&self, x: f32) -> ([f32; 3], f32) {
        /// Fraction of the width at each end over which the visualizer fades
        /// out.
        const EDGE_FADE: f32 = 0.08;

        let fraction = ((x - self.left) / self.width).clamp(0.0, 1.0);
        let color = [0, 1, 2].map(|channel| lerp(self.start[channel], self.end[channel], fraction));
        let edge = (fraction.min(1.0 - fraction) / EDGE_FADE).min(1.0);

        (color, self.alpha * edge)
    }
}

/// Whether a box has rounded bottom corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bottom {
    Rounded,
    Square,
}

/// Draws `signal` source-over into `area`, faded out toward both ends.
pub(crate) fn draw(target: &mut Pixmap, area: Area, signal: &Signal, paint: &VisualizerPaint) {
    const WHITE: Rgb = Rgb::new(255, 255, 255);

    let values = &signal.values;
    if values.is_empty() {
        return;
    }
    let plan = Plan::new(paint.layout);

    let (start, end) = match paint.colors {
        VisualizerColors::Artwork => (paint.start, paint.end),
        VisualizerColors::Accent => (paint.start, paint.start),
        VisualizerColors::White => (WHITE, WHITE),
    };
    let shading = Shading {
        left: area.x,
        width: area.width,
        start: channels(start),
        end: channels(end),
        alpha: plan.alpha * paint.opacity,
    };
    let scale = paint.scale;
    let half = area.height * CENTER_SPAN / 2.0;

    match paint.mode {
        // Off has no values and returned above.
        VisualizerMode::Off => {}
        VisualizerMode::Oscilloscope => draw_oscilloscope(target, area, values, &shading, scale),
        VisualizerMode::MirroredWaveform => draw_mirrored_waveform(target, area, values, &shading),
        VisualizerMode::ScrollingLoudness => {
            let count = values.len();
            let pitch = area.width / count as f32;
            for (index, value) in values.iter().enumerate() {
                let height = (value * half).max(0.75 * scale);
                let slot = index as f32 - signal.phase;
                let age = 0.4 + 0.6 * (slot + 1.0) / count as f32;
                let bar = column_box(area, slot, pitch, pitch - 1.6 * scale, area.center_y() - height, 2.0 * height);
                fill_box(target, bar, 1.2 * scale, Bottom::Rounded, &shading, age);
            }
        }
        VisualizerMode::SpectrumBars => {
            let pitch = area.width / values.len() as f32;
            for (index, value) in values.iter().enumerate() {
                let height = (value * 2.0 * half).max(2.0 * scale);
                let bar = column_box(area, index as f32, pitch, pitch - 3.0 * scale, area.bottom() - height, height);
                fill_box(target, bar, 2.0 * scale, Bottom::Square, &shading, 0.6 + 0.6 * value);
            }
        }
        VisualizerMode::MirroredSpectrum => {
            let pitch = area.width / values.len() as f32;
            for (index, value) in values.iter().enumerate() {
                let height = (value * half).max(1.5 * scale);
                let top = area.center_y() - height;
                let bar = column_box(area, index as f32, pitch, pitch - 3.0 * scale, top, 2.0 * height);
                fill_box(target, bar, 2.0 * scale, Bottom::Rounded, &shading, 0.6 + 0.6 * value);
            }
        }
        VisualizerMode::LedMeter => {
            let rows = plan.led_rows;
            let pitch = area.width / values.len() as f32;
            let cell = area.height / rows as f32;
            for (index, value) in values.iter().enumerate() {
                let lit = (value * rows as f32).round() as usize;
                for row in 0..rows {
                    let top = area.bottom() - (row + 1) as f32 * cell + scale;
                    let bar = column_box(area, index as f32, pitch, pitch - 3.0 * scale, top, cell - 2.0 * scale);
                    let strength = if row < lit { 1.3 } else { 0.12 };
                    fill_box(target, bar, 1.5 * scale, Bottom::Rounded, &shading, strength);
                }
            }
        }
    }
}

/// The waveform as a line with a soft glow.
///
/// The trace is a function of x, so it is rasterized per device column from
/// the distance to the nearby curve, which is much faster than stroking wide
/// paths.
fn draw_oscilloscope(target: &mut Pixmap, area: Area, points: &[f32], shading: &Shading, scale: f32) {
    /// Half width of the core line and reach of the glow, in layout units.
    const CORE_HALF_WIDTH: f32 = 1.0;
    const GLOW_RADIUS: f32 = 4.5;

    /// Opacity of the core and of the glow next to it, relative to the
    /// layout's.
    const CORE: f32 = 1.6;
    const GLOW: f32 = 0.45;

    let center_y = area.center_y();
    let amplitude = area.height * CENTER_SPAN / 2.0;
    let curve_y = |x: f32| center_y - amplitude * catmull_rom(points, (x - area.x) / area.width);
    let core = CORE_HALF_WIDTH * scale;
    let radius = GLOW_RADIUS * scale;

    let width = target.width() as usize;
    let height = target.height() as f32;
    let first_column = area.x.floor().max(0.0) as usize;
    let end_column = (area.right().ceil().max(0.0) as usize).min(width);
    let pixels = target.data_mut();

    // Curve heights at the column boundaries from one left of the column to
    // two right of it, so each pixel sees the curve over three columns.
    let boundary = |column: usize, offset: f32| curve_y(column as f32 + offset);
    let mut heights = [-1.0, 0.0, 1.0, 2.0].map(|offset| boundary(first_column, offset));

    for column in first_column..end_column {
        let center_x = column as f32 + 0.5;
        let (color, alpha) = shading.at(center_x);

        if alpha > 0.0 {
            let top = heights.iter().fold(f32::INFINITY, |low, y| low.min(*y)) - radius;
            let bottom = heights.iter().fold(f32::NEG_INFINITY, |high, y| high.max(*y)) + radius;

            let rows = top.max(area.y).max(0.0).floor() as usize..bottom.min(area.bottom()).min(height).ceil() as usize;
            for row in rows {
                let center_y = row as f32 + 0.5;
                let distance = (0..3)
                    .map(|segment| {
                        let left = column as f32 + segment as f32 - 1.0;
                        segment_distance(center_x, center_y, left, heights[segment], heights[segment + 1])
                    })
                    .fold(f32::INFINITY, f32::min);
                let coverage = (core + 0.5 - distance).clamp(0.0, 1.0);
                let glow = GLOW * smoothstep(1.0 - distance / radius);
                let opacity = (alpha * (CORE * coverage + glow * (1.0 - coverage))).min(1.0);

                blend(pixels, (row * width + column) * 4, color, opacity);
            }
        }

        heights.rotate_left(1);
        heights[3] = boundary(column, 3.0);
    }
}

/// The absolute waveform filled and mirrored around the center line.
fn draw_mirrored_waveform(target: &mut Pixmap, area: Area, points: &[f32], shading: &Shading) {
    /// Opacity relative to the layout's.
    const STRENGTH: f32 = 0.9;

    let center_y = area.center_y();
    let amplitude = area.height * CENTER_SPAN / 2.0;
    let width = target.width() as usize;
    let height = target.height() as f32;
    let last = points.len() - 1;
    let pixels = target.data_mut();

    for column in area.x.floor().max(0.0) as usize..(area.right().ceil().max(0.0) as usize).min(width) {
        let center_x = column as f32 + 0.5;
        let (color, alpha) = shading.at(center_x);
        if alpha <= 0.0 {
            continue;
        }

        let position = ((center_x - area.x) / area.width).clamp(0.0, 1.0) * last as f32;
        let index = (position.floor() as usize).min(last.saturating_sub(1));
        let fraction = position - index as f32;
        let next = points[(index + 1).min(last)].abs();
        let extent = (lerp(points[index].abs(), next, fraction) * amplitude).min(area.height / 2.0);
        let top = center_y - extent;
        let bottom = center_y + extent;

        for row in top.max(0.0).floor() as usize..bottom.min(height).ceil() as usize {
            let row_top = row as f32;
            let coverage = (bottom.min(row_top + 1.0) - top.max(row_top)).clamp(0.0, 1.0);
            blend(pixels, (row * width + column) * 4, color, alpha * STRENGTH * coverage);
        }
    }
}

/// Box of the bar at `slot` (in slots of `pitch`, fractional while
/// scrolling), `width` wide and centered in the slot on whole device pixels.
fn column_box(area: Area, slot: f32, pitch: f32, width: f32, top: f32, height: f32) -> Area {
    let center = area.x + (slot + 0.5) * pitch;
    let left = (center - width / 2.0).round();

    Area { x: left, y: top, width: width.round().max(1.0), height }
}

/// Fills a rounded box source-over with the shading at `strength` times its
/// opacity.
fn fill_box(target: &mut Pixmap, area: Area, radius: f32, bottom: Bottom, shading: &Shading, strength: f32) {
    let width = target.width() as usize;
    let height = target.height() as usize;
    let radius = radius.min(area.width / 2.0).min(area.height / 2.0).max(0.0);

    // A square bottom is the rounded shape extended below the box and cut.
    let shape = match bottom {
        Bottom::Rounded => area,
        Bottom::Square => Area { height: area.height + radius, ..area },
    };
    let half_width = shape.width / 2.0 - radius;
    let half_height = shape.height / 2.0 - radius;
    let center_x = shape.center_x();
    let center_y = shape.center_y();
    let pixels = target.data_mut();

    let rows = area.y.floor().max(0.0) as usize..(area.bottom().ceil().max(0.0) as usize).min(height);
    let columns = area.x.floor().max(0.0) as usize..(area.right().ceil().max(0.0) as usize).min(width);
    for column in columns {
        let x = column as f32 + 0.5;
        let (color, alpha) = shading.at(x);
        let alpha = (alpha * strength).min(1.0);
        if alpha <= 0.0 {
            continue;
        }

        let outside_x = (x - center_x).abs() - half_width;
        for row in rows.clone() {
            let y = row as f32 + 0.5;
            let outside_y = (y - center_y).abs() - half_height;
            let distance = outside_x.max(0.0).hypot(outside_y.max(0.0)) + outside_x.max(outside_y).min(0.0) - radius;
            let mut coverage = (0.5 - distance).clamp(0.0, 1.0);
            if bottom == Bottom::Square {
                coverage *= (area.bottom() - row as f32).clamp(0.0, 1.0);
            }

            blend(pixels, (row * width + column) * 4, color, alpha * coverage);
        }
    }
}

/// Draws `color` at `opacity` source-over onto the premultiplied pixel at
/// byte `offset`.
fn blend(pixels: &mut [u8], offset: usize, color: [f32; 3], opacity: f32) {
    if opacity < 1.0 / 512.0 {
        return;
    }

    let pixel = &mut pixels[offset..offset + 4];
    let inverse = 1.0 - opacity;
    for channel in 0..3 {
        pixel[channel] = (color[channel] * opacity + f32::from(pixel[channel]) * inverse + 0.5) as u8;
    }
    pixel[3] = (255.0 * opacity + f32::from(pixel[3]) * inverse + 0.5) as u8;
}

/// Catmull-Rom spline through evenly spaced `points` at `fraction` of the
/// way across.
fn catmull_rom(points: &[f32], fraction: f32) -> f32 {
    let last = points.len() - 1;
    let point = |index: usize| points[index.min(last)];
    let position = fraction.clamp(0.0, 1.0) * last as f32;
    let index = (position.floor() as usize).min(last.saturating_sub(1));
    let t = position - index as f32;
    let t2 = t * t;
    let t3 = t2 * t;

    (-0.5 * t3 + t2 - 0.5 * t) * point(index.saturating_sub(1))
        + (1.5 * t3 - 2.5 * t2 + 1.0) * point(index)
        + (-1.5 * t3 + 2.0 * t2 + 0.5 * t) * point(index + 1)
        + (0.5 * t3 - 0.5 * t2) * point(index + 2)
}

/// Distance from `(x, y)` to the segment from `(left, left_y)` to
/// `(left + 1, right_y)`.
fn segment_distance(x: f32, y: f32, left: f32, left_y: f32, right_y: f32) -> f32 {
    let rise = right_y - left_y;
    let along = (((x - left) + (y - left_y) * rise) / (1.0 + rise * rise)).clamp(0.0, 1.0);
    let dx = x - (left + along);
    let dy = y - (left_y + rise * along);

    dx.hypot(dy)
}

/// Smooth 0..=1 ramp of `t`, clamped.
fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);

    t * t * (3.0 - 2.0 * t)
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn channels(rgb: Rgb) -> [f32; 3] {
    [f32::from(rgb.r), f32::from(rgb.g), f32::from(rgb.b)]
}

/// Area-weighted resampling of `source` onto `out`: averages when shrinking,
/// repeats when growing. An empty source gives zeros.
fn resample(source: &[f32], out: &mut [f32]) {
    if source.is_empty() || out.is_empty() {
        out.fill(0.0);
        return;
    }

    let ratio = source.len() as f32 / out.len() as f32;
    for (index, value) in out.iter_mut().enumerate() {
        let start = index as f32 * ratio;
        let end = start + ratio;
        let mut sum = 0.0;
        let mut position = start;
        while position < end {
            let sample = (position.floor() as usize).min(source.len() - 1);
            let next = ((sample + 1) as f32).min(end);
            sum += source[sample] * (next - position);
            if next <= position {
                break;
            }
            position = next;
        }

        *value = sum / ratio;
    }
}

/// Rounds each value to a multiple of `1 / steps`.
fn quantize(values: &mut [f32], steps: f32) {
    for value in values {
        *value = (*value * steps).round() / steps;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_averages_and_repeats() {
        let mut shrunk = [0.0; 2];
        resample(&[1.0, 3.0, 5.0, 7.0], &mut shrunk);
        assert_eq!(shrunk, [2.0, 6.0]);

        let mut grown = [0.0; 4];
        resample(&[1.0, 3.0], &mut grown);
        assert_eq!(grown, [1.0, 1.0, 3.0, 3.0]);

        let mut empty = [5.0; 3];
        resample(&[], &mut empty);
        assert_eq!(empty, [0.0; 3]);
    }
}

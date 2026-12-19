use crate::color::Oklab;
use crate::color::Rgb;
use crate::color::hue_distance;
use crate::color::srgb_to_linear;

/// The card base color that text and the accent sit on.
pub(crate) const CARD_BASE: Rgb = Rgb::new(14, 14, 18);

/// Colors derived from the album art.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Label, progress fill and knob glow. Readable on the card base.
    pub accent: Rgb,

    pub glow_primary: Rgb,
    pub glow_secondary: Rgb,
}

impl Palette {
    /// The palette for a track without artwork.
    pub fn neutral() -> Palette {
        Palette {
            accent: Oklab { l: 0.86, a: 0.0, b: 0.0 }.to_rgb(),
            glow_primary: Rgb::new(92, 102, 124),
            glow_secondary: Rgb::new(70, 72, 96),
        }
    }

    /// Extracts a palette from straight-alpha RGBA8 pixels.
    pub(crate) fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Palette {
        let samples = downsample(width, height, rgba);
        if samples.is_empty() {
            return Palette::neutral();
        }

        let clusters = cluster(&samples);
        let total = samples.len() as f32;
        let Some(most_populous) = clusters.first() else {
            return Palette::neutral();
        };

        // Clusters are ordered by population. Grayscale art has no cluster with
        // real chroma, and then the most populous one leads.
        let (primary_index, primary) = clusters
            .iter()
            .enumerate()
            .find(|(_, cluster)| cluster.center.chroma() >= REAL_CHROMA)
            .unwrap_or((0, most_populous));
        let primary = primary.center;

        let secondary = clusters
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != primary_index)
            .map(|(_, cluster)| cluster.center)
            .find(|center| center.chroma() >= REAL_CHROMA && hue_distance(center.hue(), primary.hue()) >= DISTINCT_HUE)
            .unwrap_or_else(|| derived_secondary(primary));

        // Art without real chroma gets a neutral light accent.
        let accent = clusters
            .iter()
            .filter(|cluster| cluster.center.chroma() >= REAL_CHROMA)
            .max_by(|a, b| a.vividness(total).total_cmp(&b.vividness(total)))
            .map_or(Oklab { l: 0.86, a: 0.0, b: 0.0 }, |cluster| cluster.center);

        Palette { accent: readable_accent(accent), glow_primary: glow(primary), glow_secondary: glow(secondary) }
    }
}

/// Chroma below which a color reads as gray.
const REAL_CHROMA: f32 = 0.04;

/// 35 degrees.
const DISTINCT_HUE: f32 = 0.61;

#[derive(Clone, Copy, Debug)]
struct Cluster {
    center: Oklab,
    population: usize,
}

impl Cluster {
    fn vividness(&self, total: f32) -> f32 {
        self.center.chroma() * (self.population as f32 / total).sqrt()
    }
}

/// Box-averages the image to at most 64x64 cells in linear light and returns
/// the mostly opaque cells in Oklab.
fn downsample(width: u32, height: u32, rgba: &[u8]) -> Vec<Oklab> {
    const MAX_EDGE: u32 = 64;

    let width = width as usize;
    let height = height as usize;
    let step = width.max(height).div_ceil(MAX_EDGE as usize).max(1);
    let mut samples = Vec::with_capacity(width.div_ceil(step) * height.div_ceil(step));

    for cell_y in (0..height).step_by(step) {
        for cell_x in (0..width).step_by(step) {
            let mut sum = [0.0f32; 3];
            let mut weight = 0.0f32;
            let mut pixels = 0usize;

            for y in cell_y..(cell_y + step).min(height) {
                for x in cell_x..(cell_x + step).min(width) {
                    let offset = (y * width + x) * 4;
                    let alpha = f32::from(rgba[offset + 3]) / 255.0;
                    sum[0] += srgb_to_linear(rgba[offset]) * alpha;
                    sum[1] += srgb_to_linear(rgba[offset + 1]) * alpha;
                    sum[2] += srgb_to_linear(rgba[offset + 2]) * alpha;
                    weight += alpha;
                    pixels += 1;
                }
            }

            if weight < pixels as f32 * 0.5 {
                continue;
            }

            samples.push(Oklab::from_linear([sum[0] / weight, sum[1] / weight, sum[2] / weight]));
        }
    }

    samples
}

/// K-means in Oklab with farthest-point seeding, which is deterministic.
/// Returns clusters ordered by population, largest first.
fn cluster(samples: &[Oklab]) -> Vec<Cluster> {
    const K: usize = 5;
    const ITERATIONS: usize = 16;

    let count = samples.len() as f32;
    let mean = samples.iter().fold(Oklab { l: 0.0, a: 0.0, b: 0.0 }, |sum, sample| Oklab {
        l: sum.l + sample.l / count,
        a: sum.a + sample.a / count,
        b: sum.b + sample.b / count,
    });

    let mut centers = Vec::with_capacity(K);
    let mut nearest = vec![f32::INFINITY; samples.len()];
    let mut next = mean;
    while centers.len() < K {
        centers.push(next);
        for (distance, sample) in nearest.iter_mut().zip(samples) {
            *distance = distance.min(sample.distance_squared(next));
        }

        let Some((farthest, distance)) =
            nearest.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(index, distance)| (index, *distance))
        else {
            break;
        };

        // The remaining samples coincide with existing centers.
        if distance < 1e-6 {
            break;
        }

        next = samples[farthest];
    }

    let mut assignment = vec![0usize; samples.len()];
    let mut populations = vec![0usize; centers.len()];
    for _ in 0..ITERATIONS {
        let mut sums = vec![[0.0f32; 3]; centers.len()];
        populations.iter_mut().for_each(|population| *population = 0);

        for (slot, sample) in assignment.iter_mut().zip(samples) {
            let index = nearest_center(&centers, *sample);
            *slot = index;
            populations[index] += 1;
            sums[index][0] += sample.l;
            sums[index][1] += sample.a;
            sums[index][2] += sample.b;
        }

        let mut moved = false;
        for ((center, sum), population) in centers.iter_mut().zip(&sums).zip(&populations) {
            if *population == 0 {
                continue;
            }

            let size = *population as f32;
            let updated = Oklab { l: sum[0] / size, a: sum[1] / size, b: sum[2] / size };
            moved |= updated.distance_squared(*center) > 1e-8;
            *center = updated;
        }

        if !moved {
            break;
        }
    }

    let mut clusters: Vec<Cluster> = centers
        .into_iter()
        .zip(populations)
        .filter(|(_, population)| *population > 0)
        .map(|(center, population)| Cluster { center, population })
        .collect();
    clusters.sort_by_key(|cluster| std::cmp::Reverse(cluster.population));

    clusters
}

/// Index of the center closest to `sample`. `centers` always holds at least
/// the seed center, so the fallback index is never used.
fn nearest_center(centers: &[Oklab], sample: Oklab) -> usize {
    centers
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.distance_squared(sample).total_cmp(&b.1.distance_squared(sample)))
        .map_or(0, |(index, _)| index)
}

/// A second glow color when the art has only one hue: the primary turned
/// toward magenta and darkened, as in the approved design.
fn derived_secondary(primary: Oklab) -> Oklab {
    if primary.chroma() < REAL_CHROMA {
        return primary.with_lightness(primary.l - 0.12);
    }

    let hue = primary.hue() - 0.7;
    let chroma = primary.chroma();

    Oklab { l: primary.l - 0.08, a: chroma * hue.cos(), b: chroma * hue.sin() }
}

/// Keeps glows bright enough to show on the dark base and dim enough not to
/// wash out the text.
fn glow(color: Oklab) -> Rgb {
    color.with_lightness(color.l.clamp(0.5, 0.78)).to_rgb()
}

/// Raises lightness until the accent reaches WCAG contrast 4.5 against the
/// card base.
fn readable_accent(color: Oklab) -> Rgb {
    const MIN_CONTRAST: f32 = 4.5;

    let mut lightness = color.l.max(0.7);
    loop {
        let rgb = color.with_lightness(lightness).to_rgb();
        if rgb.contrast_ratio(CARD_BASE) >= MIN_CONTRAST || lightness >= 1.0 {
            return rgb;
        }

        lightness = (lightness + 0.01).min(1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(rgb: Rgb) -> Vec<u8> {
        std::iter::repeat_n([rgb.r, rgb.g, rgb.b, 255], 32 * 32).flatten().collect()
    }

    fn gradient(from: Rgb, to: Rgb) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(48 * 48 * 4);
        for _ in 0..48 {
            for x in 0..48 {
                let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * x as f32 / 47.0).round() as u8;
                rgba.extend_from_slice(&[mix(from.r, to.r), mix(from.g, to.g), mix(from.b, to.b), 255]);
            }
        }

        rgba
    }

    #[test]
    fn grayscale_art_gives_neutral_accent() {
        let palette = Palette::from_rgba(48, 48, &gradient(Rgb::new(0, 0, 0), Rgb::new(255, 255, 255)));

        assert!(Oklab::from_rgb(palette.accent).chroma() < 0.01, "{palette:?}");
    }

    #[test]
    fn single_vivid_hue_sets_accent_hue() {
        for color in [Rgb::new(30, 120, 230), Rgb::new(220, 40, 60), Rgb::new(40, 200, 90)] {
            let palette = Palette::from_rgba(32, 32, &solid(color));
            let distance = hue_distance(Oklab::from_rgb(palette.accent).hue(), Oklab::from_rgb(color).hue());

            assert!(distance < 0.26, "{color:?} -> {palette:?}");
        }
    }

    #[test]
    fn accent_is_readable_on_card_base() {
        let arts = [Rgb::new(0, 0, 0), Rgb::new(255, 255, 255), Rgb::new(12, 18, 58), Rgb::new(240, 220, 30)];
        for art in arts {
            let palette = Palette::from_rgba(32, 32, &solid(art));

            assert!(palette.accent.contrast_ratio(CARD_BASE) >= 4.5, "{art:?} -> {palette:?}");
        }
    }

    #[test]
    fn two_hue_art_gives_distinct_glows() {
        let palette = Palette::from_rgba(48, 48, &gradient(Rgb::new(255, 122, 89), Rgb::new(40, 80, 220)));
        let primary = Oklab::from_rgb(palette.glow_primary);
        let secondary = Oklab::from_rgb(palette.glow_secondary);

        assert!(hue_distance(primary.hue(), secondary.hue()) >= DISTINCT_HUE, "{palette:?}");
    }

    #[test]
    fn transparent_art_gives_neutral_palette() {
        let palette = Palette::from_rgba(2, 2, &[0; 16]);

        assert_eq!(palette, Palette::neutral());
    }
}

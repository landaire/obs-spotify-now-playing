use crate::artwork::Artwork;
use crate::error::ArtworkError;

/// Synthetic album art in the style of the approved mockup, for previews and
/// tests: a conic gradient, a sun disc and a translucent circle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SampleArt {
    /// Coral, magenta and violet, as in the mockup.
    Warm,

    /// Cyan, blue and navy.
    Cool,

    /// Grays only.
    Gray,
}

impl SampleArt {
    pub const ALL: [SampleArt; 3] = [SampleArt::Warm, SampleArt::Cool, SampleArt::Gray];

    pub fn name(self) -> &'static str {
        match self {
            SampleArt::Warm => "warm",
            SampleArt::Cool => "cool",
            SampleArt::Gray => "gray",
        }
    }

    /// Draws the art at `edge` by `edge` pixels.
    pub fn draw(self, edge: u32) -> Result<Artwork, ArtworkError> {
        let colors = self.colors();
        let size = edge as f32;
        let mut rgba = Vec::with_capacity((edge * edge * 4) as usize);

        for y in 0..edge {
            for x in 0..edge {
                let px = (x as f32 + 0.5) / size;
                let py = (y as f32 + 0.5) / size;

                // CSS conic angles start at the top and run clockwise.
                let angle = (px - 0.6).atan2(-(py - 0.6)).to_degrees();
                let turn = (angle - 210.0).rem_euclid(360.0) / 360.0;
                let stops = [colors.conic[0], colors.conic[1], colors.conic[2], colors.conic[0]];
                let segment = ((turn * 3.0) as usize).min(2);
                let local = turn * 3.0 - segment as f32;
                let mut color = mix(stops[segment], stops[segment + 1], local);

                let circle = ((px - 0.7).powi(2) + (py - 0.7).powi(2)).sqrt();
                if circle < 0.3 {
                    color = mix(color, [255, 255, 255], 0.15);
                }

                let sun = ((px - 0.3).powi(2) + (py - 0.35).powi(2)).sqrt();
                let sun_coverage = ((0.115 - sun) * size + 0.5).clamp(0.0, 1.0);
                color = mix(color, colors.sun, sun_coverage);

                rgba.extend_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }

        Artwork::from_rgba(edge, edge, rgba)
    }

    fn colors(self) -> SampleColors {
        match self {
            SampleArt::Warm => {
                SampleColors { conic: [[255, 122, 89], [194, 71, 126], [90, 42, 130]], sun: [255, 208, 138] }
            }
            SampleArt::Cool => {
                SampleColors { conic: [[34, 211, 238], [59, 130, 246], [30, 41, 120]], sun: [220, 240, 255] }
            }
            SampleArt::Gray => {
                SampleColors { conic: [[200, 200, 200], [120, 120, 120], [50, 50, 50]], sun: [240, 240, 240] }
            }
        }
    }
}

struct SampleColors {
    /// Stops of the conic gradient, which wraps back to the first.
    conic: [[u8; 3]; 3],
    sun: [u8; 3],
}

fn mix(from: [u8; 3], to: [u8; 3], amount: f32) -> [u8; 3] {
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;

    [channel(from[0], to[0]), channel(from[1], to[1]), channel(from[2], to[2])]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_palettes_follow_the_art() {
        let palettes: Vec<_> = SampleArt::ALL
            .into_iter()
            .map(|art| (art.name(), *art.draw(256).expect("sample art has pixels").palette()))
            .collect();

        insta::assert_debug_snapshot!(palettes);
    }
}

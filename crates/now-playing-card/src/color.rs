/// An sRGB color with 8-bit channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    /// WCAG 2 relative luminance.
    pub fn relative_luminance(self) -> f32 {
        let [r, g, b] = self.to_linear();

        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG 2 contrast ratio, 1.0 to 21.0.
    pub fn contrast_ratio(self, other: Rgb) -> f32 {
        let a = self.relative_luminance();
        let b = other.relative_luminance();
        let (light, dark) = if a > b { (a, b) } else { (b, a) };

        (light + 0.05) / (dark + 0.05)
    }

    pub(crate) fn to_linear(self) -> [f32; 3] {
        [srgb_to_linear(self.r), srgb_to_linear(self.g), srgb_to_linear(self.b)]
    }

    pub(crate) fn from_linear(linear: [f32; 3]) -> Rgb {
        Rgb { r: linear_to_srgb(linear[0]), g: linear_to_srgb(linear[1]), b: linear_to_srgb(linear[2]) }
    }

    /// The CSS `saturate()` filter.
    pub(crate) fn saturate(self, amount: f32) -> Rgb {
        let [r, g, b] = saturate_channels([f32::from(self.r), f32::from(self.g), f32::from(self.b)], amount);

        Rgb { r: channel_from_f32(r), g: channel_from_f32(g), b: channel_from_f32(b) }
    }
}

/// A color in the Oklab perceptual space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

impl Oklab {
    pub fn from_rgb(rgb: Rgb) -> Oklab {
        Oklab::from_linear(rgb.to_linear())
    }

    pub fn from_linear([r, g, b]: [f32; 3]) -> Oklab {
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();

        Oklab {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        }
    }

    fn to_linear_unclamped(self) -> [f32; 3] {
        let l = (self.l + 0.396_337_78 * self.a + 0.215_803_76 * self.b).powi(3);
        let m = (self.l - 0.105_561_346 * self.a - 0.063_854_17 * self.b).powi(3);
        let s = (self.l - 0.089_484_18 * self.a - 1.291_485_5 * self.b).powi(3);

        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }

    /// Converts to sRGB, reducing chroma at constant lightness and hue until the
    /// color is inside the gamut.
    pub fn to_rgb(self) -> Rgb {
        let in_gamut = |linear: [f32; 3]| linear.iter().all(|channel| (-0.0005..=1.0005).contains(channel));

        let linear = self.to_linear_unclamped();
        if in_gamut(linear) {
            return Rgb::from_linear(linear);
        }

        let mut low = 0.0f32;
        let mut high = 1.0f32;
        for _ in 0..20 {
            let middle = (low + high) / 2.0;
            let candidate = Oklab { l: self.l, a: self.a * middle, b: self.b * middle };
            if in_gamut(candidate.to_linear_unclamped()) {
                low = middle;
            } else {
                high = middle;
            }
        }

        Rgb::from_linear(Oklab { l: self.l, a: self.a * low, b: self.b * low }.to_linear_unclamped())
    }

    pub fn chroma(self) -> f32 {
        self.a.hypot(self.b)
    }

    /// Hue angle in radians.
    pub fn hue(self) -> f32 {
        self.b.atan2(self.a)
    }

    pub fn distance_squared(self, other: Oklab) -> f32 {
        let dl = self.l - other.l;
        let da = self.a - other.a;
        let db = self.b - other.b;

        dl * dl + da * da + db * db
    }

    pub fn with_lightness(self, l: f32) -> Oklab {
        Oklab { l, ..self }
    }
}

/// Absolute difference between two hue angles in radians, 0 to pi.
pub(crate) fn hue_distance(a: f32, b: f32) -> f32 {
    let difference = (a - b).rem_euclid(std::f32::consts::TAU);

    difference.min(std::f32::consts::TAU - difference)
}

/// The CSS `saturate()` matrix applied to sRGB channel values.
pub(crate) fn saturate_channels([r, g, b]: [f32; 3], amount: f32) -> [f32; 3] {
    let s = amount;

    [
        (0.213 + 0.787 * s) * r + (0.715 - 0.715 * s) * g + (0.072 - 0.072 * s) * b,
        (0.213 - 0.213 * s) * r + (0.715 + 0.285 * s) * g + (0.072 - 0.072 * s) * b,
        (0.213 - 0.213 * s) * r + (0.715 - 0.715 * s) * g + (0.072 + 0.928 * s) * b,
    ]
}

pub(crate) fn srgb_to_linear(channel: u8) -> f32 {
    let value = f32::from(channel) / 255.0;
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let value = if linear <= 0.003_130_8 { linear * 12.92 } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };

    channel_from_f32(value * 255.0)
}

pub(crate) fn channel_from_f32(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_round_trips_srgb() {
        for rgb in [Rgb::new(255, 122, 89), Rgb::new(14, 14, 18), Rgb::new(0, 0, 255), Rgb::new(255, 255, 255)] {
            assert_eq!(Oklab::from_rgb(rgb).to_rgb(), rgb);
        }
    }

    #[test]
    fn out_of_gamut_colors_keep_lightness_and_hue() {
        let vivid = Oklab { l: 0.8, a: 0.4, b: 0.1 };
        let mapped = Oklab::from_rgb(vivid.to_rgb());

        assert!((mapped.l - 0.8).abs() < 0.01);
        assert!(hue_distance(mapped.hue(), vivid.hue()) < 0.05);
    }
}

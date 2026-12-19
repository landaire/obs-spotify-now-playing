use std::fmt;

use image::RgbaImage;

use crate::error::ArtworkError;
use crate::palette::Palette;

/// Decoded album art and the palette taken from it.
pub struct Artwork {
    image: RgbaImage,
    palette: Palette,
}

impl Artwork {
    /// Decodes JPEG or PNG bytes and extracts the palette. Slow enough to keep
    /// off the render thread.
    pub fn decode(bytes: &[u8]) -> Result<Artwork, ArtworkError> {
        let image = image::load_from_memory(bytes).map_err(|source| ArtworkError::Decode { source })?.into_rgba8();

        Artwork::from_image(image)
    }

    /// Wraps straight-alpha RGBA8 pixels, rows top to bottom.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<Artwork, ArtworkError> {
        let len = rgba.len();
        let image = RgbaImage::from_raw(width, height, rgba).ok_or(ArtworkError::Length { width, height, len })?;

        Artwork::from_image(image)
    }

    fn from_image(image: RgbaImage) -> Result<Artwork, ArtworkError> {
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 {
            return Err(ArtworkError::Empty { width, height });
        }

        let palette = Palette::from_rgba(width, height, image.as_raw());

        Ok(Artwork { image, palette })
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    pub fn width(&self) -> u32 {
        self.image.width()
    }

    pub fn height(&self) -> u32 {
        self.image.height()
    }

    /// Center-crops to a square and scales to `edge` pixels with a triangle
    /// filter, premultiplying alpha. Faster than `image::imageops::resize`,
    /// which matters because this runs on the render thread at track changes.
    pub(crate) fn square(&self, edge: u32) -> SquareArt {
        let (width, height) = self.image.dimensions();
        let side = width.min(height) as usize;
        let left = (width as usize - side) / 2;
        let top = (height as usize - side) / 2;
        let edge = edge as usize;
        let stride = width as usize * 4;
        let source = self.image.as_raw();
        let taps = FilterTaps::new(side, edge);

        // The cropped square, premultiplied.
        let mut premultiplied = vec![0u8; side * side * 4];
        for (row, target) in premultiplied.chunks_exact_mut(side * 4).enumerate() {
            let offset = (top + row) * stride + left * 4;
            let pixels = source[offset..offset + side * 4].as_chunks::<4>().0;
            for (target, pixel) in target.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
                let alpha = u32::from(pixel[3]);
                let channel = |value: u8| ((u32::from(value) * alpha + 127) / 255) as u8;
                *target = [channel(pixel[0]), channel(pixel[1]), channel(pixel[2]), pixel[3]];
            }
        }

        // One output row at a time: blend source rows, then resample the
        // blended row horizontally.
        let mut pixels = vec![0u8; edge * edge * 4];
        let mut column_sums = vec![0.0f32; side * 4];
        for (row, output) in pixels.chunks_exact_mut(edge * 4).enumerate() {
            let (row_start, row_weights) = taps.get(row);
            column_sums.fill(0.0);
            for (index, weight) in row_weights.iter().enumerate() {
                let start = (row_start + index) * side * 4;
                for (total, value) in column_sums.iter_mut().zip(&premultiplied[start..start + side * 4]) {
                    *total += f32::from(*value) * weight;
                }
            }

            let columns = column_sums.as_chunks::<4>().0;
            for (column, target) in output.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (column_start, column_weights) = taps.get(column);
                let mut sum = [0.0f32; 4];
                for (pixel, weight) in columns[column_start..column_start + taps.count].iter().zip(column_weights) {
                    for channel in 0..4 {
                        sum[channel] += pixel[channel] * weight;
                    }
                }

                // Premultiplied channels never exceed alpha. min/max instead of
                // clamp, which checks its variable bounds on every call.
                let alpha = sum[3].clamp(0.0, 255.0);
                let channel = |value: f32| (value.max(0.0).min(alpha) + 0.5) as u8;
                *target = [channel(sum[0]), channel(sum[1]), channel(sum[2]), (alpha + 0.5) as u8];
            }
        }

        let opaque = pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == u8::MAX);

        SquareArt { edge: edge as u32, pixels, opaque }
    }
}

impl fmt::Debug for Artwork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Artwork")
            .field("width", &self.image.width())
            .field("height", &self.image.height())
            .field("palette", &self.palette)
            .finish()
    }
}

/// Square artwork at its drawn size, premultiplied RGBA8.
pub(crate) struct SquareArt {
    pub edge: u32,
    pub pixels: Vec<u8>,

    /// Every pixel has full alpha.
    pub opaque: bool,
}

/// Triangle filter weights from `source` to `target` samples, widened when
/// shrinking so every source pixel contributes. Output `index` reads `count`
/// samples from `starts[index]`.
struct FilterTaps {
    count: usize,
    starts: Vec<usize>,
    weights: Vec<f32>,
}

impl FilterTaps {
    fn new(source: usize, target: usize) -> FilterTaps {
        let scale = source as f32 / target as f32;
        let support = scale.max(1.0);

        // Enlarging interpolates between the two nearest samples; shrinking
        // needs every sample under the widened triangle.
        let count = if scale <= 1.0 { 2 } else { (2.0 * support).ceil() as usize + 1 }.min(source);
        let mut starts = Vec::with_capacity(target);
        let mut weights = Vec::with_capacity(target * count);

        for index in 0..target {
            let center = (index as f32 + 0.5) * scale;
            let first_sample = if scale <= 1.0 { center - 0.5 } else { center - support };
            let start = (first_sample.floor().max(0.0) as usize).min(source - count);
            let first = weights.len();
            weights.extend(
                (start..start + count).map(|sample| (1.0 - ((sample as f32 + 0.5) - center).abs() / support).max(0.0)),
            );

            let total: f32 = weights[first..].iter().sum();
            if total > 0.0 {
                weights[first..].iter_mut().for_each(|weight| *weight /= total);
            }
            starts.push(start);
        }

        FilterTaps { count, starts, weights }
    }

    fn get(&self, index: usize) -> (usize, &[f32]) {
        (self.starts[index], &self.weights[index * self.count..(index + 1) * self.count])
    }
}

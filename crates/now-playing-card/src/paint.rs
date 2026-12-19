use tiny_skia::Color;
use tiny_skia::FillRule;
use tiny_skia::GradientStop;
use tiny_skia::LinearGradient;
use tiny_skia::Paint;
use tiny_skia::Path;
use tiny_skia::PathBuilder;
use tiny_skia::Pixmap;
use tiny_skia::Point;
use tiny_skia::RadialGradient;
use tiny_skia::Rect;
use tiny_skia::Shader;
use tiny_skia::SpreadMode;
use tiny_skia::Stroke;
use tiny_skia::Transform;

use crate::artwork::SquareArt;
use crate::color::Rgb;
use crate::color::saturate_channels;
use crate::style::PixelSize;

/// Axis-aligned box in device pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn center_x(&self) -> f32 {
        self.x + self.width / 2.0
    }

    pub fn center_y(&self) -> f32 {
        self.y + self.height / 2.0
    }

    pub fn inset(&self, amount: f32) -> Area {
        Area {
            x: self.x + amount,
            y: self.y + amount,
            width: self.width - 2.0 * amount,
            height: self.height - 2.0 * amount,
        }
    }
}

pub(crate) fn rounded_rect(area: Area, radius: f32) -> Option<Path> {
    // Cubic approximation of a quarter circle.
    const KAPPA: f32 = 0.552_284_8;

    let radius = radius.min(area.width / 2.0).min(area.height / 2.0).max(0.0);
    let handle = radius * (1.0 - KAPPA);
    let left = area.x;
    let top = area.y;
    let right = area.right();
    let bottom = area.bottom();

    let mut builder = PathBuilder::new();
    builder.move_to(left + radius, top);
    builder.line_to(right - radius, top);
    builder.cubic_to(right - handle, top, right, top + handle, right, top + radius);
    builder.line_to(right, bottom - radius);
    builder.cubic_to(right, bottom - handle, right - handle, bottom, right - radius, bottom);
    builder.line_to(left + radius, bottom);
    builder.cubic_to(left + handle, bottom, left, bottom - handle, left, bottom - radius);
    builder.line_to(left, top + radius);
    builder.cubic_to(left, top + handle, left + handle, top, left + radius, top);
    builder.close();

    builder.finish()
}

pub(crate) fn color(rgb: Rgb, alpha: f32) -> Color {
    Color::from_rgba8(rgb.r, rgb.g, rgb.b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}

pub(crate) fn fill(target: &mut Pixmap, path: &Path, rgb: Rgb, alpha: f32) {
    let mut paint = Paint::default();
    paint.set_color(color(rgb, alpha));
    paint.anti_alias = true;
    target.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
}

pub(crate) fn fill_shader(target: &mut Pixmap, path: &Path, shader: Shader<'_>) {
    let paint = Paint { shader, anti_alias: true, ..Paint::default() };
    target.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
}

pub(crate) fn stroke(target: &mut Pixmap, path: &Path, rgb: Rgb, alpha: f32, width: f32) {
    let mut paint = Paint::default();
    paint.set_color(color(rgb, alpha));
    paint.anti_alias = true;
    let stroke = Stroke { width, ..Stroke::default() };
    target.stroke_path(path, &paint, &stroke, Transform::identity(), None);
}

/// An elliptical glow fading from `alpha` at the center to transparent at 70%
/// of the radii, like a CSS `radial-gradient(ellipse ...)`.
pub(crate) struct Glow {
    pub center_x: f32,
    pub center_y: f32,
    pub radius_x: f32,
    pub radius_y: f32,
    pub color: Rgb,
    pub alpha: f32,
}

impl Glow {
    pub fn shader(&self) -> Option<Shader<'static>> {
        let squash = self.radius_y / self.radius_x;
        let center = Point::from_xy(self.center_x, self.center_y / squash);
        let stops =
            vec![GradientStop::new(0.0, color(self.color, self.alpha)), GradientStop::new(0.7, color(self.color, 0.0))];

        RadialGradient::new(
            center,
            0.0,
            center,
            self.radius_x,
            stops,
            SpreadMode::Pad,
            Transform::from_scale(1.0, squash),
        )
    }

    /// Squared vertical term of the normalized distance for row `y`, or None
    /// when the row is outside the glow.
    fn row_term(&self, y: f32) -> Option<f32> {
        let dy = (y - self.center_y) / self.radius_y;
        let term = dy * dy;

        (term < GLOW_EXTENT * GLOW_EXTENT).then_some(term)
    }
}

/// Fraction of the radii where a glow reaches transparency.
const GLOW_EXTENT: f32 = 0.7;

/// Fills a transparent `target` with a rounded rectangle of `base` at
/// `base_alpha` and the glows over it, in one pass. Much faster than gradient
/// shaders over the whole surface.
pub(crate) fn fill_background(
    target: &mut Pixmap,
    area: Area,
    corner: f32,
    base: Rgb,
    base_alpha: f32,
    glows: &[Glow],
) {
    // Glows are smooth, so each row is evaluated every STEP pixels and
    // interpolated linearly in between.
    const STEP: usize = 8;

    let width = target.width() as usize;
    let base = [f32::from(base.r) * base_alpha, f32::from(base.g) * base_alpha, f32::from(base.b) * base_alpha];
    let mut active: Vec<GlowRow> = Vec::with_capacity(glows.len());
    let mut samples = vec![[0.0f32; 4]; width / STEP + 2];

    for (row, line) in target.data_mut().chunks_exact_mut(width * 4).enumerate() {
        let y = row as f32 + 0.5;
        let interior = interior_span(area, corner, y);

        active.clear();
        active.extend(glows.iter().filter_map(|glow| {
            let term = glow.row_term(y)?;

            Some(GlowRow {
                center_x: glow.center_x,
                inverse_radius_x: 1.0 / glow.radius_x,
                term,
                alpha: glow.alpha,
                color: [f32::from(glow.color.r), f32::from(glow.color.g), f32::from(glow.color.b)],
            })
        }));

        for (index, sample) in samples.iter_mut().enumerate() {
            let x = (index * STEP) as f32 + 0.5;
            let mut color = [base[0], base[1], base[2], base_alpha * 255.0];
            for glow in &active {
                let dx = (x - glow.center_x) * glow.inverse_radius_x;
                let distance_squared = dx * dx + glow.term;
                if distance_squared >= GLOW_EXTENT * GLOW_EXTENT {
                    continue;
                }

                let glow_alpha = glow.alpha * (1.0 - distance_squared.sqrt() * (1.0 / GLOW_EXTENT));
                let inverse = 1.0 - glow_alpha;
                for channel in 0..3 {
                    color[channel] = glow.color[channel] * glow_alpha + color[channel] * inverse;
                }
                color[3] = glow_alpha * 255.0 + color[3] * inverse;
            }
            *sample = color;
        }

        let pixels = line.as_chunks_mut::<4>().0;
        for (segment, chunk) in pixels.chunks_mut(STEP).enumerate() {
            let left = samples[segment];
            let right = samples[segment + 1];
            let delta = [0, 1, 2, 3].map(|channel| (right[channel] - left[channel]) * (1.0 / STEP as f32));
            let first_x = (segment * STEP) as f32 + 0.5;
            let last_x = first_x + (chunk.len() - 1) as f32;
            let inside = interior.is_some_and(|span| first_x >= span.start && last_x <= span.end);

            let mut value = left;
            for (offset, pixel) in chunk.iter_mut().enumerate() {
                let coverage = if inside {
                    1.0
                } else {
                    let x = first_x + offset as f32;
                    match interior {
                        Some(span) if x >= span.start && x <= span.end => 1.0,
                        _ => (0.5 - rounded_rect_distance(area, corner, x, y)).clamp(0.0, 1.0),
                    }
                };

                for channel in 0..4 {
                    pixel[channel] = (value[channel] * coverage + 0.5) as u8;
                    value[channel] += delta[channel];
                }
            }
        }
    }
}

/// A glow's constants for one row.
struct GlowRow {
    center_x: f32,
    inverse_radius_x: f32,
    term: f32,
    alpha: f32,
    color: [f32; 3],
}

/// Range of pixel-center x values on row `y` that are fully inside.
#[derive(Clone, Copy, Debug)]
struct Span {
    start: f32,
    end: f32,
}

fn interior_span(area: Area, corner: f32, y: f32) -> Option<Span> {
    let top_band = area.y + corner;
    let bottom_band = area.bottom() - corner;
    if y >= top_band && y <= bottom_band {
        return Some(Span { start: area.x + 0.5, end: area.right() - 0.5 });
    }

    let band_center = if y < top_band { top_band } else { bottom_band };
    let rise = (y - band_center).abs();
    let radius = corner - 0.5;
    if rise >= radius {
        return None;
    }

    let chord = (radius * radius - rise * rise).sqrt();

    Some(Span { start: area.x + corner - chord, end: area.right() - corner + chord })
}

/// Signed distance from a point to the edge of a rounded rectangle, negative
/// inside.
fn rounded_rect_distance(area: Area, corner: f32, x: f32, y: f32) -> f32 {
    let qx = (x - area.center_x()).abs() - (area.width / 2.0 - corner);
    let qy = (y - area.center_y()).abs() - (area.height / 2.0 - corner);

    let outside_x = qx.max(0.0);
    let outside_y = qy.max(0.0);

    (outside_x * outside_x + outside_y * outside_y).sqrt() + qx.max(qy).min(0.0) - corner
}

/// A CSS-like `box-shadow` of black with a Gaussian blur of standard
/// deviation `sigma`, drawn source-over within the target. Pixels inside
/// `hidden`, which opaque content covers afterwards, are skipped.
///
/// The blurred shape is the plain rectangle: a Gaussian blur of a rectangle
/// separates into a column and a row profile, and the corner radius is
/// smaller than the blur.
pub(crate) fn fill_shadow(target: &mut Pixmap, area: Area, sigma: f32, alpha: f32, hidden: Area) {
    let width = target.width() as usize;
    let height = target.height() as usize;
    let reach = 3.0 * sigma;
    let left = (area.x - reach).floor().max(0.0) as usize;
    let right = ((area.right() + reach).ceil().max(0.0) as usize).min(width);
    let top = (area.y - reach).floor().max(0.0) as usize;
    let bottom = ((area.bottom() + reach).ceil().max(0.0) as usize).min(height);
    let spread = sigma * std::f32::consts::SQRT_2;
    let profile =
        |low: f32, high: f32, center: f32| 0.5 * (erfc((low - center) / spread) - erfc((high - center) / spread));
    let columns: Vec<f32> = (left..right).map(|x| profile(area.x, area.right(), x as f32 + 0.5)).collect();
    let pixels = target.data_mut();

    // Columns whose centers lie strictly inside `hidden` horizontally.
    let hidden_first = ((hidden.x - 0.5).floor() + 1.0).max(0.0) as usize;
    let hidden_end = (hidden.right() - 0.5).ceil().max(0.0) as usize;

    for y in top..bottom {
        let center_y = y as f32 + 0.5;
        let row_strength = alpha * profile(area.y, area.bottom(), center_y);
        let row_hidden = center_y > hidden.y && center_y < hidden.bottom();
        let (skip_first, skip_end) = if row_hidden { (hidden_first, hidden_end) } else { (right, right) };
        let visible = (left..skip_first.clamp(left, right)).chain(skip_end.clamp(left, right)..right);

        for x in visible {
            let shadow = row_strength * columns[x - left];
            if shadow <= 0.002 {
                continue;
            }

            let offset = (y * width + x) * 4;
            let inverse = 1.0 - shadow;
            for channel in &mut pixels[offset..offset + 3] {
                *channel = (f32::from(*channel) * inverse + 0.5) as u8;
            }
            pixels[offset + 3] = (shadow * 255.0 + f32::from(pixels[offset + 3]) * inverse + 0.5) as u8;
        }
    }
}

/// Color adjustment applied while drawing artwork.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ArtTone {
    /// CSS `saturate()` amount.
    pub saturation: f32,

    /// Opacity of a black layer over the art.
    pub darken: f32,
}

/// Draws square art source-over with its top left corner at whole pixel
/// `(x, y)`, clipped to rounded corners of radius `corner`.
pub(crate) fn blit_art(target: &mut Pixmap, art: &SquareArt, x: usize, y: usize, corner: f32, tone: Option<ArtTone>) {
    let width = target.width() as usize;
    let height = target.height() as usize;
    let edge = art.edge as usize;
    let area = Area { x: x as f32, y: y as f32, width: edge as f32, height: edge as f32 };
    let pixels = target.data_mut();

    for row in 0..edge.min(height.saturating_sub(y)) {
        let center_y = (y + row) as f32 + 0.5;
        let source_row = &art.pixels[row * edge * 4..(row + 1) * edge * 4];
        let target_start = ((y + row) * width + x) * 4;
        let columns = edge.min(width.saturating_sub(x));
        let target_row = &mut pixels[target_start..target_start + columns * 4];

        // Whole pixels fully inside the rounded shape.
        let interior = interior_span(area, corner, center_y).map(|span| {
            let first = (span.start - area.x - 0.5).ceil().max(0.0) as usize;
            let end = ((span.end - area.x - 0.5).floor() + 1.0).max(0.0) as usize;
            let end = end.min(columns);

            first.min(end)..end
        });

        if tone.is_none()
            && art.opaque
            && let Some(interior) = &interior
        {
            target_row[interior.start * 4..interior.end * 4]
                .copy_from_slice(&source_row[interior.start * 4..interior.end * 4]);
        }

        for column in 0..columns {
            let inside = interior.as_ref().is_some_and(|interior| interior.contains(&column));
            if inside && tone.is_none() && art.opaque {
                continue;
            }

            let coverage = if inside {
                1.0
            } else {
                let center_x = (x + column) as f32 + 0.5;
                (0.5 - rounded_rect_distance(area, corner, center_x, center_y)).clamp(0.0, 1.0)
            };
            if coverage <= 0.0 {
                continue;
            }

            let source = &source_row[column * 4..column * 4 + 4];
            let mut color = [f32::from(source[0]), f32::from(source[1]), f32::from(source[2])];
            let mut alpha = f32::from(source[3]);
            if let Some(tone) = tone {
                color = saturate_channels(color, tone.saturation).map(|channel| channel.clamp(0.0, alpha));
                color = color.map(|channel| channel * (1.0 - tone.darken));
                alpha = tone.darken * 255.0 + alpha * (1.0 - tone.darken);
            }

            let target = &mut target_row[column * 4..column * 4 + 4];
            let inverse = 1.0 - alpha * coverage / 255.0;
            for channel in 0..3 {
                target[channel] = (color[channel] * coverage + f32::from(target[channel]) * inverse + 0.5) as u8;
            }
            target[3] = (alpha * coverage + f32::from(target[3]) * inverse + 0.5) as u8;
        }
    }
}

/// A transparent pixmap. Overlay sizes come from the fixed layout sizes at
/// scale 1 to 3, so they are never zero and always allocate.
pub(crate) fn blank_pixmap(size: PixelSize) -> Pixmap {
    Pixmap::new(size.width, size.height).expect("overlay sizes are nonzero")
}

/// Complementary error function, Abramowitz and Stegun 7.1.26.
fn erfc(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let polynomial = t * (0.254_829_6 + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4))));
    let erfc_abs = polynomial * (-x * x).exp();

    if x >= 0.0 { erfc_abs } else { 2.0 - erfc_abs }
}

pub(crate) fn horizontal_gradient(from_x: f32, to_x: f32, from: Color, to: Color) -> Option<Shader<'static>> {
    LinearGradient::new(
        Point::from_xy(from_x, 0.0),
        Point::from_xy(to_x.max(from_x + 1.0), 0.0),
        vec![GradientStop::new(0.0, from), GradientStop::new(1.0, to)],
        SpreadMode::Pad,
        Transform::identity(),
    )
}

pub(crate) fn rect(area: Area) -> Option<Path> {
    Rect::from_xywh(area.x, area.y, area.width, area.height).map(PathBuilder::from_rect)
}

/// `target = target * (1 - amount) + other * amount` on premultiplied bytes,
/// with `amount` in 1/255 steps.
pub(crate) fn mix_into(target: &mut [u8], other: &[u8], amount: u8) {
    let weight = u32::from(amount);
    let inverse = 255 - weight;
    for (target, other) in target.iter_mut().zip(other) {
        *target = ((u32::from(*target) * inverse + u32::from(*other) * weight + 127) / 255) as u8;
    }
}

/// Multiplies premultiplied bytes by `amount / 255`.
pub(crate) fn scale_alpha(target: &mut [u8], amount: u8) {
    let weight = u32::from(amount);
    for byte in target.iter_mut() {
        *byte = ((u32::from(*byte) * weight + 127) / 255) as u8;
    }
}

/// Converts premultiplied RGBA bytes to straight alpha.
pub(crate) fn unpremultiply(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 || alpha == 255 {
            continue;
        }

        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
}

/// Rectangle of whole device pixels, end exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelRect {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

/// Smallest rectangle holding every pixel of `pixmap` with nonzero alpha, or
/// None when it is fully transparent.
pub(crate) fn opaque_bounds(pixmap: &Pixmap) -> Option<PixelRect> {
    let width = pixmap.width() as usize;
    let mut bounds: Option<PixelRect> = None;
    for (row, line) in pixmap.data().chunks_exact(width * 4).enumerate() {
        let pixels = line.as_chunks::<4>().0;
        let Some(first) = pixels.iter().position(|pixel| pixel[3] != 0) else {
            continue;
        };
        let last = pixels.iter().rposition(|pixel| pixel[3] != 0).unwrap_or(first);

        bounds = Some(match bounds {
            None => PixelRect { left: first, top: row, right: last + 1, bottom: row + 1 },
            Some(bounds) => PixelRect {
                left: bounds.left.min(first),
                top: bounds.top,
                right: bounds.right.max(last + 1),
                bottom: row + 1,
            },
        });
    }

    bounds
}

/// Draws premultiplied `source` source-over onto `target` within `bounds`.
/// Both have the same size.
pub(crate) fn draw_over(target: &mut Pixmap, source: &Pixmap, bounds: PixelRect) {
    let stride = target.width() as usize * 4;
    let target = target.data_mut();
    let source = source.data();

    for row in bounds.top..bounds.bottom {
        let start = row * stride + bounds.left * 4;
        let end = row * stride + bounds.right * 4;
        let target_row = target[start..end].as_chunks_mut::<4>().0;
        let source_row = source[start..end].as_chunks::<4>().0;

        for (target, source) in target_row.iter_mut().zip(source_row) {
            let inverse = 255 - u32::from(source[3]);
            if inverse == 255 {
                continue;
            }
            if inverse == 0 {
                *target = *source;
                continue;
            }

            for channel in 0..4 {
                let blended = u32::from(source[channel]) + (u32::from(target[channel]) * inverse + 127) / 255;
                target[channel] = blended.min(255) as u8;
            }
        }
    }
}

use cosmic_text::Attrs;
use cosmic_text::Buffer;
use cosmic_text::Family;
use cosmic_text::FeatureTag;
use cosmic_text::FontFeatures;
use cosmic_text::LayoutGlyph;
use cosmic_text::Metrics;
use cosmic_text::Shaping;
use cosmic_text::SwashContent;
use cosmic_text::Weight;
use cosmic_text::Wrap;
use tiny_skia::Paint;
use tiny_skia::PathBuilder;
use tiny_skia::Pixmap;
use tiny_skia::Transform;

use crate::cjk::cjk_family;
use crate::cjk::is_cjk;
use crate::color::Rgb;
use crate::fonts::TextEngine;

#[derive(Clone, Copy, Debug)]
pub(crate) struct TextStyle {
    /// Font size in device pixels.
    pub size: f32,
    pub weight: Weight,

    /// Extra advance per character in em.
    pub letter_spacing: Option<f32>,

    /// Use tabular figures so times do not jitter.
    pub tabular: bool,
}

/// One shaped line of text, positioned relative to its origin on the baseline.
#[derive(Clone, Debug)]
pub(crate) struct ShapedText {
    glyphs: Vec<LayoutGlyph>,

    /// Advance width in device pixels.
    pub width: f32,
}

impl ShapedText {
    pub fn shape(engine: &mut TextEngine, family: &str, text: &str, style: TextStyle) -> ShapedText {
        let mut features = FontFeatures::new();
        if style.tabular {
            features.enable(FeatureTag::new(b"tnum"));
        }

        let mut attrs = Attrs::new().family(Family::Name(family)).weight(style.weight).font_features(features);
        if let Some(spacing) = style.letter_spacing {
            attrs = attrs.letter_spacing(spacing);
        }

        // Line breaks would start a second layout run; the overlay shows one line.
        let single_line = text.replace(['\n', '\r'], " ");
        let cjk = cjk_family(engine, family, style.weight, &single_line);
        let cjk_attrs = cjk.map(|cjk| attrs.clone().family(Family::Name(cjk)));

        let mut buffer = Buffer::new(&mut engine.font_system, Metrics::new(style.size, style.size * 1.25));
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
        match &cjk_attrs {
            Some(cjk_attrs) => {
                let spans = split_runs(&single_line).map(|(run, run_is_cjk)| {
                    let run_attrs = if run_is_cjk { cjk_attrs.clone() } else { attrs.clone() };
                    (run, run_attrs)
                });
                buffer.set_rich_text(spans, &attrs, Shaping::Advanced, None);
            }
            None => buffer.set_text(&single_line, &attrs, Shaping::Advanced, None),
        }
        buffer.shape_until_scroll(&mut engine.font_system, false);

        let mut glyphs = Vec::new();
        let mut width = 0.0f32;
        for run in buffer.layout_runs() {
            glyphs.extend_from_slice(run.glyphs);
            width = width.max(run.line_w);
        }

        ShapedText { glyphs, width }
    }

    pub fn draw(&self, engine: &mut TextEngine, target: &mut Pixmap, origin: TextOrigin, paint: TextPaint) {
        self.draw_clipped(engine, target, origin, paint, None)
    }

    /// Draws the text, limited to `clip` when given.
    pub fn draw_clipped(
        &self,
        engine: &mut TextEngine,
        target: &mut Pixmap,
        origin: TextOrigin,
        paint: TextPaint,
        clip: Option<&Clip>,
    ) {
        let TextEngine { font_system, glyphs, .. } = engine;
        let target_width = target.width() as i32;
        let target_height = target.height() as i32;
        let pixels = target.data_mut();

        for glyph in &self.glyphs {
            let physical = glyph.physical((origin.x, origin.baseline), 1.0);
            let Some(image) = glyphs.get_image(font_system, physical.cache_key) else {
                continue;
            };

            let left = physical.x + image.placement.left;
            let top = physical.y - image.placement.top;
            let width = image.placement.width as i32;
            let height = image.placement.height as i32;

            let (clip_start, clip_end) =
                clip.map_or((0, target_width), |clip| (clip.left.floor() as i32, clip.right.ceil() as i32));
            let x_start = left.max(0).max(clip_start);
            let x_end = (left + width).min(target_width).min(clip_end);
            let y_start = top.max(0);
            let y_end = (top + height).min(target_height);
            if x_start >= x_end || y_start >= y_end {
                continue;
            }

            for y in y_start..y_end {
                let source_row = ((y - top) * width) as usize;
                let target_row = (y * target_width) as usize;

                for x in x_start..x_end {
                    let mask = clip.map_or(1.0, |clip| clip.coverage(x as f32 + 0.5)) * paint.alpha;
                    let source_index = source_row + (x - left) as usize;
                    let target_index = (target_row + x as usize) * 4;

                    let (color, coverage) = match image.content {
                        SwashContent::Mask => (paint.color, f32::from(image.data[source_index]) / 255.0),
                        SwashContent::Color => {
                            let texel = &image.data[source_index * 4..source_index * 4 + 4];
                            (Rgb::new(texel[0], texel[1], texel[2]), f32::from(texel[3]) / 255.0)
                        }
                        // Subpixel masks are not requested from the scaler.
                        SwashContent::SubpixelMask => (paint.color, 0.0),
                    };

                    blend_pixel(&mut pixels[target_index..target_index + 4], color, coverage * mask);
                }
            }
        }
    }
}

/// Where a line starts, in device pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextOrigin {
    pub x: f32,
    pub baseline: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TextPaint {
    pub color: Rgb,
    pub alpha: f32,
}

/// Horizontal clip span with optional linear fades at each edge, in device
/// pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clip {
    pub left: f32,
    pub right: f32,

    /// Width of the fade to transparent at each edge.
    pub fade_left: Option<f32>,
    pub fade_right: Option<f32>,
}

impl Clip {
    pub fn coverage(&self, x: f32) -> f32 {
        if x < self.left || x > self.right {
            return 0.0;
        }

        let from_left = self.fade_left.map_or(1.0, |fade| ((x - self.left) / fade).min(1.0));
        let from_right = self.fade_right.map_or(1.0, |fade| ((self.right - x) / fade).min(1.0));

        from_left.min(from_right)
    }
}

/// A line of text runs and drawn separator dots, laid out left to right.
#[derive(Clone, Debug)]
pub(crate) struct RichLine {
    pieces: Vec<Piece>,
    pub width: f32,
}

#[derive(Clone, Debug)]
enum Piece {
    Text { text: ShapedText, x: f32, paint: TextPaint },
    Dot { x: f32, radius: f32, rise: f32, paint: TextPaint },
}

impl RichLine {
    pub fn new() -> RichLine {
        RichLine { pieces: Vec::new(), width: 0.0 }
    }

    pub fn push_text(&mut self, text: ShapedText, paint: TextPaint) {
        let x = self.width;
        self.width += text.width;
        self.pieces.push(Piece::Text { text, x, paint });
    }

    /// A round separator dot centered in `gap` pixels, `rise` pixels above the
    /// baseline.
    pub fn push_dot(&mut self, gap: f32, radius: f32, rise: f32, paint: TextPaint) {
        self.pieces.push(Piece::Dot { x: self.width + gap / 2.0, radius, rise, paint });
        self.width += gap;
    }

    pub fn draw_clipped(
        &self,
        engine: &mut TextEngine,
        target: &mut Pixmap,
        origin: TextOrigin,
        alpha: f32,
        clip: &Clip,
    ) {
        for piece in &self.pieces {
            match piece {
                Piece::Text { text, x, paint } => {
                    let origin = TextOrigin { x: origin.x + x, baseline: origin.baseline };
                    text.draw_clipped(engine, target, origin, paint.faded(alpha), Some(clip));
                }
                Piece::Dot { x, radius, rise, paint } => {
                    let center = origin.x + x;
                    let alpha = paint.alpha * alpha * clip.coverage(center);
                    if alpha <= 0.0 {
                        continue;
                    }

                    let Some(path) = PathBuilder::from_circle(center, origin.baseline - rise, *radius) else {
                        continue;
                    };

                    let color = paint.color;
                    let mut fill = Paint::default();
                    fill.set_color_rgba8(color.r, color.g, color.b, (alpha * 255.0).round() as u8);
                    fill.anti_alias = true;
                    target.fill_path(&path, &fill, tiny_skia::FillRule::Winding, Transform::identity(), None);
                }
            }
        }
    }
}

impl TextPaint {
    pub fn faded(self, alpha: f32) -> TextPaint {
        TextPaint { color: self.color, alpha: self.alpha * alpha }
    }
}

/// Splits `text` into maximal runs of CJK and other characters. Spaces join
/// the run before them.
fn split_runs(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut rest = text;

    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let run_is_cjk = is_cjk(first);
        let end = rest
            .char_indices()
            .find(|(_, character)| *character != ' ' && is_cjk(*character) != run_is_cjk)
            .map_or(rest.len(), |(index, _)| index);
        let (run, remainder) = rest.split_at(end);
        rest = remainder;

        Some((run, run_is_cjk))
    })
}

/// Source-over of a straight color with coverage onto a premultiplied pixel.
fn blend_pixel(pixel: &mut [u8], color: Rgb, coverage: f32) {
    if coverage <= 0.0 {
        return;
    }

    let inverse = 1.0 - coverage;
    let channel = |source: u8, target: u8| (f32::from(source) * coverage + f32::from(target) * inverse + 0.5) as u8;
    pixel[0] = channel(color.r, pixel[0]);
    pixel[1] = channel(color.g, pixel[1]);
    pixel[2] = channel(color.b, pixel[2]);
    pixel[3] = channel(255, pixel[3]);
}

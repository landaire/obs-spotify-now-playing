use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use cosmic_text::Weight;
use tiny_skia::Mask;
use tiny_skia::Path;
use tiny_skia::PathBuilder;
use tiny_skia::Pixmap;
use tiny_skia::SpreadMode;
use tiny_skia::Transform;

use crate::artwork::Artwork;
use crate::artwork::SquareArt;
use crate::color::Oklab;
use crate::color::Rgb;
use crate::fonts::BUNDLED_FAMILY;
use crate::fonts::TextEngine;
use crate::paint;
use crate::paint::Area;
use crate::paint::ArtTone;
use crate::paint::Glow;
use crate::paint::PixelRect;
use crate::palette::CARD_BASE;
use crate::palette::Palette;
use crate::style::AccentColor;
use crate::style::Layout;
use crate::style::Style;
use crate::style::VisualizerMode;
use crate::text::Clip;
use crate::text::RichLine;
use crate::text::ShapedText;
use crate::text::TextOrigin;
use crate::text::TextPaint;
use crate::text::TextStyle;
use crate::track::ProgressClock;
use crate::track::Track;
use crate::track::format_clock;
use crate::visualizer;
use crate::visualizer::EQUALIZER_HEIGHT;
use crate::visualizer::Plan;
use crate::visualizer::Signal;
use crate::visualizer::VisualizerPaint;

const INK: Rgb = Rgb::new(244, 241, 238);
const WHITE: Rgb = Rgb::new(255, 255, 255);
const PAUSED_LABEL: Rgb = Rgb::new(187, 187, 187);

/// CSS `saturate()` amount of the paused look.
const PAUSED_SATURATION: f32 = 0.35;

/// Opacity of the black layer over paused art.
const PAUSED_DARKEN: f32 = 0.45;

/// Space between the end of a scrolling title and its repeat, in layout
/// units.
const MARQUEE_GAP: f32 = 48.0;

/// Identifies one built content; changes whenever its pixels may change for
/// reasons other than time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ContentId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Look {
    Playing,
    Paused,
}

impl Look {
    fn index(self) -> usize {
        match self {
            Look::Playing => 0,
            Look::Paused => 1,
        }
    }
}

/// Result of one `Content::prepare` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Preparation {
    /// A step ran; call again on a later frame.
    Worked,

    /// Nothing is left to do.
    Ready,
}

/// Values that change the drawn pixels over time, quantized to what is
/// visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DynamicState {
    /// None when the position is unknown or progress is hidden.
    pub progress: Option<ProgressState>,
    pub marquee_pixels: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ProgressState {
    pub elapsed_seconds: u64,
    pub fill_pixels: i32,
}

/// Glyphs of the characters used in times, shaped once per style so times
/// can be laid out without shaping every second.
pub(crate) struct TimeGlyphs {
    glyphs: HashMap<char, ShapedText>,
}

impl TimeGlyphs {
    pub fn new(engine: &mut TextEngine, style: &Style) -> TimeGlyphs {
        const CHARACTERS: &str = "0123456789:/ ";

        let scale = style.scale.factor();
        let text_style = TextStyle { size: 13.0 * scale, weight: Weight::NORMAL, letter_spacing: None, tabular: true };
        let family = family(style);
        let glyphs = CHARACTERS
            .chars()
            .map(|character| {
                let mut buffer = [0u8; 4];
                (character, ShapedText::shape(engine, family, character.encode_utf8(&mut buffer), text_style))
            })
            .collect();

        TimeGlyphs { glyphs }
    }

    fn width(&self, text: &str) -> f32 {
        text.chars().filter_map(|character| self.glyphs.get(&character)).map(|glyph| glyph.width).sum()
    }

    fn draw(&self, engine: &mut TextEngine, target: &mut Pixmap, text: &str, origin: TextOrigin, paint: TextPaint) {
        let mut x = origin.x;
        for character in text.chars() {
            let Some(glyph) = self.glyphs.get(&character) else {
                continue;
            };

            glyph.draw(engine, target, TextOrigin { x, baseline: origin.baseline }, paint);
            x += glyph.width;
        }
    }
}

/// One track drawn in one style: shaped text, scaled art and cached static
/// layers.
pub(crate) struct Content {
    pub id: ContentId,
    pub track: Arc<Track>,
    pub clock: ProgressClock,

    /// Start of the marquee cycle.
    pub shown_at: Instant,

    style: Style,
    palette: Palette,
    geometry: Geometry,

    /// Album art at its drawn size. Scaling is deferred, see `prepare`.
    art: Option<SquareArt>,
    unscaled_art: Option<Arc<Artwork>>,
    text: ContentText,

    /// Background, art and text that do not move, per look.
    layers: [Option<Layers>; 2],
    strip_mask: Option<Mask>,
}

/// The cached static parts of one look.
enum Layers {
    /// Background, art and text in one image.
    Flat(Pixmap),

    /// Background and art, and separately the text that goes over the
    /// visualizer.
    Split { background: Pixmap, text: Pixmap, text_bounds: Option<PixelRect> },
}

/// What one draw call draws with and into.
pub(crate) struct Canvas<'a> {
    pub engine: &'a mut TextEngine,
    pub times: &'a TimeGlyphs,
    pub target: &'a mut Pixmap,

    /// Audio for the visualizer, None without an audio source.
    pub audio: Option<&'a Signal>,
}

struct ContentText {
    label_playing: ShapedText,
    label_paused: ShapedText,
    title: RichLine,
    artist: Option<ShapedText>,
    album: Option<RichLine>,
    duration: String,
}

/// Colors of one look.
struct Theme {
    base: Rgb,
    glow_primary: Rgb,
    glow_secondary: Rgb,
    accent: Rgb,
    accent_end: Rgb,
    label: Rgb,
}

pub(crate) struct ContentParts {
    pub id: ContentId,
    pub track: Arc<Track>,
    pub clock: ProgressClock,
    pub shown_at: Instant,
}

impl Content {
    pub fn new(engine: &mut TextEngine, times: &TimeGlyphs, style: &Style, parts: ContentParts) -> Content {
        let ContentParts { id, track, clock, shown_at } = parts;
        let scale = style.scale.factor();
        let family = family(style);

        let mut palette = track.artwork.as_ref().map_or_else(Palette::neutral, |artwork| *artwork.palette());
        if let AccentColor::Fixed(accent) = style.accent {
            palette.accent = accent;
        }

        let duration = format_clock(clock.duration);
        let strip_time_width = times.width(&format!("{duration} / {duration}"));
        let geometry = Geometry::new(style, strip_time_width);

        let unscaled_art = track.artwork.as_ref().map(Arc::clone);
        let text = ContentText::new(engine, family, scale, style.layout, &track);

        let strip_mask = match style.layout {
            Layout::Strip => {
                let size = style.layout.logical_size().to_pixels(style.scale);
                let mut mask = Mask::new(size.width, size.height).expect("overlay sizes are nonzero");
                if let Some(path) = rounded_rect(geometry.bounds, geometry.corner) {
                    mask.fill_path(&path, tiny_skia::FillRule::Winding, true, Transform::identity());
                }

                Some(mask)
            }
            Layout::Card | Layout::Tile => None,
        };

        Content {
            id,
            track,
            clock,
            shown_at,
            style: style.clone(),
            palette,
            geometry,
            art: None,
            unscaled_art,
            text,
            layers: [None, None],
            strip_mask,
        }
    }

    pub fn parts(&self) -> ContentParts {
        ContentParts { id: self.id, track: Arc::clone(&self.track), clock: self.clock, shown_at: self.shown_at }
    }

    fn title_overflows(&self) -> bool {
        self.text.title.width > self.geometry.title.width()
    }

    pub fn dynamic_state(&self, times: &TimeGlyphs, now: Instant) -> DynamicState {
        let progress = self.clock.at(now).and_then(|elapsed| {
            let bar = self.progress_bar(times, elapsed)?;

            Some(ProgressState {
                elapsed_seconds: elapsed.as_secs(),
                fill_pixels: (bar.width * self.clock.fraction(elapsed)).round() as i32,
            })
        });

        DynamicState { progress, marquee_pixels: self.marquee_offset(now) }
    }

    /// Scroll offset of an overflowing title: hold, scroll one copy width
    /// plus the gap, hold again.
    fn marquee_offset(&self, now: Instant) -> i32 {
        const HOLD_SECONDS: f32 = 3.0;
        const SPEED: f32 = 40.0;

        if !self.title_overflows() {
            return 0;
        }

        let scale = self.style.scale.factor();
        let distance = self.text.title.width + MARQUEE_GAP * scale;
        let scroll_seconds = distance / (SPEED * scale);
        let period = HOLD_SECONDS + scroll_seconds;
        let phase = now.saturating_duration_since(self.shown_at).as_secs_f32() % period;
        if phase < HOLD_SECONDS {
            return 0;
        }

        (((phase - HOLD_SECONDS) * SPEED * scale).floor() as i32).min(distance.floor() as i32)
    }

    /// The bar area for a known position, or None when progress is hidden.
    fn progress_bar(&self, times: &TimeGlyphs, elapsed: Duration) -> Option<Area> {
        if !self.style.show_progress {
            return None;
        }

        let scale = self.style.scale.factor();
        match self.geometry.progress {
            ProgressGeometry::Row { left, right, center_y } => {
                let gap = 10.0 * scale;
                let start = left + times.width(&format_clock(elapsed)) + gap;
                let end = right - times.width(&self.text.duration) - gap;
                let height = 4.0 * scale;

                Some(Area { x: start, y: center_y - height / 2.0, width: (end - start).max(0.0), height })
            }
            ProgressGeometry::Strip { .. } => {
                let height = 3.0 * scale;
                let bounds = self.geometry.bounds;

                Some(Area { x: 0.0, y: bounds.bottom() - height, width: bounds.width, height })
            }
        }
    }

    /// Does the next piece of work needed before this content can be shown
    /// in `look`: scaling the art, then building the static layer. Spreading
    /// the work over calls keeps each frame on the graphics thread short.
    pub fn prepare(&mut self, engine: &mut TextEngine, look: Look) -> Preparation {
        if self.scale_art() {
            return Preparation::Worked;
        }
        if self.layers[look.index()].is_some() {
            return Preparation::Ready;
        }

        let layer = self.build_layer(engine, look);
        self.layers[look.index()] = Some(layer);

        Preparation::Worked
    }

    /// Scales the album art unless done already. True when it did work.
    fn scale_art(&mut self) -> bool {
        let Some(artwork) = self.unscaled_art.take() else {
            return false;
        };
        self.art = Some(artwork.square(self.geometry.art.width.round() as u32));

        true
    }

    /// Draws this content in `look` at `now` into the canvas target,
    /// replacing its pixels.
    pub fn draw(&mut self, canvas: &mut Canvas<'_>, look: Look, now: Instant) {
        /// Label bar heights as fractions of `EQUALIZER_HEIGHT`: without audio
        /// while playing, and while paused.
        const EQUALIZER_REST: [f32; 4] = [0.6, 1.0, 0.4, 0.75];
        const EQUALIZER_PAUSED: f32 = 0.25;

        let index = look.index();
        let layers = match self.layers[index].take() {
            Some(layers) => layers,
            None => {
                self.scale_art();
                self.build_layer(canvas.engine, look)
            }
        };
        let theme = self.theme(look);
        match &layers {
            Layers::Flat(layer) => canvas.target.data_mut().copy_from_slice(layer.data()),
            Layers::Split { background, text, text_bounds } => {
                canvas.target.data_mut().copy_from_slice(background.data());
                if let Some(signal) = canvas.audio {
                    self.draw_visualizer(canvas.target, signal, &theme, look);
                }
                if let Some(bounds) = *text_bounds {
                    paint::draw_over(canvas.target, text, bounds);
                }
            }
        }
        self.layers[index] = Some(layers);

        if let Some(label) = self.geometry.label {
            let heights = match look {
                Look::Playing => canvas.audio.and_then(|signal| signal.equalizer).unwrap_or(EQUALIZER_REST),
                Look::Paused => [EQUALIZER_PAUSED; 4],
            };
            draw_equalizer(canvas.target, label, self.style.scale.factor(), theme.label, heights);
        }

        let state = self.dynamic_state(canvas.times, now);
        if self.title_overflows() {
            self.draw_marquee(canvas.engine, canvas.target, state.marquee_pixels);
        }

        // Progress is drawn only while the position is known.
        if let (Some(progress), Some(elapsed)) = (state.progress, self.clock.at(now))
            && let Some(bar) = self.progress_bar(canvas.times, elapsed)
        {
            self.draw_progress(canvas, &theme, bar, progress, elapsed);
        }
    }

    fn draw_visualizer(&self, target: &mut Pixmap, signal: &Signal, theme: &Theme, look: Look) {
        /// Opacity of the visualizer in the paused look.
        const PAUSED_OPACITY: f32 = 0.6;

        let opacity = match look {
            Look::Playing => 1.0,
            Look::Paused => PAUSED_OPACITY,
        };
        let paint = VisualizerPaint {
            mode: self.style.visualizer.mode,
            colors: self.style.visualizer.colors,
            start: theme.accent,
            end: theme.accent_end,
            opacity,
            scale: self.style.scale.factor(),
            layout: self.style.layout,
        };

        visualizer::draw(target, self.geometry.visualizer, signal, &paint);
    }

    fn theme(&self, look: Look) -> Theme {
        let palette = &self.palette;
        let accent_end = Oklab::from_rgb(palette.glow_secondary);
        let accent_end = accent_end.with_lightness(accent_end.l.max(0.62)).to_rgb();
        let theme = Theme {
            base: CARD_BASE,
            glow_primary: palette.glow_primary,
            glow_secondary: palette.glow_secondary,
            accent: palette.accent,
            accent_end,
            label: palette.accent,
        };

        match look {
            Look::Playing => theme,
            Look::Paused => Theme {
                base: theme.base.saturate(PAUSED_SATURATION),
                glow_primary: theme.glow_primary.saturate(PAUSED_SATURATION),
                glow_secondary: theme.glow_secondary.saturate(PAUSED_SATURATION),
                accent: theme.accent.saturate(PAUSED_SATURATION),
                accent_end: theme.accent_end.saturate(PAUSED_SATURATION),
                label: PAUSED_LABEL,
            },
        }
    }

    fn build_layer(&self, engine: &mut TextEngine, look: Look) -> Layers {
        let theme = self.theme(look);
        let size = self.style.layout.logical_size().to_pixels(self.style.scale);
        let mut background = paint::blank_pixmap(size);

        self.draw_background(&mut background, &theme);
        self.draw_art(&mut background, &theme, look);

        if self.style.visualizer.mode == VisualizerMode::Off {
            self.draw_static_text(engine, &mut background, &theme, look);
            return Layers::Flat(background);
        }

        let mut text = paint::blank_pixmap(size);
        self.draw_static_text(engine, &mut text, &theme, look);
        let text_bounds = paint::opaque_bounds(&text);

        Layers::Split { background, text, text_bounds }
    }

    fn draw_static_text(&self, engine: &mut TextEngine, target: &mut Pixmap, theme: &Theme, look: Look) {
        let geometry = &self.geometry;

        if let Some(label) = geometry.label {
            let text = match look {
                Look::Playing => &self.text.label_playing,
                Look::Paused => &self.text.label_paused,
            };
            let origin = TextOrigin { x: label.text_x, baseline: label.baseline };
            text.draw(engine, target, origin, TextPaint { color: theme.label, alpha: 1.0 });
        }

        if !self.title_overflows() {
            let title = geometry.title;
            let origin = TextOrigin { x: title.left, baseline: title.baseline };
            self.text.title.draw_clipped(engine, target, origin, 1.0, &title.clip(None));
        }

        if let (Some(artist), Some(line)) = (&self.text.artist, geometry.artist) {
            let origin = TextOrigin { x: line.left, baseline: line.baseline };
            let fade = (artist.width > line.width()).then_some(FadeEdges::Right);
            let paint = TextPaint { color: INK, alpha: 0.8 };
            artist.draw_clipped(engine, target, origin, paint, Some(&line.clip(fade)));
        }

        if let (Some(album), Some(line)) = (&self.text.album, geometry.album) {
            let origin = TextOrigin { x: line.left, baseline: line.baseline };
            let fade = (album.width > line.width()).then_some(FadeEdges::Right);
            album.draw_clipped(engine, target, origin, 1.0, &line.clip(fade));
        }
    }

    fn draw_background(&self, target: &mut Pixmap, theme: &Theme) {
        let geometry = &self.geometry;
        let scale = self.style.scale.factor();
        let opacity = self.style.background_opacity.get();
        let glow_strength = opacity / 0.78;
        let glows: Vec<Glow> = geometry
            .glows
            .iter()
            .zip([theme.glow_primary, theme.glow_secondary])
            .map(|(spec, color)| Glow {
                center_x: spec.center_x,
                center_y: spec.center_y,
                radius_x: spec.radius_x,
                radius_y: spec.radius_y,
                color,
                alpha: (spec.alpha * glow_strength).min(1.0),
            })
            .collect();
        paint::fill_background(target, geometry.bounds, geometry.corner, theme.base, opacity, &glows);

        if let Some(border) = rounded_rect(geometry.bounds.inset(0.5 * scale), geometry.corner - 0.5 * scale) {
            paint::stroke(target, &border, WHITE, 0.08, scale);
        }
    }

    fn draw_art(&self, target: &mut Pixmap, theme: &Theme, look: Look) {
        let geometry = &self.geometry;
        let scale = self.style.scale.factor();
        let art = geometry.art;
        let Some(shape) = rounded_rect(art, geometry.art_corner) else {
            return;
        };

        // CSS `box-shadow: 0 6px 18px rgba(0, 0, 0, 0.45)`. The art covers its
        // own inner area.
        let shadow_area = Area { y: art.y + 6.0 * scale, ..art };
        let covered = art.inset(geometry.art_corner * 0.3 + scale);
        paint::fill_shadow(target, shadow_area, 9.0 * scale, 0.45, covered);

        match &self.art {
            Some(image) => {
                let tone = match look {
                    Look::Playing => None,
                    Look::Paused => Some(ArtTone { saturation: PAUSED_SATURATION, darken: PAUSED_DARKEN }),
                };
                let x = art.x.round() as usize;
                let y = art.y.round() as usize;
                paint::blit_art(target, image, x, y, geometry.art_corner, tone);
            }
            None => {
                draw_placeholder_art(target, &shape, art, theme);
                if look == Look::Paused {
                    paint::fill(target, &shape, Rgb::new(0, 0, 0), PAUSED_DARKEN);
                }
            }
        }

        if let Some(border) = rounded_rect(art.inset(0.5 * scale), geometry.art_corner - 0.5 * scale) {
            paint::stroke(target, &border, WHITE, 0.12, scale);
        }

        if look == Look::Paused {
            let icon_fraction = if self.style.layout == Layout::Strip { 0.42 } else { 0.25 };
            draw_pause_mark(target, art, art.width * icon_fraction);
        }
    }

    fn draw_marquee(&self, engine: &mut TextEngine, target: &mut Pixmap, offset: i32) {
        let line = self.geometry.title;
        let scale = self.style.scale.factor();
        let fade = if offset > 0 { FadeEdges::Both } else { FadeEdges::Right };
        let clip = line.clip(Some(fade));
        let first = line.left - offset as f32;
        let second = first + self.text.title.width + MARQUEE_GAP * scale;

        for x in [first, second] {
            let origin = TextOrigin { x, baseline: line.baseline };
            self.text.title.draw_clipped(engine, target, origin, 1.0, &clip);
        }
    }

    fn draw_progress(
        &self,
        canvas: &mut Canvas<'_>,
        theme: &Theme,
        bar: Area,
        progress: ProgressState,
        elapsed: Duration,
    ) {
        let Canvas { engine, times, target, .. } = canvas;
        let scale = self.style.scale.factor();
        let elapsed = format_clock(elapsed);
        let fill_width = progress.fill_pixels as f32;

        match self.geometry.progress {
            ProgressGeometry::Row { left, right, center_y } => {
                const ROW_ALPHA: f32 = 0.85;

                let baseline = center_y + 0.3633 * 13.0 * scale;
                let paint = TextPaint { color: INK, alpha: ROW_ALPHA };
                times.draw(engine, target, &elapsed, TextOrigin { x: left, baseline }, paint);
                let duration_x = right - times.width(&self.text.duration);
                times.draw(engine, target, &self.text.duration, TextOrigin { x: duration_x, baseline }, paint);

                let radius = bar.height / 2.0;
                if let Some(track) = rounded_rect(bar, radius) {
                    paint::fill(target, &track, WHITE, 0.18 * ROW_ALPHA);
                }

                let fill_area = Area { width: fill_width, ..bar };
                if fill_width > 0.0
                    && let Some(fill) = rounded_rect(fill_area, radius)
                    && let Some(shader) = paint::horizontal_gradient(
                        bar.x,
                        fill_area.right(),
                        paint::color(theme.accent, ROW_ALPHA),
                        paint::color(theme.accent_end, ROW_ALPHA),
                    )
                {
                    paint::fill_shader(target, &fill, shader);
                }

                let knob_x = bar.x + fill_width;
                let knob_radius = 5.0 * scale;
                let glow = Glow {
                    center_x: knob_x,
                    center_y,
                    radius_x: (knob_radius + 6.0 * scale) / 0.7,
                    radius_y: (knob_radius + 6.0 * scale) / 0.7,
                    color: theme.accent,
                    alpha: 0.7 * ROW_ALPHA,
                };
                if let (Some(shader), Some(area)) =
                    (glow.shader(), PathBuilder::from_circle(knob_x, center_y, knob_radius + 6.0 * scale))
                {
                    paint::fill_shader(target, &area, shader);
                }
                if let Some(knob) = PathBuilder::from_circle(knob_x, center_y, knob_radius) {
                    paint::fill(target, &knob, WHITE, ROW_ALPHA);
                }
            }
            ProgressGeometry::Strip { time_right, time_baseline, .. } => {
                let text = format!("{elapsed} / {}", self.text.duration);
                let origin = TextOrigin { x: time_right - times.width(&text), baseline: time_baseline };
                times.draw(engine, target, &text, origin, TextPaint { color: INK, alpha: 0.7 });

                let fill_area = Area { width: fill_width, ..bar };
                if fill_width > 0.0
                    && let Some(fill) = paint::rect(fill_area)
                    && let Some(shader) = paint::horizontal_gradient(
                        0.0,
                        fill_width,
                        paint::color(theme.accent, 1.0),
                        paint::color(theme.accent_end, 1.0),
                    )
                {
                    let paint = tiny_skia::Paint { shader, anti_alias: true, ..tiny_skia::Paint::default() };
                    target.fill_path(
                        &fill,
                        &paint,
                        tiny_skia::FillRule::Winding,
                        Transform::identity(),
                        self.strip_mask.as_ref(),
                    );
                }
            }
        }
    }
}

impl ContentText {
    fn new(engine: &mut TextEngine, family: &str, scale: f32, layout: Layout, track: &Track) -> ContentText {
        let style =
            |size: f32, weight: Weight| TextStyle { size: size * scale, weight, letter_spacing: None, tabular: false };
        let label_style =
            TextStyle { size: 12.0 * scale, weight: Weight::BOLD, letter_spacing: Some(0.16), tabular: false };
        let artists = track.artists.join(", ");

        let label_playing = ShapedText::shape(engine, family, "NOW PLAYING", label_style);
        let label_paused = ShapedText::shape(engine, family, "PAUSED", label_style);

        let ink = TextPaint { color: INK, alpha: 1.0 };
        let (title, artist, album) = match layout {
            Layout::Card | Layout::Tile => {
                let (title_size, artist_size) = if layout == Layout::Card { (30.0, 20.0) } else { (24.0, 17.0) };
                let mut title = RichLine::new();
                title.push_text(ShapedText::shape(engine, family, &track.title, style(title_size, Weight::BOLD)), ink);
                let artist = ShapedText::shape(engine, family, &artists, style(artist_size, Weight::MEDIUM));

                let album = match layout {
                    Layout::Card => album_line(engine, family, scale, track),
                    Layout::Tile | Layout::Strip => None,
                };

                (title, Some(artist), album)
            }
            Layout::Strip => {
                const SIZE: f32 = 19.0;

                let mut line = RichLine::new();
                line.push_text(ShapedText::shape(engine, family, &track.title, style(SIZE, Weight::BOLD)), ink);
                if !artists.is_empty() {
                    let faded = TextPaint { color: INK, alpha: 0.7 };
                    line.push_dot(SIZE * 1.47 * scale, 0.084 * SIZE * scale, 0.3 * SIZE * scale, faded);
                    line.push_text(ShapedText::shape(engine, family, &artists, style(SIZE, Weight::NORMAL)), faded);
                }

                (line, None, None)
            }
        };

        ContentText { label_playing, label_paused, title, artist, album, duration: format_clock(track.duration) }
    }
}

/// "Album" then a drawn dot then the year, or whichever of the two exists.
fn album_line(engine: &mut TextEngine, family: &str, scale: f32, track: &Track) -> Option<RichLine> {
    const SIZE: f32 = 15.0;

    let style = TextStyle { size: SIZE * scale, weight: Weight::NORMAL, letter_spacing: None, tabular: false };
    let paint = TextPaint { color: INK, alpha: 0.5 };
    let year = track.release_year.map(|year| year.to_string());

    let mut line = RichLine::new();
    if let Some(album) = track.album.as_deref().filter(|album| !album.is_empty()) {
        line.push_text(ShapedText::shape(engine, family, album, style), paint);
        if year.is_some() {
            line.push_dot(SIZE * 0.85 * scale, 0.075 * SIZE * scale, 0.3 * SIZE * scale, paint);
        }
    }
    if let Some(year) = &year {
        line.push_text(ShapedText::shape(engine, family, year, style), paint);
    }

    (line.width > 0.0).then_some(line)
}

fn family(style: &Style) -> &str {
    style.font_family.as_deref().unwrap_or(BUNDLED_FAMILY)
}

fn rounded_rect(area: Area, radius: f32) -> Option<Path> {
    paint::rounded_rect(area, radius)
}

/// Four level bars before the label, `heights` as fractions of the full
/// height.
fn draw_equalizer(target: &mut Pixmap, label: LabelGeometry, scale: f32, color: Rgb, heights: [f32; 4]) {
    for (index, fraction) in heights.into_iter().enumerate() {
        let height = EQUALIZER_HEIGHT * fraction * scale;
        let area = Area {
            x: label.equalizer_x + index as f32 * 5.0 * scale,
            y: label.equalizer_bottom - height,
            width: 3.0 * scale,
            height,
        };
        if let Some(bar) = rounded_rect(area, scale) {
            paint::fill(target, &bar, color, 1.0);
        }
    }
}

/// Two rounded bars centered in `art`, from a 24 unit icon grid.
fn draw_pause_mark(target: &mut Pixmap, art: Area, size: f32) {
    let unit = size / 24.0;
    let origin_x = art.center_x() - size / 2.0;
    let origin_y = art.center_y() - size / 2.0;

    for bar_x in [5.0, 14.0] {
        let area =
            Area { x: origin_x + bar_x * unit, y: origin_y + 4.0 * unit, width: 5.0 * unit, height: 16.0 * unit };
        if let Some(bar) = rounded_rect(area, unit) {
            paint::fill(target, &bar, WHITE, 1.0);
        }
    }
}

/// Art for a track without artwork: a dim gradient in the palette colors with
/// a drawn eighth note.
fn draw_placeholder_art(target: &mut Pixmap, shape: &Path, art: Area, theme: &Theme) {
    let dim = |rgb: Rgb| {
        let lab = Oklab::from_rgb(rgb);
        lab.with_lightness(lab.l * 0.55).to_rgb()
    };
    if let Some(shader) = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(art.x, art.y),
        tiny_skia::Point::from_xy(art.right(), art.bottom()),
        vec![
            tiny_skia::GradientStop::new(0.0, paint::color(dim(theme.glow_primary), 1.0)),
            tiny_skia::GradientStop::new(1.0, paint::color(dim(theme.glow_secondary), 1.0)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        paint::fill_shader(target, shape, shader);
    }

    let unit = art.width;
    let at = |x: f32, y: f32| (art.x + x * unit, art.y + y * unit);

    let mut note = PathBuilder::new();
    let (head_x, head_y) = at(0.43, 0.66);
    let head = tiny_skia::Rect::from_xywh(head_x - 0.1 * unit, head_y - 0.072 * unit, 0.2 * unit, 0.144 * unit);
    if let Some(head) = head {
        note.push_oval(head);
    }

    let (stem_left, stem_top) = at(0.505, 0.28);
    let (stem_right, stem_bottom) = at(0.535, 0.65);
    note.move_to(stem_left, stem_top);
    note.line_to(stem_right, stem_top);
    note.line_to(stem_right, stem_bottom);
    note.line_to(stem_left, stem_bottom);
    note.close();

    let (flag_start_x, flag_start_y) = at(0.535, 0.28);
    let (flag_control_x, flag_control_y) = at(0.66, 0.36);
    let (flag_end_x, flag_end_y) = at(0.64, 0.5);
    let (flag_inner_x, flag_inner_y) = at(0.6, 0.42);
    let (flag_return_x, flag_return_y) = at(0.535, 0.36);
    note.move_to(flag_start_x, flag_start_y);
    note.quad_to(flag_control_x, flag_control_y, flag_end_x, flag_end_y);
    note.quad_to(flag_inner_x, flag_inner_y, flag_return_x, flag_return_y);
    note.close();

    let Some(note) = note.finish() else {
        return;
    };

    let mut paint = tiny_skia::Paint::default();
    paint.set_color(paint::color(WHITE, 0.4));
    paint.anti_alias = true;
    target.fill_path(&note, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
}

#[derive(Clone, Copy, Debug)]
enum FadeEdges {
    Right,
    Both,
}

/// A text line box in device pixels.
#[derive(Clone, Copy, Debug)]
struct LineBox {
    left: f32,
    right: f32,
    baseline: f32,
}

impl LineBox {
    fn width(&self) -> f32 {
        self.right - self.left
    }

    fn clip(&self, fade: Option<FadeEdges>) -> Clip {
        const FADE_FRACTION: f32 = 0.08;

        let fade_width = self.width() * FADE_FRACTION;
        let (fade_left, fade_right) = match fade {
            None => (None, None),
            Some(FadeEdges::Right) => (None, Some(fade_width)),
            Some(FadeEdges::Both) => (Some(fade_width), Some(fade_width)),
        };

        Clip { left: self.left, right: self.right, fade_left, fade_right }
    }
}

#[derive(Clone, Copy, Debug)]
struct LabelGeometry {
    equalizer_x: f32,
    equalizer_bottom: f32,
    text_x: f32,
    baseline: f32,
}

#[derive(Clone, Copy, Debug)]
enum ProgressGeometry {
    /// Elapsed time, bar and duration in a row centered on `center_y`.
    Row { left: f32, right: f32, center_y: f32 },

    /// Time at the right of the text line and a thin line along the bottom.
    Strip { time_right: f32, time_baseline: f32 },
}

#[derive(Clone, Copy, Debug)]
struct GlowSpec {
    center_x: f32,
    center_y: f32,
    radius_x: f32,
    radius_y: f32,
    alpha: f32,
}

/// Positions of every element in device pixels.
#[derive(Clone, Debug)]
struct Geometry {
    bounds: Area,
    corner: f32,
    art: Area,
    art_corner: f32,
    label: Option<LabelGeometry>,
    title: LineBox,
    artist: Option<LineBox>,
    album: Option<LineBox>,
    progress: ProgressGeometry,
    glows: [GlowSpec; 2],

    /// Where the visualizer draws, behind the text.
    visualizer: Area,
}

impl Geometry {
    /// `strip_time_width` is the widest time text of the strip, in device
    /// pixels.
    fn new(style: &Style, strip_time_width: f32) -> Geometry {
        let visualizer_height = Plan::new(style.layout).height;
        let s = style.scale.factor();
        let size = style.layout.logical_size();
        let width = size.width as f32;
        let height = size.height as f32;
        let bounds = Area { x: 0.0, y: 0.0, width: width * s, height: height * s };
        let line =
            |left: f32, right: f32, baseline: f32| LineBox { left: left * s, right: right * s, baseline: baseline * s };
        let area =
            |x: f32, y: f32, width: f32, height: f32| Area { x: x * s, y: y * s, width: width * s, height: height * s };
        let glow = |center_x: f32, center_y: f32, radius_x: f32, radius_y: f32, alpha: f32| GlowSpec {
            center_x: center_x * s,
            center_y: center_y * s,
            radius_x: radius_x * s,
            radius_y: radius_y * s,
            alpha,
        };
        let label = |left: f32, baseline: f32| LabelGeometry {
            equalizer_x: left * s,
            equalizer_bottom: (baseline + 1.14) * s,
            text_x: (left + 26.0) * s,
            baseline: baseline * s,
        };

        match style.layout {
            Layout::Card => Geometry {
                bounds,
                corner: 18.0 * s,
                art: area(16.0, 16.0, 144.0, 144.0),
                art_corner: 10.0 * s,
                label: Some(label(180.0, 32.8)),
                title: line(180.0, 624.0, 72.8),
                artist: Some(line(180.0, 624.0, 104.0)),
                album: style.show_album.then(|| line(180.0, 624.0, 132.0)),
                progress: ProgressGeometry::Row { left: 180.0 * s, right: 624.0 * s, center_y: 149.2 * s },
                glows: [glow(0.0, 88.0, 360.0, 220.0, 0.38), glow(640.0, 176.0, 300.0, 200.0, 0.28)],
                // Between the label row and the progress row.
                visualizer: area(180.0, 40.0, 444.0, visualizer_height),
            },
            Layout::Tile => Geometry {
                bounds,
                corner: 20.0 * s,
                art: area(16.0, 16.0, 268.0, 268.0),
                art_corner: 10.0 * s,
                label: Some(label(16.0, 313.0)),
                title: line(16.0, 284.0, 344.4),
                artist: Some(line(16.0, 284.0, 368.4)),
                album: None,
                progress: ProgressGeometry::Row { left: 16.0 * s, right: 284.0 * s, center_y: 393.2 * s },
                glows: [glow(150.0, 0.0, 300.0, 260.0, 0.42), glow(300.0, 420.0, 260.0, 220.0, 0.28)],
                visualizer: area(16.0, 322.0, 268.0, visualizer_height),
            },
            Layout::Strip => {
                let time_right = 738.0;
                let line_right =
                    if style.show_progress { time_right - strip_time_width / s - 14.0 } else { time_right };

                Geometry {
                    bounds,
                    corner: 32.0 * s,
                    art: area(8.0, 8.0, 48.0, 48.0),
                    art_corner: 24.0 * s,
                    label: None,
                    title: line(70.0, line_right, 40.0),
                    artist: None,
                    album: None,
                    progress: ProgressGeometry::Strip { time_right: time_right * s, time_baseline: 37.6 * s },
                    glows: [glow(0.0, 32.0, 480.0, 160.0, 0.38), glow(760.0, 64.0, 260.0, 90.0, 0.28)],
                    visualizer: area(66.0, 32.0 - visualizer_height / 2.0, line_right - 66.0, visualizer_height),
                }
            }
        }
    }
}

use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use tiny_skia::Pixmap;

use crate::content::Canvas;
use crate::content::Content;
use crate::content::ContentId;
use crate::content::ContentParts;
use crate::content::DynamicState;
use crate::content::Look;
use crate::content::Preparation;
use crate::content::TimeGlyphs;
use crate::fonts::Fonts;
use crate::paint;
use crate::style::LogicalSize;
use crate::style::PixelSize;
use crate::style::Style;
use crate::track::Playback;
use crate::track::ProgressClock;
use crate::visualizer::Signal;
use crate::visualizer::VisualizerFrame;

const SHOW_FADE: Duration = Duration::from_millis(400);
const LOOK_FADE: Duration = Duration::from_millis(250);
const TRACK_CROSSFADE: Duration = Duration::from_millis(500);

/// How long playback may be absent before the overlay hides. Covers
/// transient API errors.
const ABSENT_GRACE: Duration = Duration::from_secs(2);

/// The now playing overlay: tracks playback over time and draws frames.
pub struct Overlay {
    fonts: Fonts,
    style: Style,
    times: TimeGlyphs,

    current: Option<Content>,
    previous: Option<RetiredContent>,

    /// New content prepared over successive updates before it replaces
    /// `current`, so that no single frame scales art and builds a layer.
    incoming: Option<IncomingContent>,
    next_content_id: u64,

    /// 0.0 hidden, 1.0 shown.
    visibility: Fade,

    /// 0.0 playing look, 1.0 paused look.
    look: Fade,
    absent_since: Option<Instant>,

    frame: Pixmap,
    track_scratch: Pixmap,
    look_scratch: Pixmap,
    last_frame: Option<FrameKey>,

    /// Visualizer input of the last `set_visualizer`, valid while
    /// `audio_generation` is Some. The generation changes whenever the
    /// signal does.
    audio: Signal,
    audio_scratch: Signal,
    audio_generation: Option<u64>,
    audio_updates: u64,
}

/// A frame of premultiplied RGBA8, rows top to bottom, stride `width * 4`.
#[derive(Debug)]
pub struct RenderedFrame<'a> {
    pub size: PixelSize,
    pub pixels: &'a [u8],
}

impl RenderedFrame<'_> {
    /// The frame with straight alpha, as image files expect.
    pub fn to_straight_rgba(&self) -> Vec<u8> {
        let mut pixels = self.pixels.to_vec();
        paint::unpremultiply(&mut pixels);

        pixels
    }
}

impl Overlay {
    pub fn new(fonts: Fonts, style: Style) -> Overlay {
        let times = TimeGlyphs::new(&mut fonts.lock(), &style);
        let size = style.layout.logical_size().to_pixels(style.scale);

        Overlay {
            fonts,
            style,
            times,
            current: None,
            previous: None,
            incoming: None,
            next_content_id: 0,
            visibility: Fade::hidden(),
            look: Fade::hidden(),
            absent_since: None,
            frame: paint::blank_pixmap(size),
            track_scratch: paint::blank_pixmap(size),
            look_scratch: paint::blank_pixmap(size),
            last_frame: None,
            audio: Signal::default(),
            audio_scratch: Signal::default(),
            audio_generation: None,
            audio_updates: 0,
        }
    }

    pub fn set_style(&mut self, style: Style) {
        if style == self.style {
            return;
        }

        let size = style.layout.logical_size().to_pixels(style.scale);
        let mut engine = self.fonts.lock();
        self.times = TimeGlyphs::new(&mut engine, &style);
        self.previous = None;
        if let Some(current) = self.current.take() {
            let parts = ContentParts { id: ContentId(self.next_content_id), ..current.parts() };
            self.next_content_id += 1;
            self.current = Some(Content::new(&mut engine, &self.times, &style, parts));
        }
        if let Some(incoming) = self.incoming.take() {
            let parts = ContentParts { id: ContentId(self.next_content_id), ..incoming.content.parts() };
            self.next_content_id += 1;
            let content = Content::new(&mut engine, &self.times, &style, parts);
            self.incoming = Some(IncomingContent { content, arrival: incoming.arrival });
        }
        drop(engine);

        self.frame = paint::blank_pixmap(size);
        self.track_scratch = paint::blank_pixmap(size);
        self.look_scratch = paint::blank_pixmap(size);
        self.last_frame = None;
        // The signal was resampled for the old style.
        self.audio_generation = None;
        self.style = style;
    }

    /// Takes the latest audio, or None when no audio source is set. Call
    /// every frame before `render`. Copies into reused buffers.
    pub fn set_visualizer(&mut self, frame: Option<&VisualizerFrame>) {
        let Some(frame) = frame else {
            self.audio_generation = None;
            return;
        };

        self.audio_scratch.update(&self.style, frame);
        if self.audio_generation.is_some() && self.audio_scratch == self.audio {
            return;
        }

        std::mem::swap(&mut self.audio, &mut self.audio_scratch);
        self.audio_updates += 1;
        self.audio_generation = Some(self.audio_updates);
    }

    /// Takes the latest playback, or None when nothing plays. Call every
    /// frame.
    pub fn update(&mut self, now: Instant, playback: Option<&Playback>) {
        if let Some(previous) = &self.previous
            && now.saturating_duration_since(previous.since) >= TRACK_CROSSFADE
        {
            self.previous = None;
        }

        let Some(playback) = playback else {
            let since = *self.absent_since.get_or_insert(now);
            let hide_at = since + ABSENT_GRACE;
            if now >= hide_at {
                self.visibility.retarget(hide_at, 0.0, SHOW_FADE);
            }
            self.advance_incoming(now);

            return;
        };

        self.absent_since = None;
        self.apply_playback(now, playback);

        let shown = playback.playing || !self.style.hide_when_paused;
        let paused_look = !playback.playing && !self.style.hide_when_paused;
        let hidden_now = self.visibility.value(now) <= 0.0;

        self.visibility.retarget(now, if shown { 1.0 } else { 0.0 }, SHOW_FADE);

        let look = if paused_look { 1.0 } else { 0.0 };
        if hidden_now {
            self.look = Fade::settled(look);
        } else {
            self.look.retarget(now, look, LOOK_FADE);
        }

        self.advance_incoming(now);
    }

    fn apply_playback(&mut self, now: Instant, playback: &Playback) {
        let clock = ProgressClock::from_playback(playback);

        if let Some(current) = &mut self.current
            && Arc::ptr_eq(&current.track, &playback.track)
        {
            current.clock = clock;
            self.incoming = None;
            return;
        }

        if let Some(incoming) = &mut self.incoming
            && Arc::ptr_eq(&incoming.content.track, &playback.track)
        {
            incoming.content.clock = clock;
            return;
        }

        let id = ContentId(self.next_content_id);
        self.next_content_id += 1;
        let track = Arc::clone(&playback.track);

        // A new Arc with the same id carries late metadata such as artwork.
        let refreshed = self.current.as_ref().filter(|current| current.track.id == playback.track.id);
        let (arrival, shown_at) = match refreshed {
            Some(current) => (Arrival::Refresh, current.shown_at),
            None => (Arrival::TrackChange, now),
        };

        let parts = ContentParts { id, track, clock, shown_at };
        let content = Content::new(&mut self.fonts.lock(), &self.times, &self.style, parts);
        self.incoming = Some(IncomingContent { content, arrival });
    }

    /// Runs one preparation step of the incoming content, or swaps it in
    /// once it is ready.
    fn advance_incoming(&mut self, now: Instant) {
        let Some(mut incoming) = self.incoming.take() else {
            return;
        };

        let look = if self.look.target() > 0.5 { Look::Paused } else { Look::Playing };
        let preparation = incoming.content.prepare(&mut self.fonts.lock(), look);
        if preparation == Preparation::Worked {
            self.incoming = Some(incoming);
            return;
        }

        let IncomingContent { mut content, arrival } = incoming;
        match arrival {
            Arrival::Refresh => self.current = Some(content),
            Arrival::TrackChange => {
                content.shown_at = now;
                let visible = self.visibility.value(now) > 0.0;
                let outgoing = self.current.replace(content);
                self.previous = match outgoing {
                    Some(mut content) if visible => {
                        content.clock = content.clock.frozen(now);
                        Some(RetiredContent { content, since: now })
                    }
                    _ => None,
                };
            }
        }
    }

    /// True while new content is being prepared over successive updates; the
    /// previous content stays on screen meanwhile.
    pub fn is_preparing(&self) -> bool {
        self.incoming.is_some()
    }

    /// Draws the frame for `now`. Returns None when the pixels would equal the
    /// last returned frame.
    pub fn render(&mut self, now: Instant) -> Option<RenderedFrame<'_>> {
        let key = self.frame_key(now);
        if self.last_frame.as_ref() == Some(&key) {
            return None;
        }

        match key {
            FrameKey::Blank => self.frame.fill(tiny_skia::Color::TRANSPARENT),
            FrameKey::Drawn { opacity, look, crossfade, .. } => {
                if !self.draw(now, opacity, look, crossfade) {
                    return None;
                }
            }
        }

        self.last_frame = Some(key);

        Some(RenderedFrame { size: self.pixel_size(), pixels: self.frame.data() })
    }

    fn frame_key(&self, now: Instant) -> FrameKey {
        let opacity = quantize(self.visibility.value(now));
        let Some(current) = &self.current else {
            return FrameKey::Blank;
        };
        if opacity == 0 {
            return FrameKey::Blank;
        }

        let previous = self.previous.as_ref().and_then(|previous| {
            let progress = now.saturating_duration_since(previous.since).as_secs_f32() / TRACK_CROSSFADE.as_secs_f32();
            let crossfade = quantize(progress);

            (crossfade < u8::MAX).then(|| {
                let state = previous.content.dynamic_state(&self.times, now);
                (crossfade, ContentFrame { id: previous.content.id, state })
            })
        });

        FrameKey::Drawn {
            opacity,
            look: quantize(self.look.value(now)),
            crossfade: previous.map(|(crossfade, _)| crossfade),
            current: ContentFrame { id: current.id, state: current.dynamic_state(&self.times, now) },
            previous: previous.map(|(_, frame)| frame),
            audio: self.audio_generation,
        }
    }

    /// Draws the current content, and the previous one mixed in during a
    /// track change. False when there is no content to draw.
    fn draw(&mut self, now: Instant, opacity: u8, look: u8, crossfade: Option<u8>) -> bool {
        let mut engine = self.fonts.lock();
        let Some(current) = &mut self.current else {
            return false;
        };
        let audio = self.audio_generation.map(|_| &self.audio);

        let mut canvas = Canvas { engine: &mut engine, times: &self.times, target: &mut self.frame, audio };
        draw_looks(current, &mut canvas, &mut self.look_scratch, look, now);

        if let (Some(crossfade), Some(previous)) = (crossfade, &mut self.previous) {
            let mut canvas = Canvas { engine: &mut engine, times: &self.times, target: &mut self.track_scratch, audio };
            draw_looks(&mut previous.content, &mut canvas, &mut self.look_scratch, look, now);
            paint::mix_into(self.frame.data_mut(), self.track_scratch.data(), u8::MAX - crossfade);
        }

        if opacity < u8::MAX {
            paint::scale_alpha(self.frame.data_mut(), opacity);
        }

        true
    }

    /// Makes the next render() draw and return a frame even when nothing
    /// changed, for example after the caller failed to upload the last one.
    pub fn invalidate(&mut self) {
        self.last_frame = None;
    }

    pub fn logical_size(&self) -> LogicalSize {
        self.style.layout.logical_size()
    }

    pub fn pixel_size(&self) -> PixelSize {
        self.style.layout.logical_size().to_pixels(self.style.scale)
    }

    /// False when fully faded out.
    pub fn is_visible(&self, now: Instant) -> bool {
        self.current.is_some() && quantize(self.visibility.value(now)) > 0
    }

    pub fn style(&self) -> &Style {
        &self.style
    }

    #[cfg(test)]
    fn opacity(&self, now: Instant) -> f32 {
        self.visibility.value(now)
    }
}

struct RetiredContent {
    content: Content,
    since: Instant,
}

struct IncomingContent {
    content: Content,
    arrival: Arrival,
}

/// How incoming content replaces the current content once prepared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arrival {
    /// Another track: crossfade from the current one.
    TrackChange,

    /// The same track with new metadata such as late artwork: swap in place.
    Refresh,
}

/// Everything that determines the pixels of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameKey {
    Blank,
    Drawn {
        opacity: u8,
        look: u8,
        crossfade: Option<u8>,
        current: ContentFrame,
        previous: Option<ContentFrame>,

        /// Generation of the visualizer signal, None without audio.
        audio: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ContentFrame {
    id: ContentId,
    state: DynamicState,
}

/// An eased transition of a value between 0.0 and 1.0.
#[derive(Clone, Copy, Debug)]
struct Fade {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl Fade {
    fn hidden() -> Fade {
        Fade::settled(0.0)
    }

    fn settled(value: f32) -> Fade {
        Fade { from: value, to: value, start: Instant::now(), duration: Duration::ZERO }
    }

    fn target(&self) -> f32 {
        self.to
    }

    fn value(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return self.to;
        }

        let progress = (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32()).min(1.0);

        self.from + (self.to - self.from) * ease_in_out(progress)
    }

    /// Starts moving toward `to` at `at`, from wherever the value is then. A
    /// partial distance takes a proportional part of `full_duration`.
    fn retarget(&mut self, at: Instant, to: f32, full_duration: Duration) {
        if self.to == to {
            return;
        }

        let from = self.value(at);
        *self = Fade { from, to, start: at, duration: full_duration.mul_f32((to - from).abs()) };
    }
}

fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

fn quantize(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Draws `content` with the playing and paused looks mixed by `look`/255.
fn draw_looks(content: &mut Content, canvas: &mut Canvas<'_>, scratch: &mut Pixmap, look: u8, now: Instant) {
    match look {
        0 => content.draw(canvas, Look::Playing, now),
        u8::MAX => content.draw(canvas, Look::Paused, now),
        _ => {
            content.draw(canvas, Look::Playing, now);
            let mut paused =
                Canvas { engine: &mut *canvas.engine, times: canvas.times, target: scratch, audio: canvas.audio };
            content.draw(&mut paused, Look::Paused, now);
            paint::mix_into(canvas.target.data_mut(), scratch.data(), look);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample_art::SampleArt;
    use crate::style::Layout;
    use crate::style::VisualizerMode;
    use crate::style::VisualizerStyle;
    use crate::track::Track;
    use crate::track::TrackId;

    fn track(id: &str, title: &str) -> Arc<Track> {
        Arc::new(Track {
            id: TrackId(id.to_owned()),
            title: title.to_owned(),
            artists: vec![String::from("Kaito Mirai")],
            album: Some(String::from("Low Orbit")),
            release_year: Some(2024),
            duration: Duration::from_secs(231),
            artwork: None,
        })
    }

    fn playback(track: &Arc<Track>, playing: bool, at: Instant) -> Playback {
        Playback { track: Arc::clone(track), playing, progress: Some(Duration::from_secs(102)), observed_at: at }
    }

    fn overlay(style: Style) -> Overlay {
        Overlay::new(Fonts::bundled(), style)
    }

    fn ms(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    /// Updates until incoming content is prepared and shown.
    fn show(overlay: &mut Overlay, now: Instant, playback: &Playback) {
        overlay.update(now, Some(playback));
        for _ in 0..4 {
            if !overlay.is_preparing() {
                return;
            }
            overlay.update(now, Some(playback));
        }

        panic!("content still preparing after five updates");
    }

    #[test]
    fn fades_in_when_playback_appears() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style::default());

        overlay.update(start, Some(&playback(&track, true, start)));

        assert_eq!(overlay.opacity(start), 0.0);
        assert!(overlay.opacity(start + ms(200)) > 0.0);
        assert_eq!(overlay.opacity(start + ms(400)), 1.0);
    }

    #[test]
    fn paused_fades_out_when_hiding_paused() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style::default());
        overlay.update(start, Some(&playback(&track, true, start)));

        let pause = start + ms(1000);
        overlay.update(pause, Some(&playback(&track, false, pause)));

        assert!(overlay.opacity(pause + ms(100)) > 0.0);
        assert_eq!(overlay.opacity(pause + ms(400)), 0.0);
        assert!(!overlay.is_visible(pause + ms(400)));

        let resume = start + ms(2000);
        overlay.update(resume, Some(&playback(&track, true, resume)));

        assert_eq!(overlay.opacity(resume + ms(400)), 1.0);
    }

    #[test]
    fn paused_stays_visible_without_hiding_paused() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style { hide_when_paused: false, ..Style::default() });
        overlay.update(start, Some(&playback(&track, true, start)));

        let pause = start + ms(1000);
        overlay.update(pause, Some(&playback(&track, false, pause)));

        assert_eq!(overlay.opacity(pause + ms(1000)), 1.0);
        assert_eq!(overlay.look.value(pause + ms(250)), 1.0);
    }

    #[test]
    fn absent_playback_waits_before_fading_out() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style::default());
        overlay.update(start, Some(&playback(&track, true, start)));

        let gone = start + ms(1000);
        for step in 0..=19 {
            overlay.update(gone + ms(step * 100), None);
        }
        assert_eq!(overlay.opacity(gone + ms(1900)), 1.0);

        // The update lands late; the fade still starts at the end of the grace.
        overlay.update(gone + ms(2100), None);
        assert_eq!(overlay.opacity(gone + ms(2000)), 1.0);
        assert!(overlay.opacity(gone + ms(2200)) < 1.0);
        assert_eq!(overlay.opacity(gone + ms(2400)), 0.0);
    }

    #[test]
    fn render_skips_unchanged_frames() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style::default());
        show(&mut overlay, start, &playback(&track, true, start));

        let settled = start + ms(500);
        assert!(overlay.render(settled).is_some());
        assert!(overlay.render(settled).is_none());

        // Within the same second, a redraw happens exactly when the bar fill
        // crosses a device pixel.
        let fill = |overlay: &Overlay, now: Instant| {
            overlay
                .current
                .as_ref()
                .and_then(|content| content.dynamic_state(&overlay.times, now).progress)
                .map(|progress| progress.fill_pixels)
        };
        let mut drawn = fill(&overlay, settled);
        let mut redraws = 0;
        for step in 1..400 {
            let now = settled + ms(step);
            let expected = fill(&overlay, now);
            assert_eq!(overlay.render(now).is_some(), expected != drawn, "at {step} ms");
            redraws += usize::from(expected != drawn);
            drawn = expected;
        }

        assert!(redraws > 0);
    }

    #[test]
    fn invalidate_forces_the_next_frame() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style::default());
        show(&mut overlay, start, &playback(&track, true, start));

        let settled = start + ms(500);
        assert!(overlay.render(settled).is_some());
        assert!(overlay.render(settled).is_none());

        overlay.invalidate();
        assert!(overlay.render(settled).is_some());
        assert!(overlay.render(settled).is_none());
    }

    #[test]
    fn unknown_progress_hides_progress_and_does_not_advance() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style::default());
        let unknown = Playback { progress: None, ..playback(&track, true, start) };
        show(&mut overlay, start, &unknown);

        let settled = start + ms(500);
        let state = overlay.current.as_ref().map(|content| content.dynamic_state(&overlay.times, settled));
        assert_eq!(state.map(|state| state.progress), Some(None));

        assert!(overlay.render(settled).is_some());
        assert!(overlay.render(settled + Duration::from_secs(30)).is_none());
    }

    #[test]
    fn hidden_overlay_draws_one_blank_frame() {
        let start = Instant::now();
        let mut overlay = overlay(Style::default());

        let frame = overlay.render(start).map(|frame| frame.pixels.iter().all(|byte| *byte == 0));
        assert_eq!(frame, Some(true));
        assert!(overlay.render(start + ms(100)).is_none());
    }

    #[test]
    fn marquee_moves_only_overflowing_titles() {
        let start = Instant::now();
        let mut overlay = overlay(Style::default());

        let short = track("a", "Polar Drift");
        show(&mut overlay, start, &playback(&short, true, start));
        let state = overlay.current.as_ref().map(|content| content.dynamic_state(&overlay.times, start + ms(5000)));
        assert_eq!(state.map(|state| state.marquee_pixels), Some(0));

        let long = track("b", "A Very Long Song Title That Will Not Fit (Extended Mix)");
        show(&mut overlay, start, &playback(&long, true, start));
        let content = overlay.current.as_ref().expect("content after update");
        assert_eq!(content.dynamic_state(&overlay.times, start + ms(2900)).marquee_pixels, 0);
        assert!(content.dynamic_state(&overlay.times, start + ms(5000)).marquee_pixels > 0);
    }

    #[test]
    fn track_change_crossfades_only_when_visible() {
        let start = Instant::now();
        let mut overlay = overlay(Style::default());
        let first = track("a", "Polar Drift");
        let second = track("b", "Low Orbit");

        show(&mut overlay, start, &playback(&first, true, start));
        show(&mut overlay, start, &playback(&second, true, start));
        assert!(overlay.previous.is_none());

        let later = start + ms(1000);
        show(&mut overlay, later, &playback(&first, true, later));
        assert!(overlay.previous.is_some());

        overlay.update(later + TRACK_CROSSFADE, Some(&playback(&first, true, later)));
        assert!(overlay.previous.is_none());
    }

    #[test]
    fn same_track_with_new_metadata_refreshes_without_crossfade() {
        let start = Instant::now();
        let mut overlay = overlay(Style::default());
        let first = track("a", "Polar Drift");
        show(&mut overlay, start, &playback(&first, true, start));

        let later = start + ms(1000);
        let refreshed = track("a", "Polar Drift");
        show(&mut overlay, later, &playback(&refreshed, true, later));

        assert!(overlay.previous.is_none());
        assert!(overlay.current.as_ref().is_some_and(|content| Arc::ptr_eq(&content.track, &refreshed)));
    }

    #[test]
    fn track_change_keeps_the_old_track_until_the_new_one_is_prepared() {
        let start = Instant::now();
        let mut overlay = overlay(Style::default());
        let first = track("a", "Polar Drift");
        let second = Arc::new(Track {
            artwork: Some(Arc::new(SampleArt::Warm.draw(64).expect("sample art has pixels"))),
            ..(*track("b", "Low Orbit")).clone()
        });
        show(&mut overlay, start, &playback(&first, true, start));

        // Scaling the art and building the layer take one update each.
        let later = start + ms(1000);
        for _ in 0..2 {
            overlay.update(later, Some(&playback(&second, true, later)));
            assert!(overlay.current.as_ref().is_some_and(|content| Arc::ptr_eq(&content.track, &first)));
        }

        overlay.update(later, Some(&playback(&second, true, later)));
        assert!(overlay.current.as_ref().is_some_and(|content| Arc::ptr_eq(&content.track, &second)));
        assert!(overlay.previous.is_some());
    }

    fn audio(level: f32) -> VisualizerFrame {
        VisualizerFrame {
            waveform: (0..256).map(|index| level * (index as f32 / 8.0).sin()).collect(),
            levels: vec![level; 48],
            loudness: level,
            history: vec![level; 120],
            history_phase: 0.0,
        }
    }

    #[test]
    fn audio_changes_redraw_and_steady_audio_does_not() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let modes = VisualizerMode::ALL.into_iter().filter(|mode| *mode != VisualizerMode::Off);
        for (mode, layout) in modes.flat_map(|mode| Layout::ALL.map(|layout| (mode, layout))) {
            let visualizer = VisualizerStyle { mode, ..VisualizerStyle::default() };
            let mut overlay = overlay(Style { layout, visualizer, ..Style::default() });
            show(&mut overlay, start, &playback(&track, true, start));

            let settled = start + ms(500);
            overlay.set_visualizer(Some(&audio(0.2)));
            assert!(overlay.render(settled).is_some());
            overlay.set_visualizer(Some(&audio(0.2)));
            assert!(overlay.render(settled).is_none(), "{mode:?} {layout:?}");

            overlay.set_visualizer(Some(&audio(0.7)));
            assert!(overlay.render(settled).is_some(), "{mode:?} {layout:?}");

            // Silence: the analysis settles on zeros, which draw once.
            overlay.set_visualizer(Some(&audio(0.0)));
            assert!(overlay.render(settled).is_some(), "{mode:?} {layout:?}");
            overlay.set_visualizer(Some(&audio(0.0)));
            assert!(overlay.render(settled).is_none(), "{mode:?} {layout:?}");
        }
    }

    #[test]
    fn removing_audio_returns_to_static_label_bars() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style::default());
        show(&mut overlay, start, &playback(&track, true, start));

        let settled = start + ms(500);
        let without_audio = overlay.render(settled).map(|frame| frame.pixels.to_vec());
        assert!(without_audio.is_some());

        // The label bars follow the audio even with the visualizer off.
        overlay.set_visualizer(Some(&audio(0.9)));
        let with_audio = overlay.render(settled).map(|frame| frame.pixels.to_vec());
        assert!(with_audio.is_some());
        assert_ne!(with_audio, without_audio);

        overlay.set_visualizer(None);
        let restored = overlay.render(settled).map(|frame| frame.pixels.to_vec());
        assert_eq!(restored, without_audio);
        assert!(overlay.render(settled).is_none());
    }

    #[test]
    fn audio_without_visible_effect_does_not_redraw() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let mut overlay = overlay(Style { layout: Layout::Strip, ..Style::default() });
        show(&mut overlay, start, &playback(&track, true, start));

        let settled = start + ms(500);
        overlay.set_visualizer(Some(&audio(0.2)));
        assert!(overlay.render(settled).is_some());
        overlay.set_visualizer(Some(&audio(0.9)));
        assert!(overlay.render(settled).is_none());
    }

    #[test]
    fn scrolling_loudness_redraws_per_device_pixel_of_phase() {
        let start = Instant::now();
        let track = track("a", "Polar Drift");
        let visualizer = VisualizerStyle { mode: VisualizerMode::ScrollingLoudness, ..VisualizerStyle::default() };
        let mut overlay = overlay(Style { layout: Layout::Strip, visualizer, ..Style::default() });
        show(&mut overlay, start, &playback(&track, true, start));
        let settled = start + ms(500);
        let at_phase = |phase: f32, level: f32| VisualizerFrame { history_phase: phase, ..audio(level) };

        // The Strip at scale 2 has at most 12 device pixels per step.
        overlay.set_visualizer(Some(&at_phase(0.0, 0.5)));
        assert!(overlay.render(settled).is_some());
        overlay.set_visualizer(Some(&at_phase(0.05, 0.5)));
        assert!(overlay.render(settled).is_none());
        overlay.set_visualizer(Some(&at_phase(0.5, 0.5)));
        assert!(overlay.render(settled).is_some());

        // Silent history holds still.
        overlay.set_visualizer(Some(&at_phase(0.1, 0.0)));
        assert!(overlay.render(settled).is_some());
        overlay.set_visualizer(Some(&at_phase(0.7, 0.0)));
        assert!(overlay.render(settled).is_none());
    }
}

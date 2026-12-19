//! Renders the source through a headless libobs, with playback from a
//! fixture feed instead of Spotify.

use std::ffi::CStr;
use std::ffi::CString;
use std::ffi::c_char;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use now_playing_card::Artwork;
use now_playing_card::Playback;
use now_playing_card::Track;
use now_playing_card::TrackId;
use obs_spotify_now_playing::Account;
use obs_spotify_now_playing::Feed;
use obs_spotify_now_playing::FeedProvider;
use obs_spotify_now_playing::FeedState;
use obs_spotify_now_playing::FeedStatus;

/// Longer than the overlay's 400 ms fades, with room for a slow tick.
const SETTLE: Duration = Duration::from_millis(900);

static FIXTURE: Mutex<Option<Playback>> = Mutex::new(None);

struct FixtureFeed;

impl Feed for FixtureFeed {
    fn state(&self) -> FeedState {
        let playback = FIXTURE.lock().unwrap().clone();

        FeedState { playback, status: FeedStatus::Connected }
    }

    fn account(&self) -> Option<&dyn Account> {
        None
    }
}

impl FeedProvider for FixtureFeed {
    fn acquire() -> Arc<dyn Feed> {
        Arc::new(FixtureFeed)
    }
}

/// An RGBA8 image read back from a render target, rows top to bottom.
struct Image {
    width: u32,
    pixels: Vec<[u8; 4]>,
}

impl Image {
    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        self.pixels[(y * self.width + x) as usize]
    }
}

/// A source created through libobs, released when dropped.
struct Source(NonNull<obs_sys::obs_source_t>);

impl Source {
    fn create(settings: &[(&CStr, Setting)]) -> Self {
        // SAFETY: the data is released below; keys and values are
        // NUL-terminated and copied by libobs.
        unsafe {
            let data = obs_sys::obs_data_create();
            for (key, value) in settings {
                match value {
                    Setting::Text(text) => obs_sys::obs_data_set_string(data, key.as_ptr(), text.as_ptr()),
                    Setting::Integer(number) => obs_sys::obs_data_set_int(data, key.as_ptr(), *number),
                    Setting::Flag(flag) => obs_sys::obs_data_set_bool(data, key.as_ptr(), *flag),
                }
            }
            let source = obs_sys::obs_source_create(
                c"spotify_now_playing".as_ptr(),
                c"runtime-test".as_ptr(),
                data,
                std::ptr::null_mut(),
            );
            obs_sys::obs_data_release(data);

            Self(NonNull::new(source).expect("libobs creates the source"))
        }
    }

    fn size(&self) -> (u32, u32) {
        // SAFETY: the source is live.
        unsafe { (obs_sys::obs_source_get_width(self.0.as_ptr()), obs_sys::obs_source_get_height(self.0.as_ptr())) }
    }

    /// Draws the source at its own size into a cleared render target.
    fn render(&self) -> Image {
        let (width, height) = self.size();

        // SAFETY: the graphics context is held for every call, and each
        // object is destroyed before it is left.
        unsafe {
            obs_sys::obs_enter_graphics();
            let texrender = obs_sys::gs_texrender_create(
                obs_sys::gs_color_format::GS_RGBA,
                obs_sys::gs_zstencil_format::GS_ZS_NONE,
            );
            assert!(obs_sys::gs_texrender_begin(texrender, width, height));
            let clear: obs_sys::vec4 = std::mem::zeroed();
            obs_sys::gs_clear(obs_sys::GS_CLEAR_COLOR, &clear, 0.0, 0);
            obs_sys::gs_ortho(0.0, width as f32, 0.0, height as f32, -100.0, 100.0);
            obs_sys::obs_source_video_render(self.0.as_ptr());
            obs_sys::gs_texrender_end(texrender);

            let stage = obs_sys::gs_stagesurface_create(width, height, obs_sys::gs_color_format::GS_RGBA);
            obs_sys::gs_stage_texture(stage, obs_sys::gs_texrender_get_texture(texrender));
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut line_size = 0u32;
            assert!(obs_sys::gs_stagesurface_map(stage, &mut data, &mut line_size));
            let mut pixels = Vec::with_capacity((width * height) as usize);
            for y in 0..height {
                let row = data.add((y * line_size) as usize);
                for x in 0..width {
                    let pixel = row.add((x * 4) as usize);
                    pixels.push([*pixel, *pixel.add(1), *pixel.add(2), *pixel.add(3)]);
                }
            }
            obs_sys::gs_stagesurface_unmap(stage);
            obs_sys::gs_stagesurface_destroy(stage);
            obs_sys::gs_texrender_destroy(texrender);
            obs_sys::obs_leave_graphics();

            Image { width, pixels }
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: created by `create`.
        unsafe { obs_sys::obs_source_release(self.0.as_ptr()) };
    }
}

enum Setting {
    Text(&'static CStr),
    Integer(i64),
    Flag(bool),
}

/// Starts libobs with the OpenGL renderer once per process and registers
/// the source with the fixture feed.
fn start_libobs() {
    static STARTED: LazyLock<()> = LazyLock::new(|| {
        let app_path = std::env::var_os("OBS_APP_PATH").expect("OBS_APP_PATH names OBS.app");
        let module = PathBuf::from(app_path).join("Contents/Frameworks/libobs-opengl.dylib");
        let module = CString::new(module.to_string_lossy().into_owned()).unwrap();

        // SAFETY: called once per process, before any other libobs call.
        unsafe {
            assert!(obs_sys::obs_startup(c"en-US".as_ptr(), std::ptr::null(), std::ptr::null_mut()));
            let mut video = obs_sys::obs_video_info {
                graphics_module: module.as_ptr(),
                fps_num: 60,
                fps_den: 1,
                base_width: 64,
                base_height: 64,
                output_width: 64,
                output_height: 64,
                output_format: obs_sys::video_format::VIDEO_FORMAT_RGBA,
                adapter: 0,
                gpu_conversion: true,
                colorspace: obs_sys::video_colorspace::VIDEO_CS_SRGB,
                range: obs_sys::video_range_type::VIDEO_RANGE_FULL,
                scale_type: obs_sys::obs_scale_type::OBS_SCALE_BILINEAR,
            };
            assert_eq!(obs_sys::obs_reset_video(&mut video), obs_sys::OBS_VIDEO_SUCCESS as i32);
            let audio = obs_sys::obs_audio_info {
                samples_per_sec: TONE_SAMPLE_RATE,
                speakers: obs_sys::speaker_layout::SPEAKERS_STEREO,
            };
            assert!(obs_sys::obs_reset_audio(&audio));

            let info = obs_spotify_now_playing::source_info::<FixtureFeed>();
            obs_sys::obs_register_source_s(&info, size_of_val(&info));
            let tone = tone_source_info();
            obs_sys::obs_register_source_s(&tone, size_of_val(&tone));
        }
    });

    LazyLock::force(&STARTED);
}

const TONE_SAMPLE_RATE: u32 = 48_000;

/// An audio source that plays a 1 kHz sine, for the visualizer tests.
struct Tone {
    stopped: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The source pointer, sent to the thread that outputs the audio.
struct SourcePointer(*mut obs_sys::obs_source_t);

// libobs accepts audio for a source from any thread.
unsafe impl Send for SourcePointer {}

fn tone_source_info() -> obs_sys::obs_source_info {
    obs_sys::obs_source_info {
        id: c"runtime_test_tone".as_ptr(),
        type_: obs_sys::obs_source_type::OBS_SOURCE_TYPE_INPUT,
        output_flags: obs_sys::OBS_SOURCE_AUDIO,
        get_name: Some(tone_name),
        create: Some(tone_create),
        destroy: Some(tone_destroy),
        ..Default::default()
    }
}

unsafe extern "C" fn tone_name(_type_data: *mut c_void) -> *const c_char {
    c"Runtime test tone".as_ptr()
}

unsafe extern "C" fn tone_create(
    _settings: *mut obs_sys::obs_data_t,
    source: *mut obs_sys::obs_source_t,
) -> *mut c_void {
    const FRAMES: u32 = 480;
    const FREQUENCY: f32 = 1000.0;

    let stopped = Arc::new(AtomicBool::new(false));
    let thread_stopped = Arc::clone(&stopped);
    let source = SourcePointer(source);
    let thread = std::thread::spawn(move || {
        let source = source;
        let mut phase = 0.0f32;
        let step = std::f32::consts::TAU * FREQUENCY / TONE_SAMPLE_RATE as f32;
        let mut samples = vec![0.0f32; FRAMES as usize];
        while !thread_stopped.load(Ordering::Acquire) {
            for sample in &mut samples {
                *sample = 0.5 * phase.sin();
                phase = (phase + step) % std::f32::consts::TAU;
            }
            let mut data = [std::ptr::null(); 8];
            data[0] = samples.as_ptr().cast();
            data[1] = samples.as_ptr().cast();
            let audio = obs_sys::obs_source_audio {
                data,
                frames: FRAMES,
                speakers: obs_sys::speaker_layout::SPEAKERS_STEREO,
                format: obs_sys::audio_format::AUDIO_FORMAT_FLOAT_PLANAR,
                samples_per_sec: TONE_SAMPLE_RATE,
                // SAFETY: libobs is running.
                timestamp: unsafe { obs_sys::obs_get_video_frame_time() },
            };
            // SAFETY: the source lives until `tone_destroy` joins this thread.
            unsafe { obs_sys::obs_source_output_audio(source.0, &audio) };
            std::thread::sleep(Duration::from_millis(10));
        }
    });

    Box::into_raw(Box::new(Tone { stopped, thread: Some(thread) })).cast()
}

unsafe extern "C" fn tone_destroy(data: *mut c_void) {
    // SAFETY: made by `tone_create`.
    let mut tone = unsafe { Box::from_raw(data.cast::<Tone>()) };
    tone.stopped.store(true, Ordering::Release);
    if let Some(thread) = tone.thread.take() {
        thread.join().unwrap();
    }
}

/// A playing track whose album art is one solid color.
fn playing_track(art: [u8; 3]) -> Playback {
    let pixels = [art[0], art[1], art[2], 0xff].repeat(64 * 64);
    let artwork = Artwork::from_rgba(64, 64, pixels).expect("a 64 x 64 RGBA buffer is valid artwork");
    let track = Track {
        id: TrackId("runtime-test".to_owned()),
        title: "Polar Drift".to_owned(),
        artists: vec!["Kaito Mirai".to_owned()],
        album: Some("Low Orbit".to_owned()),
        release_year: Some(2024),
        duration: Duration::from_secs(231),
        artwork: Some(Arc::new(artwork)),
    };

    Playback {
        track: Arc::new(track),
        playing: true,
        progress: Some(Duration::from_secs(102)),
        observed_at: Instant::now(),
    }
}

fn set_playback(playback: Option<Playback>) {
    *FIXTURE.lock().unwrap() = playback;
}

fn assert_close(actual: [u8; 4], expected: [u8; 4], tolerance: u8) {
    let close = actual.iter().zip(expected).all(|(actual, expected)| actual.abs_diff(expected) <= tolerance);

    assert!(close, "pixel {actual:?} is not within {tolerance} of {expected:?}");
}

/// The card fades in when playback starts, shows the album art at its own
/// size, and fades out when playback pauses.
#[test]
fn card_fades_with_playback() {
    start_libobs();
    set_playback(None);
    let source = Source::create(&[
        (c"layout", Setting::Text(c"card")),
        (c"sharpness", Setting::Integer(1)),
        (c"hide_when_paused", Setting::Flag(true)),
    ]);

    assert_eq!(source.size(), (640, 176));
    std::thread::sleep(SETTLE);
    let hidden = source.render();
    assert!(hidden.pixels.iter().all(|pixel| pixel[3] == 0), "nothing is drawn before playback starts");

    set_playback(Some(playing_track([200, 30, 40])));
    std::thread::sleep(SETTLE);
    let shown = source.render();
    // The center of the 144 px art, 16 px from the top left.
    assert_close(shown.pixel(88, 88), [200, 30, 40, 255], 6);
    // Outside the rounded corner.
    assert_eq!(shown.pixel(0, 0)[3], 0);
    // The card body right of the text.
    assert!(shown.pixel(600, 40)[3] > 128);

    let mut paused = playing_track([200, 30, 40]);
    paused.playing = false;
    set_playback(Some(paused));
    std::thread::sleep(SETTLE);
    let faded = source.render();
    assert!(faded.pixels.iter().all(|pixel| pixel[3] == 0), "the card fades out while paused");
}

/// Each layout reports its own size; the user scales the source in OBS.
#[test]
fn layouts_report_their_sizes() {
    start_libobs();

    for (layout, size) in [(c"card", (640, 176)), (c"tile", (300, 420)), (c"strip", (760, 64))] {
        let source = Source::create(&[(c"layout", Setting::Text(layout)), (c"sharpness", Setting::Integer(3))]);

        assert_eq!(source.size(), size, "{layout:?}");
    }
}

/// The visualizer draws the audio of the OBS source the settings name.
#[test]
fn visualizer_follows_an_audio_source() {
    start_libobs();
    set_playback(Some(playing_track([40, 60, 200])));

    // SAFETY: libobs is running; the tone is released at the end, after the
    // output channel lets go of it.
    let tone = unsafe {
        let tone = obs_sys::obs_source_create(
            c"runtime_test_tone".as_ptr(),
            c"Runtime Tone".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        assert!(!tone.is_null());
        // OBS mixes, and so captures, the audio of the output channels.
        obs_sys::obs_set_output_source(1, tone);
        tone
    };

    let quiet = Source::create(&[
        (c"layout", Setting::Text(c"strip")),
        (c"sharpness", Setting::Integer(1)),
        (c"visualizer", Setting::Text(c"spectrum-bars")),
    ]);
    let listening = Source::create(&[
        (c"layout", Setting::Text(c"strip")),
        (c"sharpness", Setting::Integer(1)),
        (c"visualizer", Setting::Text(c"spectrum-bars")),
        (c"visualizer_colors", Setting::Text(c"white")),
        (c"audio_source", Setting::Text(c"Runtime Tone")),
    ]);
    std::thread::sleep(SETTLE * 2);
    let without_audio = quiet.render();
    let with_audio = listening.render();

    // The visualizer area of the Strip, between the art and the time.
    let mut changed = 0;
    for y in 8..56 {
        for x in 120..600 {
            let (before, after) = (without_audio.pixel(x, y), with_audio.pixel(x, y));
            if before.iter().zip(after).any(|(before, after)| before.abs_diff(after) > 24) {
                changed += 1;
            }
        }
    }
    assert!(changed > 200, "the tone changed only {changed} pixels of the visualizer area");

    drop(listening);
    drop(quiet);
    // SAFETY: created above.
    unsafe {
        obs_sys::obs_set_output_source(1, std::ptr::null_mut());
        obs_sys::obs_source_release(tone);
    }
}

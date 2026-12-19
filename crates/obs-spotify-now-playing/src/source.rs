use std::ffi::CStr;
use std::ffi::c_char;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Instant;

use now_playing_card::Fonts;
use now_playing_card::Overlay;
use obs_sys::obs_data_t;
use obs_sys::obs_properties_t;
use obs_sys::obs_property_t;
use obs_sys::obs_source_info;
use obs_sys::obs_source_t;

use crate::audio::AudioInput;
use crate::feed::Feed;
use crate::feed::FeedProvider;
use crate::feed::FeedStatus;
use crate::module;
use crate::settings;
use crate::settings::AccountButtons;
use crate::texture::FrameTexture;

/// The source type that shows the playback `P` supplies.
pub fn source_info<P>() -> obs_source_info
where
    P: FeedProvider,
{
    obs_source_info {
        id: c"spotify_now_playing".as_ptr(),
        type_: obs_sys::obs_source_type::OBS_SOURCE_TYPE_INPUT,
        output_flags: obs_sys::OBS_SOURCE_VIDEO | obs_sys::OBS_SOURCE_CUSTOM_DRAW,
        icon_type: obs_sys::obs_icon_type::OBS_ICON_TYPE_MEDIA,
        get_name: Some(get_name),
        create: Some(create::<P>),
        destroy: Some(destroy),
        get_width: Some(get_width),
        get_height: Some(get_height),
        get_defaults: Some(get_defaults),
        get_properties: Some(get_properties),
        update: Some(update),
        video_tick: Some(video_tick),
        video_render: Some(video_render),
        ..Default::default()
    }
}

struct NowPlayingSource {
    source: NonNull<obs_source_t>,
    feed: Arc<dyn Feed>,
    fonts: Fonts,
    state: Mutex<SourceState>,
}

// libobs owns the source and outlives this data; its functions are
// thread-safe.
unsafe impl Send for NowPlayingSource {}
unsafe impl Sync for NowPlayingSource {}

struct SourceState {
    overlay: Overlay,
    /// Shown in the properties.
    status: FeedStatus,
    /// A problem with the last button press, shown in the properties until
    /// the status changes.
    notice: Option<&'static CStr>,
    texture: Option<FrameTexture>,
    /// When the frame being drawn was ticked.
    frame_time: Instant,
    /// The audio the visualizer follows, when an audio source is chosen.
    audio: Option<AudioInput>,
}

impl NowPlayingSource {
    fn state(&self) -> MutexGuard<'_, SourceState> {
        // The callbacks cannot unwind into libobs, so the lock is only
        // poisoned by a panic that already aborted the process.
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// # Safety
/// `data` is the pointer `create` returned, and the source is not destroyed.
unsafe fn source<'a>(data: *mut c_void) -> &'a NowPlayingSource {
    // SAFETY: forwarded.
    unsafe { &*data.cast::<NowPlayingSource>() }
}

unsafe extern "C" fn get_name(_type_data: *mut c_void) -> *const c_char {
    c"Spotify Now Playing".as_ptr()
}

unsafe extern "C" fn create<P>(settings: *mut obs_data_t, source: *mut obs_source_t) -> *mut c_void
where
    P: FeedProvider,
{
    let Some(source) = NonNull::new(source) else {
        return std::ptr::null_mut();
    };
    let fonts = Fonts::shared();
    // SAFETY: libobs passes the live settings of the new source.
    let (style, audio) = unsafe { (settings::style(settings), audio_input(settings, None)) };
    let feed = P::acquire();
    let status = feed.state().status;

    let source = NowPlayingSource {
        source,
        feed,
        state: Mutex::new(SourceState {
            overlay: Overlay::new(fonts.clone(), style),
            status,
            notice: None,
            texture: None,
            frame_time: Instant::now(),
            audio,
        }),
        fonts,
    };

    Box::into_raw(Box::new(source)).cast()
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    // SAFETY: `data` came from `Box::into_raw` in `create`. Dropping the
    // texture enters the graphics context itself.
    drop(unsafe { Box::from_raw(data.cast::<NowPlayingSource>()) });
}

unsafe extern "C" fn get_width(data: *mut c_void) -> u32 {
    // SAFETY: libobs calls this with the source's data.
    unsafe { source(data) }.state().overlay.logical_size().width
}

unsafe extern "C" fn get_height(data: *mut c_void) -> u32 {
    // SAFETY: libobs calls this with the source's data.
    unsafe { source(data) }.state().overlay.logical_size().height
}

unsafe extern "C" fn get_defaults(settings: *mut obs_data_t) {
    // SAFETY: libobs passes live settings.
    unsafe { settings::set_defaults(settings) };
}

unsafe extern "C" fn get_properties(data: *mut c_void) -> *mut obs_properties_t {
    // libobs asks for the properties of the source type, without a source,
    // through `obs_get_source_properties`.
    if data.is_null() {
        return settings::properties(&FeedStatus::Starting, None, &Fonts::shared(), None);
    }

    // SAFETY: libobs calls this with the source's data.
    let source = unsafe { source(data) };
    let (status, notice) = {
        let state = source.state();
        (state.status.clone(), state.notice)
    };
    let account = source.feed.account().map(|_| AccountButtons {
        data,
        sign_in: Some(sign_in_clicked),
        sign_out: Some(sign_out_clicked),
    });

    settings::properties(&status, notice, &source.fonts, account)
}

unsafe extern "C" fn sign_in_clicked(
    _properties: *mut obs_properties_t,
    _property: *mut obs_property_t,
    data: *mut c_void,
) -> bool {
    // SAFETY: registered in `get_properties` with the source's data.
    let source = unsafe { source(data) };
    let Some(account) = source.feed.account() else {
        return false;
    };

    // SAFETY: the source is live; `obs_source_get_settings` returns a new
    // reference, released below.
    let client_id = unsafe {
        let settings = obs_sys::obs_source_get_settings(source.source.as_ptr());
        let client_id = settings::client_id(settings);
        obs_sys::obs_data_release(settings);
        client_id
    };
    let notice = match client_id {
        Some(client_id) => {
            account.sign_in(client_id);
            None
        }
        None => Some(c"Enter the client ID of your Spotify app first. It is a string of letters and digits."),
    };
    source.state().notice = notice;

    // Shows the new status.
    true
}

unsafe extern "C" fn sign_out_clicked(
    _properties: *mut obs_properties_t,
    _property: *mut obs_property_t,
    data: *mut c_void,
) -> bool {
    // SAFETY: registered in `get_properties` with the source's data.
    let source = unsafe { source(data) };
    if let Some(account) = source.feed.account() {
        account.sign_out();
    }

    true
}

unsafe extern "C" fn update(data: *mut c_void, settings: *mut obs_data_t) {
    // SAFETY: libobs calls this with the source's data and live settings.
    let (source, style) = unsafe { (source(data), settings::style(settings)) };

    let mut state = source.state();
    state.overlay.set_style(style);
    // SAFETY: `settings` is live.
    state.audio = unsafe { audio_input(settings, state.audio.take()) };
}

/// The audio input the settings choose, keeping `current` when it already
/// listens to that source.
///
/// # Safety
/// `settings` is a live obs_data.
unsafe fn audio_input(settings: *mut obs_data_t, current: Option<AudioInput>) -> Option<AudioInput> {
    // SAFETY: forwarded.
    let name = unsafe { settings::audio_source(settings) }?;
    if let Some(current) = current
        && current.name() == name
    {
        return Some(current);
    }

    let input = AudioInput::new(name);
    if input.is_none() {
        module::log_warning("OBS reports no audio format; the visualizer has no audio");
    }

    input
}

unsafe extern "C" fn video_tick(data: *mut c_void, _seconds: f32) {
    // SAFETY: libobs calls this with the source's data.
    let source = unsafe { source(data) };
    let feed = source.feed.state();
    let now = Instant::now();

    let status_changed = {
        let mut state = source.state();
        state.overlay.update(now, feed.playback.as_ref());
        let SourceState { overlay, audio, .. } = &mut *state;
        overlay.set_visualizer(audio.as_mut().map(|audio| audio.frame(now)));
        state.frame_time = now;
        let changed = state.status != feed.status;
        if changed {
            state.notice = None;
        }
        state.status = feed.status;
        changed
    };

    // Refreshes an open properties window, which shows the status.
    if status_changed {
        // SAFETY: the source is live.
        unsafe { obs_sys::obs_source_update_properties(source.source.as_ptr()) };
    }
}

unsafe extern "C" fn video_render(data: *mut c_void, _effect: *mut obs_sys::gs_effect_t) {
    // SAFETY: libobs calls this with the source's data, on the graphics
    // thread with the graphics context held.
    let source = unsafe { source(data) };
    let mut state = source.state();
    let SourceState { overlay, texture, frame_time, .. } = &mut *state;

    if !overlay.is_visible(*frame_time) {
        return;
    }

    // SAFETY: the graphics context is held.
    let uploaded = overlay.render(*frame_time).map(|frame| unsafe { FrameTexture::upload(texture.take(), &frame) });
    if let Some(uploaded) = uploaded {
        if uploaded.is_none() {
            overlay.invalidate();
        }
        *texture = uploaded;
    }
    let Some(texture) = texture else {
        return;
    };

    let size = overlay.logical_size();
    // SAFETY: the graphics context is held; the default effect and its
    // `image` parameter always exist.
    unsafe {
        let effect = obs_sys::obs_get_base_effect(obs_sys::obs_base_effect::OBS_EFFECT_DEFAULT);
        let image = obs_sys::gs_effect_get_param_by_name(effect, c"image".as_ptr());
        obs_sys::gs_effect_set_texture(image, texture.as_ptr());

        // The overlay's pixels are premultiplied.
        obs_sys::gs_blend_state_push();
        obs_sys::gs_blend_function(obs_sys::gs_blend_type::GS_BLEND_ONE, obs_sys::gs_blend_type::GS_BLEND_INVSRCALPHA);
        while obs_sys::gs_effect_loop(effect, c"Draw".as_ptr()) {
            obs_sys::gs_draw_sprite(texture.as_ptr(), 0, size.width, size.height);
        }
        obs_sys::gs_blend_state_pop();
    }
}

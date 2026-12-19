//! The source's OBS settings, its properties view, and their mapping to a
//! card `Style`.

use std::ffi::CStr;
use std::ffi::CString;
use std::ffi::c_void;

use now_playing_card::AccentColor;
use now_playing_card::Fonts;
use now_playing_card::Layout;
use now_playing_card::Opacity;
use now_playing_card::RenderScale;
use now_playing_card::Rgb;
use now_playing_card::Style;
use now_playing_card::VisualizerColors;
use now_playing_card::VisualizerMode;
use now_playing_card::VisualizerStyle;
use obs_sys::obs_data_t;
use obs_sys::obs_properties_t;
use obs_sys::obs_property_t;
use spotify_api::ClientId;

use crate::audio;
use crate::feed::FeedStatus;
use crate::module;

const LAYOUT_KEY: &CStr = c"layout";
const SHOW_ALBUM_KEY: &CStr = c"show_album";
const SHOW_PROGRESS_KEY: &CStr = c"show_progress";
const HIDE_WHEN_PAUSED_KEY: &CStr = c"hide_when_paused";
const ACCENT_MODE_KEY: &CStr = c"accent_mode";
const ACCENT_COLOR_KEY: &CStr = c"accent_color";
const BACKGROUND_OPACITY_KEY: &CStr = c"background_opacity";
const FONT_FAMILY_KEY: &CStr = c"font_family";
const SHARPNESS_KEY: &CStr = c"sharpness";
const STATUS_KEY: &CStr = c"status";
const NOTICE_KEY: &CStr = c"notice";
const CLIENT_ID_KEY: &CStr = c"client_id";
const SIGN_IN_KEY: &CStr = c"sign_in";
const SIGN_OUT_KEY: &CStr = c"sign_out";
const AUDIO_SOURCE_KEY: &CStr = c"audio_source";
const VISUALIZER_KEY: &CStr = c"visualizer";
const VISUALIZER_COLORS_KEY: &CStr = c"visualizer_colors";

const ACCENT_FROM_ARTWORK: &CStr = c"artwork";
const ACCENT_FIXED: &CStr = c"fixed";

/// The accent of the mockup, for a fixed accent color.
const DEFAULT_FIXED_ACCENT: Rgb = Rgb { r: 0xff, g: 0x9a, b: 0x6b };

/// The Spotify client ID entered in the settings, if it is well formed.
///
/// # Safety
/// `settings` is a live obs_data.
pub(crate) unsafe fn client_id(settings: *mut obs_data_t) -> Option<ClientId> {
    // SAFETY: forwarded.
    ClientId::parse(&unsafe { data_string(settings, CLIENT_ID_KEY) })
}

/// The name of the OBS source whose audio drives the visualizer, if one is
/// chosen.
///
/// # Safety
/// `settings` is a live obs_data.
pub(crate) unsafe fn audio_source(settings: *mut obs_data_t) -> Option<String> {
    // SAFETY: forwarded.
    let name = unsafe { data_string(settings, AUDIO_SOURCE_KEY) };

    (!name.is_empty()).then_some(name)
}

/// # Safety
/// `settings` is a live obs_data.
pub(crate) unsafe fn set_defaults(settings: *mut obs_data_t) {
    let style = Style::default();
    let layout = c_string(style.layout.id());

    // SAFETY: `settings` is live; the keys and values are NUL-terminated and
    // libobs copies them.
    unsafe {
        obs_sys::obs_data_set_default_string(settings, LAYOUT_KEY.as_ptr(), layout.as_ptr());
        obs_sys::obs_data_set_default_bool(settings, SHOW_ALBUM_KEY.as_ptr(), style.show_album);
        obs_sys::obs_data_set_default_bool(settings, SHOW_PROGRESS_KEY.as_ptr(), style.show_progress);
        obs_sys::obs_data_set_default_bool(settings, HIDE_WHEN_PAUSED_KEY.as_ptr(), style.hide_when_paused);
        obs_sys::obs_data_set_default_string(settings, ACCENT_MODE_KEY.as_ptr(), ACCENT_FROM_ARTWORK.as_ptr());
        obs_sys::obs_data_set_default_int(settings, ACCENT_COLOR_KEY.as_ptr(), obs_color(DEFAULT_FIXED_ACCENT));
        obs_sys::obs_data_set_default_int(
            settings,
            BACKGROUND_OPACITY_KEY.as_ptr(),
            (style.background_opacity.get() * 100.0).round() as i64,
        );
        obs_sys::obs_data_set_default_string(settings, FONT_FAMILY_KEY.as_ptr(), c"".as_ptr());
        obs_sys::obs_data_set_default_int(settings, SHARPNESS_KEY.as_ptr(), i64::from(style.scale.get()));
        obs_sys::obs_data_set_default_string(settings, AUDIO_SOURCE_KEY.as_ptr(), c"".as_ptr());
        let mode = c_string(style.visualizer.mode.id());
        obs_sys::obs_data_set_default_string(settings, VISUALIZER_KEY.as_ptr(), mode.as_ptr());
        let colors = c_string(style.visualizer.colors.id());
        obs_sys::obs_data_set_default_string(settings, VISUALIZER_COLORS_KEY.as_ptr(), colors.as_ptr());
    }
}

/// The style the settings describe.
///
/// # Safety
/// `settings` is a live obs_data.
pub(crate) unsafe fn style(settings: *mut obs_data_t) -> Style {
    let defaults = Style::default();

    // SAFETY: `settings` is live and the keys are NUL-terminated.
    unsafe {
        let layout_id = data_string(settings, LAYOUT_KEY);
        let layout = match Layout::from_id(&layout_id) {
            Some(layout) => layout,
            None => {
                // Settings saved by a newer version of the plugin.
                module::log_warning(&format!("unknown layout \"{layout_id}\"; using {}", defaults.layout.label()));
                defaults.layout
            }
        };

        let accent = if data_string(settings, ACCENT_MODE_KEY).as_bytes() == ACCENT_FIXED.to_bytes() {
            AccentColor::Fixed(rgb_from_obs_color(obs_sys::obs_data_get_int(settings, ACCENT_COLOR_KEY.as_ptr())))
        } else {
            AccentColor::FromArtwork
        };

        // The slider limits the value to 0..=100; clamping covers hand-edited
        // scene files.
        let percent = obs_sys::obs_data_get_int(settings, BACKGROUND_OPACITY_KEY.as_ptr()).clamp(0, 100);
        let background_opacity = Opacity::new(percent as f32 / 100.0).expect("0..=100 percent is a valid opacity");

        let font_family = data_string(settings, FONT_FAMILY_KEY);
        let font_family = (!font_family.trim().is_empty()).then(|| font_family.trim().to_owned());

        let sharpness = obs_sys::obs_data_get_int(settings, SHARPNESS_KEY.as_ptr());
        let scale = u8::try_from(sharpness).ok().and_then(RenderScale::new).unwrap_or_else(|| {
            module::log_warning(&format!("unsupported sharpness {sharpness}; using {}x", defaults.scale.get()));
            defaults.scale
        });

        let mode_id = data_string(settings, VISUALIZER_KEY);
        let mode = VisualizerMode::from_id(&mode_id).unwrap_or_else(|| {
            // Settings saved by a newer version of the plugin.
            module::log_warning(&format!("unknown visualizer \"{mode_id}\"; turning it off"));
            defaults.visualizer.mode
        });
        let colors_id = data_string(settings, VISUALIZER_COLORS_KEY);
        let colors = VisualizerColors::from_id(&colors_id).unwrap_or_else(|| {
            module::log_warning(&format!(
                "unknown visualizer colors \"{colors_id}\"; using {}",
                defaults.visualizer.colors.label()
            ));
            defaults.visualizer.colors
        });

        Style {
            layout,
            show_album: obs_sys::obs_data_get_bool(settings, SHOW_ALBUM_KEY.as_ptr()),
            show_progress: obs_sys::obs_data_get_bool(settings, SHOW_PROGRESS_KEY.as_ptr()),
            hide_when_paused: obs_sys::obs_data_get_bool(settings, HIDE_WHEN_PAUSED_KEY.as_ptr()),
            accent,
            background_opacity,
            font_family,
            scale,
            visualizer: VisualizerStyle { mode, colors },
        }
    }
}

/// The Sign in and Sign out buttons, and the source data their callbacks
/// receive.
pub(crate) struct AccountButtons {
    pub(crate) data: *mut c_void,
    pub(crate) sign_in: obs_sys::obs_property_clicked_t,
    pub(crate) sign_out: obs_sys::obs_property_clicked_t,
}

/// Builds the properties view. `notice` is a problem with the last button
/// press.
pub(crate) fn properties(
    status: &FeedStatus,
    notice: Option<&CStr>,
    fonts: &Fonts,
    account: Option<AccountButtons>,
) -> *mut obs_properties_t {
    // SAFETY: every pointer passed below is either a property object libobs
    // just returned or a NUL-terminated string that libobs copies.
    unsafe {
        let properties = obs_sys::obs_properties_create();

        let description = c_string(&status.description());
        let status_property = obs_sys::obs_properties_add_text(
            properties,
            STATUS_KEY.as_ptr(),
            description.as_ptr(),
            obs_sys::obs_text_type::OBS_TEXT_INFO,
        );
        let info_type = match status {
            FeedStatus::Starting | FeedStatus::Connected | FeedStatus::SigningIn => {
                obs_sys::obs_text_info_type::OBS_TEXT_INFO_NORMAL
            }
            FeedStatus::SignInRequired => obs_sys::obs_text_info_type::OBS_TEXT_INFO_WARNING,
            FeedStatus::Failed { .. } => obs_sys::obs_text_info_type::OBS_TEXT_INFO_ERROR,
        };
        obs_sys::obs_property_text_set_info_type(status_property, info_type);

        if let Some(notice) = notice {
            let notice = obs_sys::obs_properties_add_text(
                properties,
                NOTICE_KEY.as_ptr(),
                notice.as_ptr(),
                obs_sys::obs_text_type::OBS_TEXT_INFO,
            );
            obs_sys::obs_property_text_set_info_type(notice, obs_sys::obs_text_info_type::OBS_TEXT_INFO_WARNING);
        }

        if let Some(account) = account {
            let client_id = obs_sys::obs_properties_add_text(
                properties,
                CLIENT_ID_KEY.as_ptr(),
                c"Spotify client ID".as_ptr(),
                obs_sys::obs_text_type::OBS_TEXT_DEFAULT,
            );
            obs_sys::obs_property_set_long_description(
                client_id,
                c"The client ID of an app in the Spotify developer dashboard whose redirect URIs include http://127.0.0.1:8888/callback.".as_ptr(),
            );
            obs_sys::obs_properties_add_button2(
                properties,
                SIGN_IN_KEY.as_ptr(),
                c"Sign in".as_ptr(),
                account.sign_in,
                account.data,
            );
            obs_sys::obs_properties_add_button2(
                properties,
                SIGN_OUT_KEY.as_ptr(),
                c"Sign out".as_ptr(),
                account.sign_out,
                account.data,
            );
        }

        let layouts = obs_sys::obs_properties_add_list(
            properties,
            LAYOUT_KEY.as_ptr(),
            c"Layout".as_ptr(),
            obs_sys::obs_combo_type::OBS_COMBO_TYPE_LIST,
            obs_sys::obs_combo_format::OBS_COMBO_FORMAT_STRING,
        );
        for layout in Layout::ALL {
            let label = c_string(layout.label());
            let id = c_string(layout.id());
            obs_sys::obs_property_list_add_string(layouts, label.as_ptr(), id.as_ptr());
        }

        obs_sys::obs_properties_add_bool(properties, SHOW_ALBUM_KEY.as_ptr(), c"Show album".as_ptr());
        obs_sys::obs_properties_add_bool(properties, SHOW_PROGRESS_KEY.as_ptr(), c"Show progress".as_ptr());
        let hide = obs_sys::obs_properties_add_bool(
            properties,
            HIDE_WHEN_PAUSED_KEY.as_ptr(),
            c"Fade out while paused".as_ptr(),
        );
        obs_sys::obs_property_set_long_description(
            hide,
            c"Fades the overlay out when playback pauses and back in when it resumes. When off, a paused track stays on screen, dimmed.".as_ptr(),
        );

        let audio_sources = obs_sys::obs_properties_add_list(
            properties,
            AUDIO_SOURCE_KEY.as_ptr(),
            c"Audio source".as_ptr(),
            obs_sys::obs_combo_type::OBS_COMBO_TYPE_LIST,
            obs_sys::obs_combo_format::OBS_COMBO_FORMAT_STRING,
        );
        obs_sys::obs_property_set_long_description(
            audio_sources,
            c"The audio the visualizer and the bars next to NOW PLAYING follow, such as Desktop Audio or an application capture of Spotify.".as_ptr(),
        );
        obs_sys::obs_property_list_add_string(audio_sources, c"None".as_ptr(), c"".as_ptr());
        for name in audio::audio_source_names() {
            let name = c_string(&name);
            obs_sys::obs_property_list_add_string(audio_sources, name.as_ptr(), name.as_ptr());
        }

        let modes = obs_sys::obs_properties_add_list(
            properties,
            VISUALIZER_KEY.as_ptr(),
            c"Visualizer".as_ptr(),
            obs_sys::obs_combo_type::OBS_COMBO_TYPE_LIST,
            obs_sys::obs_combo_format::OBS_COMBO_FORMAT_STRING,
        );
        for mode in VisualizerMode::ALL {
            let label = c_string(mode.label());
            let id = c_string(mode.id());
            obs_sys::obs_property_list_add_string(modes, label.as_ptr(), id.as_ptr());
        }
        obs_sys::obs_property_set_modified_callback(modes, Some(visualizer_modified));

        let colors = obs_sys::obs_properties_add_list(
            properties,
            VISUALIZER_COLORS_KEY.as_ptr(),
            c"Visualizer colors".as_ptr(),
            obs_sys::obs_combo_type::OBS_COMBO_TYPE_LIST,
            obs_sys::obs_combo_format::OBS_COMBO_FORMAT_STRING,
        );
        for color in VisualizerColors::ALL {
            let label = c_string(color.label());
            let id = c_string(color.id());
            obs_sys::obs_property_list_add_string(colors, label.as_ptr(), id.as_ptr());
        }

        let accent_modes = obs_sys::obs_properties_add_list(
            properties,
            ACCENT_MODE_KEY.as_ptr(),
            c"Accent color".as_ptr(),
            obs_sys::obs_combo_type::OBS_COMBO_TYPE_LIST,
            obs_sys::obs_combo_format::OBS_COMBO_FORMAT_STRING,
        );
        obs_sys::obs_property_list_add_string(accent_modes, c"From album art".as_ptr(), ACCENT_FROM_ARTWORK.as_ptr());
        obs_sys::obs_property_list_add_string(accent_modes, c"Fixed".as_ptr(), ACCENT_FIXED.as_ptr());
        obs_sys::obs_property_set_modified_callback(accent_modes, Some(accent_mode_modified));
        obs_sys::obs_properties_add_color(properties, ACCENT_COLOR_KEY.as_ptr(), c"Fixed accent color".as_ptr());

        let opacity = obs_sys::obs_properties_add_int_slider(
            properties,
            BACKGROUND_OPACITY_KEY.as_ptr(),
            c"Background opacity".as_ptr(),
            0,
            100,
            1,
        );
        obs_sys::obs_property_int_set_suffix(opacity, c"%".as_ptr());

        let font_list = obs_sys::obs_properties_add_list(
            properties,
            FONT_FAMILY_KEY.as_ptr(),
            c"Font".as_ptr(),
            obs_sys::obs_combo_type::OBS_COMBO_TYPE_EDITABLE,
            obs_sys::obs_combo_format::OBS_COMBO_FORMAT_STRING,
        );
        obs_sys::obs_property_list_add_string(font_list, c"Inter (built in)".as_ptr(), c"".as_ptr());
        for family in now_playing_card::system_font_families(fonts) {
            let family = c_string(&family);
            obs_sys::obs_property_list_add_string(font_list, family.as_ptr(), family.as_ptr());
        }

        let sharpness = obs_sys::obs_properties_add_list(
            properties,
            SHARPNESS_KEY.as_ptr(),
            c"Sharpness".as_ptr(),
            obs_sys::obs_combo_type::OBS_COMBO_TYPE_LIST,
            obs_sys::obs_combo_format::OBS_COMBO_FORMAT_INT,
        );
        obs_sys::obs_property_list_add_int(sharpness, c"1x".as_ptr(), 1);
        obs_sys::obs_property_list_add_int(sharpness, c"2x".as_ptr(), 2);
        obs_sys::obs_property_list_add_int(sharpness, c"3x".as_ptr(), 3);
        obs_sys::obs_property_set_long_description(
            sharpness,
            c"Draws the overlay at this multiple of its size. Raise it if text looks soft after you scale the source up.".as_ptr(),
        );

        properties
    }
}

/// Shows the visualizer colors only while a visualizer is on.
unsafe extern "C" fn visualizer_modified(
    properties: *mut obs_properties_t,
    _property: *mut obs_property_t,
    settings: *mut obs_data_t,
) -> bool {
    // SAFETY: libobs passes live properties and settings; the keys are
    // NUL-terminated.
    unsafe {
        let mode = VisualizerMode::from_id(&data_string(settings, VISUALIZER_KEY));
        let colors = obs_sys::obs_properties_get(properties, VISUALIZER_COLORS_KEY.as_ptr());
        if !colors.is_null() {
            obs_sys::obs_property_set_visible(colors, mode.is_some_and(|mode| mode != VisualizerMode::Off));
        }
    }

    true
}

/// Shows the fixed accent color only while it is in use.
unsafe extern "C" fn accent_mode_modified(
    properties: *mut obs_properties_t,
    _property: *mut obs_property_t,
    settings: *mut obs_data_t,
) -> bool {
    // SAFETY: libobs passes live properties and settings; the keys are
    // NUL-terminated.
    unsafe {
        let fixed = data_string(settings, ACCENT_MODE_KEY).as_bytes() == ACCENT_FIXED.to_bytes();
        let color = obs_sys::obs_properties_get(properties, ACCENT_COLOR_KEY.as_ptr());
        if !color.is_null() {
            obs_sys::obs_property_set_visible(color, fixed);
        }
    }

    true
}

/// OBS stores colors as 0xAABBGGRR.
fn obs_color(color: Rgb) -> i64 {
    0xff00_0000 | i64::from(color.b) << 16 | i64::from(color.g) << 8 | i64::from(color.r)
}

fn rgb_from_obs_color(value: i64) -> Rgb {
    Rgb { r: (value & 0xff) as u8, g: (value >> 8 & 0xff) as u8, b: (value >> 16 & 0xff) as u8 }
}

/// # Safety
/// `settings` is a live obs_data.
unsafe fn data_string(settings: *mut obs_data_t, key: &CStr) -> String {
    // SAFETY: forwarded; libobs returns "" for a missing key.
    unsafe { CStr::from_ptr(obs_sys::obs_data_get_string(settings, key.as_ptr())) }.to_string_lossy().into_owned()
}

/// Strings shown in OBS come from code or from font names, neither of which
/// holds NUL bytes.
fn c_string(text: &str) -> CString {
    CString::new(text).unwrap_or_else(|_| CString::new(text.replace('\0', "")).expect("NUL bytes were removed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obs_color_round_trips_through_abgr() {
        let color = Rgb { r: 0x12, g: 0x34, b: 0x56 };

        assert_eq!(obs_color(color), 0xff56_3412);
        assert_eq!(rgb_from_obs_color(obs_color(color)), color);
    }
}

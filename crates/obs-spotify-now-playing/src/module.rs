//! The exports libobs looks up in a plugin (`OBS_DECLARE_MODULE`).

use std::ffi::CStr;
use std::ffi::CString;
use std::ffi::c_char;
use std::path::PathBuf;
use std::sync::atomic::AtomicPtr;
use std::sync::atomic::Ordering;

use obs_sys::obs_module_t;

use crate::source;
use crate::spotify_feed;
use crate::spotify_feed::SpotifyFeedProvider;

static MODULE: AtomicPtr<obs_module_t> = AtomicPtr::new(std::ptr::null_mut());

/// The path of `file` in the plugin's config folder, which OBS keeps under
/// its own settings folder.
pub(crate) fn config_path(file: &CStr) -> Option<PathBuf> {
    // SAFETY: the module pointer is set before any source exists; libobs
    // returns a string allocated with bmalloc, or null.
    let path = unsafe { obs_sys::obs_module_get_config_path(obs_current_module(), file.as_ptr()) };
    if path.is_null() {
        return None;
    }

    // SAFETY: `path` is a NUL-terminated string that this function owns.
    let owned = unsafe { CStr::from_ptr(path) }.to_str().ok().map(PathBuf::from);
    // SAFETY: allocated by libobs with bmalloc.
    unsafe { obs_sys::bfree(path.cast()) };

    owned
}

pub(crate) fn log_info(message: &str) {
    log(obs_sys::LOG_INFO, message);
}

pub(crate) fn log_warning(message: &str) {
    log(obs_sys::LOG_WARNING, message);
}

fn log(level: obs_sys::_bindgen_ty_1, message: &str) {
    // Interior NUL bytes cannot reach the C string; they only come from
    // remote text, which loses nothing of use by dropping them.
    let message = CString::new(message.replace('\0', "")).expect("NUL bytes were removed");

    // SAFETY: the format takes one NUL-terminated string argument.
    unsafe { obs_sys::blog(level.0 as i32, c"[obs-spotify-now-playing] %s".as_ptr(), message.as_ptr()) };
}

#[unsafe(no_mangle)]
pub extern "C" fn obs_module_set_pointer(module: *mut obs_module_t) {
    MODULE.store(module, Ordering::Release);
}

#[unsafe(no_mangle)]
pub extern "C" fn obs_current_module() -> *mut obs_module_t {
    MODULE.load(Ordering::Acquire)
}

#[unsafe(no_mangle)]
pub extern "C" fn obs_module_ver() -> u32 {
    obs_sys::LIBOBS_API_VER
}

#[unsafe(no_mangle)]
pub extern "C" fn obs_module_load() -> bool {
    let info = source::source_info::<SpotifyFeedProvider>();

    // SAFETY: libobs copies the info; its strings are static.
    unsafe { obs_sys::obs_register_source_s(&info, size_of_val(&info)) };

    true
}

#[unsafe(no_mangle)]
pub extern "C" fn obs_module_unload() {
    // The polling threads run this module's code, so they must finish
    // before libobs unloads it.
    spotify_feed::join_threads();
}

#[unsafe(no_mangle)]
pub extern "C" fn obs_module_name() -> *const c_char {
    c"Spotify Now Playing".as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn obs_module_description() -> *const c_char {
    c"Shows the track playing on Spotify".as_ptr()
}

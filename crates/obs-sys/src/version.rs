use crate::LIBOBS_API_MAJOR_VER;
use crate::LIBOBS_API_MINOR_VER;
use crate::LIBOBS_API_PATCH_VER;

/// `MAKE_SEMANTIC_VERSION` from libobs/obs-config.h, which bindgen cannot
/// evaluate because it is a function-like macro.
pub const LIBOBS_API_VER: u32 = (LIBOBS_API_MAJOR_VER << 24) | (LIBOBS_API_MINOR_VER << 16) | LIBOBS_API_PATCH_VER;

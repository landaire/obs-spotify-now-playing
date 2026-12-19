use std::ptr::NonNull;

use now_playing_card::PixelSize;
use now_playing_card::RenderedFrame;
use obs_sys::gs_texture_t;

/// Holds the libobs graphics context while alive. libobs allows entering it
/// again on the thread that holds it.
pub(crate) struct GraphicsContext(());

impl GraphicsContext {
    pub(crate) fn enter() -> Self {
        // SAFETY: paired with `obs_leave_graphics` in `drop`.
        unsafe { obs_sys::obs_enter_graphics() };

        Self(())
    }
}

impl Drop for GraphicsContext {
    fn drop(&mut self) {
        // SAFETY: entered in `enter`.
        unsafe { obs_sys::obs_leave_graphics() };
    }
}

/// A texture the overlay's frames are uploaded into.
pub(crate) struct FrameTexture {
    texture: NonNull<gs_texture_t>,
    size: PixelSize,
}

// The texture is only used with the graphics context held.
unsafe impl Send for FrameTexture {}

impl FrameTexture {
    /// Uploads `frame`, into `texture` when it has the frame's size, else
    /// into a new texture. Returns `None` when libobs cannot create one.
    ///
    /// # Safety
    /// The graphics context is held.
    pub(crate) unsafe fn upload(texture: Option<Self>, frame: &RenderedFrame<'_>) -> Option<Self> {
        let texture = match texture {
            Some(texture) if texture.size == frame.size => texture,
            _ => {
                // SAFETY: the graphics context is held. A dynamic texture
                // without initial data is filled below.
                let created = unsafe {
                    obs_sys::gs_texture_create(
                        frame.size.width,
                        frame.size.height,
                        obs_sys::gs_color_format::GS_RGBA,
                        1,
                        std::ptr::null_mut(),
                        obs_sys::GS_DYNAMIC,
                    )
                };
                Self { texture: NonNull::new(created)?, size: frame.size }
            }
        };

        // SAFETY: the graphics context is held, and `frame.pixels` holds
        // `width * height` RGBA pixels with rows `width * 4` bytes apart.
        unsafe {
            obs_sys::gs_texture_set_image(texture.texture.as_ptr(), frame.pixels.as_ptr(), frame.size.width * 4, false)
        };

        Some(texture)
    }

    pub(crate) fn as_ptr(&self) -> *mut gs_texture_t {
        self.texture.as_ptr()
    }
}

impl Drop for FrameTexture {
    fn drop(&mut self) {
        let _graphics = GraphicsContext::enter();

        // SAFETY: created by `upload`; the graphics context is held.
        unsafe { obs_sys::gs_texture_destroy(self.texture.as_ptr()) };
    }
}

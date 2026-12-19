#[derive(Debug, thiserror::Error)]
pub enum ArtworkError {
    #[error("decoding artwork: {source}")]
    Decode { source: image::ImageError },

    #[error("artwork is {width}x{height} but has {len} bytes of RGBA")]
    Length { width: u32, height: u32, len: usize },

    #[error("artwork has no pixels ({width}x{height})")]
    Empty { width: u32, height: u32 },
}

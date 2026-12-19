//! Draws the now playing overlay (card, tile and strip layouts) into RGBA
//! frames, colored from the album art.

mod artwork;
mod cjk;
mod color;
mod content;
mod error;
mod fonts;
mod overlay;
mod paint;
mod palette;
mod sample_art;
mod style;
mod text;
mod track;
mod visualizer;

pub use artwork::Artwork;
pub use color::Rgb;
pub use error::ArtworkError;
pub use fonts::Fonts;
pub use fonts::system_font_families;
pub use overlay::Overlay;
pub use overlay::RenderedFrame;
pub use palette::Palette;
pub use sample_art::SampleArt;
pub use style::AccentColor;
pub use style::Layout;
pub use style::LogicalSize;
pub use style::Opacity;
pub use style::PixelSize;
pub use style::RenderScale;
pub use style::Style;
pub use style::VisualizerColors;
pub use style::VisualizerMode;
pub use style::VisualizerStyle;
pub use track::Playback;
pub use track::Track;
pub use track::TrackId;
pub use track::format_clock;
pub use visualizer::VisualizerFrame;

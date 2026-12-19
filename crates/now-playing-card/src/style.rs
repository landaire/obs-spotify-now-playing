use crate::color::Rgb;

/// Arrangement of the overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layout {
    /// Art at the left, label, title, artist, album and progress at the right.
    Card,

    /// Large square art on top, text and progress below.
    Tile,

    /// Thin pill with round art, one text line and a progress line.
    Strip,
}

impl Layout {
    pub const ALL: [Layout; 3] = [Layout::Card, Layout::Tile, Layout::Strip];

    /// Stable identifier stored in OBS settings.
    pub fn id(self) -> &'static str {
        match self {
            Layout::Card => "card",
            Layout::Tile => "tile",
            Layout::Strip => "strip",
        }
    }

    pub fn from_id(id: &str) -> Option<Layout> {
        Layout::ALL.into_iter().find(|layout| layout.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Layout::Card => "Card",
            Layout::Tile => "Tile",
            Layout::Strip => "Strip",
        }
    }

    pub fn logical_size(self) -> LogicalSize {
        match self {
            Layout::Card => LogicalSize { width: 640, height: 176 },
            Layout::Tile => LogicalSize { width: 300, height: 420 },
            Layout::Strip => LogicalSize { width: 760, height: 64 },
        }
    }
}

/// Size in layout units, before the render scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LogicalSize {
    pub width: u32,
    pub height: u32,
}

/// Size in device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PixelSize {
    pub width: u32,
    pub height: u32,
}

impl LogicalSize {
    pub fn to_pixels(self, scale: RenderScale) -> PixelSize {
        let factor = u32::from(scale.get());

        PixelSize { width: self.width * factor, height: self.height * factor }
    }
}

/// Device pixels per layout unit: 1, 2 or 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenderScale(u8);

impl RenderScale {
    pub fn new(scale: u8) -> Option<RenderScale> {
        (1..=3).contains(&scale).then_some(RenderScale(scale))
    }

    pub fn get(self) -> u8 {
        self.0
    }

    pub(crate) fn factor(self) -> f32 {
        f32::from(self.0)
    }
}

/// A fraction from 0.0 (transparent) to 1.0 (opaque).
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Opacity(f32);

impl Opacity {
    pub fn new(value: f32) -> Option<Opacity> {
        (0.0..=1.0).contains(&value).then_some(Opacity(value))
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccentColor {
    FromArtwork,
    Fixed(Rgb),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub layout: Layout,
    pub show_album: bool,
    pub show_progress: bool,

    /// Fade out while paused instead of showing the paused look.
    pub hide_when_paused: bool,

    pub accent: AccentColor,
    pub background_opacity: Opacity,

    /// None selects the bundled Inter.
    pub font_family: Option<String>,

    pub scale: RenderScale,
}

impl Style {
    pub fn new() -> Style {
        Style {
            layout: Layout::Card,
            show_album: true,
            show_progress: true,
            hide_when_paused: true,
            accent: AccentColor::FromArtwork,
            background_opacity: Opacity(0.78),
            font_family: None,
            scale: RenderScale(2),
        }
    }
}

impl Default for Style {
    fn default() -> Style {
        Style::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_ids_round_trip() {
        for layout in Layout::ALL {
            assert_eq!(Layout::from_id(layout.id()), Some(layout));
        }

        assert_eq!(Layout::from_id("banner"), None);
    }

    #[test]
    fn render_scale_accepts_one_to_three() {
        assert_eq!(RenderScale::new(0), None);
        assert_eq!(RenderScale::new(3).map(RenderScale::get), Some(3));
        assert_eq!(RenderScale::new(4), None);
    }
}

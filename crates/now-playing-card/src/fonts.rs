use std::fmt;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::MutexGuard;

use cosmic_text::FontSystem;
use cosmic_text::SwashCache;
use cosmic_text::fontdb;

use crate::cjk::CjkFamilies;

/// Family name of the bundled fonts.
pub(crate) const BUNDLED_FAMILY: &str = "Inter";

const BUNDLED_FONTS: [&[u8]; 3] = [
    include_bytes!("../fonts/Inter-Regular.ttf"),
    include_bytes!("../fonts/Inter-Medium.ttf"),
    include_bytes!("../fonts/Inter-Bold.ttf"),
];

/// Font database and glyph cache shared by every overlay.
#[derive(Clone)]
pub struct Fonts {
    engine: Arc<Mutex<TextEngine>>,
}

impl Fonts {
    /// Bundled Inter plus the system fonts, loaded once per process. The
    /// system font scan takes hundreds of milliseconds.
    pub fn shared() -> Fonts {
        static SHARED: LazyLock<Fonts> = LazyLock::new(|| {
            let sources = BUNDLED_FONTS.map(|bytes| fontdb::Source::Binary(Arc::new(bytes)));

            Fonts::from_font_system(FontSystem::new_with_fonts(sources))
        });

        SHARED.clone()
    }

    /// Only the bundled Inter, without system fallback fonts. Loads quickly
    /// and draws the same on every machine.
    pub fn bundled() -> Fonts {
        let mut database = fontdb::Database::new();
        for bytes in BUNDLED_FONTS {
            database.load_font_source(fontdb::Source::Binary(Arc::new(bytes)));
        }

        Fonts::from_font_system(FontSystem::new_with_locale_and_db(String::from("en-US"), database))
    }

    fn from_font_system(font_system: FontSystem) -> Fonts {
        let engine = TextEngine { font_system, glyphs: SwashCache::new(), cjk_families: CjkFamilies::default() };

        Fonts { engine: Arc::new(Mutex::new(engine)) }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, TextEngine> {
        // The engine holds caches only; a panic mid-update leaves them usable.
        self.engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl fmt::Debug for Fonts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fonts").finish_non_exhaustive()
    }
}

pub(crate) struct TextEngine {
    pub font_system: FontSystem,
    pub glyphs: SwashCache,
    pub cjk_families: CjkFamilies,
}

/// Family names of the installed fonts, sorted and deduplicated. Hidden system
/// families (names starting with a period) are left out.
pub fn system_font_families(fonts: &Fonts) -> Vec<String> {
    let engine = fonts.lock();
    let mut families: Vec<String> = engine
        .font_system
        .db()
        .faces()
        .filter_map(|face| face.families.first())
        .map(|(name, _)| name.clone())
        .filter(|name| !name.starts_with('.'))
        .collect();
    families.sort();
    families.dedup();

    families
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_fonts_provide_the_bundled_family() {
        assert_eq!(system_font_families(&Fonts::bundled()), vec![String::from(BUNDLED_FAMILY)]);
    }
}

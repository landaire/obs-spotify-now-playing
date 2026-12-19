//! Family choice for Chinese, Japanese and Korean text.
//!
//! cosmic-text's macOS fallback asks for PingFang for Han characters, which
//! macOS keeps outside the scanned font folders, so Han characters fall
//! through to Arial Unicode MS and mix styles with the kana around them. Runs
//! of CJK characters are given an installed CJK family explicitly instead.

use std::collections::HashMap;

use cosmic_text::Family;
use cosmic_text::Weight;
use cosmic_text::fontdb;

use crate::fonts::TextEngine;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CjkLanguage {
    Chinese,
    Japanese,
    Korean,
}

impl CjkLanguage {
    /// Kana marks Japanese and Hangul marks Korean; Han alone reads as
    /// Chinese.
    fn of_text(text: &str) -> Option<CjkLanguage> {
        let mut found = None;
        for character in text.chars() {
            match classify(character) {
                Some(CjkClass::Kana) => return Some(CjkLanguage::Japanese),
                Some(CjkClass::Hangul) => found = Some(CjkLanguage::Korean),
                Some(CjkClass::Han) => {
                    found.get_or_insert(CjkLanguage::Chinese);
                }
                None => {}
            }
        }

        found
    }

    fn candidates(self) -> &'static [&'static str] {
        match self {
            CjkLanguage::Japanese => &[
                "Hiragino Sans",
                "Hiragino Kaku Gothic ProN",
                "Noto Sans CJK JP",
                "Noto Sans JP",
                "Yu Gothic",
                "Meiryo",
            ],
            CjkLanguage::Korean => &["Apple SD Gothic Neo", "Noto Sans CJK KR", "Noto Sans KR", "Malgun Gothic"],
            CjkLanguage::Chinese => &[
                "PingFang SC",
                "Hiragino Sans GB",
                "Heiti SC",
                "Noto Sans CJK SC",
                "Noto Sans SC",
                "Microsoft YaHei",
                "Hiragino Sans",
            ],
        }
    }
}

/// Installed family per language, resolved on first use.
#[derive(Debug, Default)]
pub(crate) struct CjkFamilies {
    resolved: HashMap<CjkLanguage, Option<&'static str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CjkClass {
    Han,
    Kana,
    Hangul,
}

fn classify(character: char) -> Option<CjkClass> {
    match u32::from(character) {
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => Some(CjkClass::Kana),
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => Some(CjkClass::Hangul),
        0x2E80..=0x2FDF
        | 0x3000..=0x303F
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFF00..=0xFF65
        | 0x20000..=0x3134F => Some(CjkClass::Han),
        _ => None,
    }
}

pub(crate) fn is_cjk(character: char) -> bool {
    classify(character).is_some()
}

/// The family to use for the CJK characters in `text`, or None when `family`
/// covers them or the text has none.
pub(crate) fn cjk_family(engine: &mut TextEngine, family: &str, weight: Weight, text: &str) -> Option<&'static str> {
    let language = CjkLanguage::of_text(text)?;
    let sample = text.chars().find(|character| is_cjk(*character))?;
    if family_has_glyph(engine, family, weight, sample) {
        return None;
    }

    let TextEngine { font_system, cjk_families, .. } = engine;

    *cjk_families.resolved.entry(language).or_insert_with(|| {
        language.candidates().iter().copied().find(|candidate| {
            font_system.db().faces().any(|face| face.families.iter().any(|(name, _)| name == candidate))
        })
    })
}

fn family_has_glyph(engine: &mut TextEngine, family: &str, weight: Weight, character: char) -> bool {
    let query = fontdb::Query { families: &[Family::Name(family)], weight, ..fontdb::Query::default() };
    let Some(id) = engine.font_system.db().query(&query) else {
        return false;
    };
    let Some(font) = engine.font_system.get_font(id, weight) else {
        return false;
    };

    font.as_swash().charmap().map(character) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kana_or_hangul_decide_the_language() {
        assert_eq!(CjkLanguage::of_text("Polar Drift"), None);
        assert_eq!(CjkLanguage::of_text("\u{591c}\u{306b}"), Some(CjkLanguage::Japanese));
        assert_eq!(CjkLanguage::of_text("\u{97f3}\u{697d}"), Some(CjkLanguage::Chinese));
        assert_eq!(CjkLanguage::of_text("\u{c74c}\u{c545} \u{97f3}"), Some(CjkLanguage::Korean));
    }
}

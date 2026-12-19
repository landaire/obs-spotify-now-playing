use std::time::Duration;

use serde::Deserialize;

use crate::error::ApiError;

/// What the user's Spotify player is playing.
#[derive(Clone, Debug)]
pub struct Playback {
    pub is_playing: bool,
    /// `None` when Spotify reports no position.
    pub progress: Option<Duration>,
    pub item: Item,
}

/// A Spotify id, or the URI for local files, which have no id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemId(String);

impl ItemId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Track,
    Episode,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: ItemId,
    pub kind: ItemKind,
    pub title: String,

    /// Episode: the show publisher, or the show name without one.
    pub artists: Vec<String>,
    /// Episode: the show name.
    pub album: Option<String>,
    pub release_year: Option<u16>,
    pub duration: Duration,

    /// Track: album images. Episode: episode images, else show images.
    pub images: Vec<Image>,
}

impl Item {
    /// The smallest image whose shorter edge is at least `min_edge`, else
    /// the largest. Images without dimensions are chosen only when no image
    /// has them.
    pub fn best_image(&self, min_edge: u32) -> Option<&Image> {
        let large_enough = self
            .images
            .iter()
            .filter(|image| image.edge().is_some_and(|edge| edge >= min_edge))
            .min_by_key(|image| image.edge());

        large_enough.or_else(|| self.images.iter().max_by_key(|image| image.edge()))
    }
}

#[derive(Clone, Debug)]
pub struct Image {
    pub url: ImageUrl,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl Image {
    /// The shorter edge in pixels, or the one known edge.
    pub fn edge(&self) -> Option<u32> {
        match (self.width, self.height) {
            (Some(width), Some(height)) => Some(width.min(height)),
            (Some(edge), None) | (None, Some(edge)) => Some(edge),
            (None, None) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageUrl(String);

impl ImageUrl {
    pub fn new(url: String) -> Self {
        Self(url)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Deserialize)]
struct RawCurrentlyPlaying {
    is_playing: bool,
    progress_ms: Option<u64>,
    item: Option<RawItem>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum RawItem {
    Track(RawTrack),
    Episode(RawEpisode),

    /// Ads and unknown items carry nothing to show.
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct RawTrack {
    id: Option<String>,
    uri: String,
    is_local: bool,
    name: String,
    duration_ms: u64,
    album: RawAlbum,
    artists: Vec<RawArtist>,
}

impl RawTrack {
    fn into_item(self) -> Item {
        let id = match self.id {
            Some(id) if !self.is_local => id,
            _ => self.uri,
        };

        let artists = self.artists.into_iter().map(|artist| artist.name).filter(|name| !name.is_empty()).collect();

        Item {
            id: ItemId(id),
            kind: ItemKind::Track,
            title: self.name,
            artists,
            album: self.album.name.filter(|name| !name.is_empty()),
            release_year: self.album.release_date.as_deref().and_then(release_year),
            duration: Duration::from_millis(self.duration_ms),
            images: self.album.images.into_iter().map(RawImage::into_image).collect(),
        }
    }
}

#[derive(Deserialize)]
struct RawAlbum {
    name: Option<String>,
    release_date: Option<String>,
    // An absent list means the album has no images.
    #[serde(default)]
    images: Vec<RawImage>,
}

#[derive(Deserialize)]
struct RawArtist {
    name: String,
}

#[derive(Deserialize)]
struct RawEpisode {
    id: String,
    name: String,
    duration_ms: u64,
    release_date: Option<String>,
    #[serde(default)]
    images: Vec<RawImage>,
    show: RawShow,
}

impl RawEpisode {
    fn into_item(self) -> Item {
        let publisher = self.show.publisher.filter(|publisher| !publisher.is_empty());
        let artist = publisher.unwrap_or_else(|| self.show.name.clone());

        let images = if self.images.is_empty() { self.show.images } else { self.images };

        Item {
            id: ItemId(self.id),
            kind: ItemKind::Episode,
            title: self.name,
            artists: vec![artist],
            album: Some(self.show.name),
            release_year: self.release_date.as_deref().and_then(release_year),
            duration: Duration::from_millis(self.duration_ms),
            images: images.into_iter().map(RawImage::into_image).collect(),
        }
    }
}

#[derive(Deserialize)]
struct RawShow {
    name: String,
    publisher: Option<String>,
    #[serde(default)]
    images: Vec<RawImage>,
}

#[derive(Deserialize)]
struct RawImage {
    url: String,
    width: Option<u32>,
    height: Option<u32>,
}

impl RawImage {
    fn into_image(self) -> Image {
        Image { url: ImageUrl(self.url), width: self.width, height: self.height }
    }
}

/// Parses a 200 response of GET /v1/me/player/currently-playing. Ads and
/// unknown items yield `None`.
pub fn parse_currently_playing(body: &[u8]) -> Result<Option<Playback>, ApiError> {
    let raw: RawCurrentlyPlaying = serde_json::from_slice(body).map_err(|source| ApiError::Decode { source })?;

    let item = match raw.item {
        Some(RawItem::Track(track)) => track.into_item(),
        Some(RawItem::Episode(episode)) => episode.into_item(),
        Some(RawItem::Other) | None => return Ok(None),
    };

    let progress = raw.progress_ms.map(Duration::from_millis);

    Ok(Some(Playback { is_playing: raw.is_playing, progress, item }))
}

/// The year of a release date of any precision: "2024", "2024-03" or
/// "2024-03-09". Spotify reports unknown dates as year 0.
fn release_year(date: &str) -> Option<u16> {
    let year = date.split('-').next()?.parse::<u16>().ok()?;

    (year != 0).then_some(year)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(&path).unwrap_or_else(|error| panic!("reading {path}: {error}"))
    }

    fn parse_fixture(name: &str) -> Option<Playback> {
        parse_currently_playing(&fixture(name)).unwrap()
    }

    fn image(width: Option<u32>, height: Option<u32>) -> Image {
        let url = format!("https://i.scdn.co/image/{width:?}x{height:?}");
        Image { url: ImageUrl(url), width, height }
    }

    fn item_with_images(images: Vec<Image>) -> Item {
        let mut item = parse_fixture("currently_playing_track.json").unwrap().item;
        item.images = images;
        item
    }

    #[test]
    fn track() {
        insta::assert_debug_snapshot!(parse_fixture("currently_playing_track.json"));
    }

    #[test]
    fn episode() {
        insta::assert_debug_snapshot!(parse_fixture("currently_playing_episode.json"));
    }

    #[test]
    fn episode_without_images_uses_show_images() {
        insta::assert_debug_snapshot!(parse_fixture("currently_playing_episode_show_images.json"));
    }

    #[test]
    fn ad() {
        insta::assert_debug_snapshot!(parse_fixture("currently_playing_ad.json"));
    }

    #[test]
    fn local_file() {
        insta::assert_debug_snapshot!(parse_fixture("currently_playing_local_file.json"));
    }

    #[test]
    fn progress_null() {
        insta::assert_debug_snapshot!(parse_fixture("currently_playing_progress_null.json"));
    }

    #[test]
    fn release_date_precisions() {
        let years: Vec<(&str, Option<u16>)> = [
            "currently_playing_release_year.json",
            "currently_playing_release_month.json",
            "currently_playing_release_day.json",
        ]
        .into_iter()
        .map(|name| (name, parse_fixture(name).unwrap().item.release_year))
        .collect();

        insta::assert_debug_snapshot!(years);
    }

    #[test]
    fn unknown_release_year() {
        assert_eq!(release_year("0000"), None);
        assert_eq!(release_year(""), None);
    }

    #[test]
    fn best_image_prefers_smallest_large_enough() {
        let item =
            item_with_images(vec![image(Some(640), Some(640)), image(Some(300), Some(300)), image(Some(64), Some(64))]);

        assert_eq!(item.best_image(300).unwrap().width, Some(300));
        assert_eq!(item.best_image(301).unwrap().width, Some(640));
        assert_eq!(item.best_image(1).unwrap().width, Some(64));
    }

    #[test]
    fn best_image_falls_back_to_largest() {
        let item = item_with_images(vec![image(Some(64), Some(64)), image(Some(300), Some(300)), image(None, None)]);

        assert_eq!(item.best_image(1000).unwrap().width, Some(300));
    }

    #[test]
    fn best_image_uses_shorter_edge() {
        let item = item_with_images(vec![image(Some(640), Some(200)), image(Some(400), Some(400))]);

        assert_eq!(item.best_image(300).unwrap().width, Some(400));
    }

    #[test]
    fn best_image_without_dimensions() {
        let item = item_with_images(vec![image(None, None)]);

        assert!(item.best_image(300).is_some());
        assert!(item_with_images(Vec::new()).best_image(300).is_none());
    }
}

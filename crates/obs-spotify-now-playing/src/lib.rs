//! OBS source that shows the track playing on Spotify, drawn by
//! `now-playing-card` from the playback `spotify-api` reports.

mod audio;
mod error;
mod feed;
mod module;
mod settings;
mod source;
mod spotify_feed;
mod texture;

pub use feed::Account;
pub use feed::Feed;
pub use feed::FeedProvider;
pub use feed::FeedState;
pub use feed::FeedStatus;
pub use source::source_info;
pub use spotify_feed::SpotifyFeedProvider;

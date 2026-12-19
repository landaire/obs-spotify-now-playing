//! Spotify Web API client for the playback state of the signed-in user.

mod auth;
pub mod browser;
mod client;
mod credentials;
mod error;
mod http;
mod playback;
pub mod poll;
mod session_file;
mod sign_in;
mod store;

pub use auth::CodeChallenge;
pub use auth::CodeVerifier;
pub use auth::REDIRECT_URI;
pub use auth::SCOPES;
pub use client::Client;
pub use credentials::AccessToken;
pub use credentials::ClientId;
pub use credentials::RefreshToken;
pub use credentials::Session;
pub use error::ApiError;
pub use error::SessionFileError;
pub use error::SignInError;
pub use playback::Image;
pub use playback::ImageUrl;
pub use playback::Item;
pub use playback::ItemId;
pub use playback::ItemKind;
pub use playback::Playback;
pub use playback::parse_currently_playing;
pub use session_file::SessionFile;
pub use session_file::default_session_path;
pub use sign_in::SignIn;
pub use store::SessionStore;

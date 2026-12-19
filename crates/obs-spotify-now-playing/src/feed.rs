use std::sync::Arc;

use now_playing_card::Playback;
use spotify_api::ClientId;

/// A supply of playback states shared by every source in the process.
pub trait Feed: Send + Sync {
    fn state(&self) -> FeedState;

    /// The account the feed signs in with, when it has one.
    fn account(&self) -> Option<&dyn Account>;
}

/// Signs the feed in and out of the service it reads.
pub trait Account {
    /// Starts signing in in the background. The feed's status reports the
    /// progress.
    fn sign_in(&self, client_id: ClientId);

    fn sign_out(&self);
}

/// Creates or joins the feed when a source is created. The source holds the
/// returned feed until it is destroyed.
pub trait FeedProvider: 'static {
    fn acquire() -> Arc<dyn Feed>;
}

/// The latest playback and the state of the connection that reported it.
#[derive(Debug, Clone)]
pub struct FeedState {
    /// `None` when nothing is playing or the state is unknown.
    pub playback: Option<Playback>,
    pub status: FeedStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedStatus {
    Starting,
    Connected,
    SignInRequired,
    /// Waiting for the user to approve access in the browser.
    SigningIn,
    Failed {
        message: String,
    },
}

impl FeedStatus {
    /// The text shown in the source's properties.
    pub fn description(&self) -> String {
        match self {
            Self::Starting => "Connecting to Spotify.".to_owned(),
            Self::Connected => "Connected to Spotify.".to_owned(),
            Self::SignInRequired => {
                "Not signed in to Spotify. Enter your Spotify app's client ID and click Sign in.".to_owned()
            }
            Self::SigningIn => "Waiting for you to allow access in the browser.".to_owned(),
            Self::Failed { message } => format!("Spotify: {message}"),
        }
    }
}

use now_playing_card::ArtworkError;
use spotify_api::ApiError;
use spotify_api::SessionFileError;
use spotify_api::SignInError;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ConnectError {
    #[error("no Spotify session is stored")]
    SignedOut,

    #[error("OBS has no config folder for the plugin")]
    NoConfigFolder,

    #[error(transparent)]
    SessionFile { source: SessionFileError },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SignInFailure {
    #[error("OBS has no config folder for the plugin")]
    NoConfigFolder,

    #[error(transparent)]
    SignIn {
        #[from]
        source: SignInError,
    },

    #[error(transparent)]
    SessionFile {
        #[from]
        source: SessionFileError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ArtworkFailure {
    #[error("downloading: {source}")]
    Fetch {
        #[from]
        source: ApiError,
    },

    #[error("decoding: {source}")]
    Decode {
        #[from]
        source: ArtworkError,
    },
}

use std::time::Duration;
use std::time::SystemTime;

use ureq::Agent;

use crate::auth;
use crate::credentials::Session;
use crate::error::ApiError;
use crate::error::SessionFileError;
use crate::http;
use crate::playback::ImageUrl;
use crate::playback::Playback;
use crate::playback::parse_currently_playing;
use crate::store::SessionStore;

const CURRENTLY_PLAYING_URL: &str = "https://api.spotify.com/v1/me/player/currently-playing?additional_types=episode";

/// A client for the playback state of the signed-in user.
pub struct Client {
    agent: Agent,
    session: Session,
    store: Box<dyn SessionStore>,
    store_error: Option<SessionFileError>,
}

impl Client {
    pub fn new(session: Session, store: Box<dyn SessionStore>) -> Self {
        Self { agent: http::agent(), session, store, store_error: None }
    }

    /// Refreshes the access token when it expires within 60 s, and once on
    /// HTTP 401, then retries. A refresh response without refresh_token
    /// keeps the old one.
    ///
    /// Every refreshed session is stored through the store. Spotify has
    /// already retired the old refresh token by then, so a store failure
    /// does not fail the request: the client keeps the new session in
    /// memory and records the failure for [`Client::take_store_error`].
    pub fn currently_playing(&mut self) -> Result<Option<Playback>, ApiError> {
        const REFRESH_MARGIN: Duration = Duration::from_secs(60);

        let refreshed = self.session.expires_within(REFRESH_MARGIN, SystemTime::now());
        if refreshed {
            self.refresh()?;
        }

        match self.request_currently_playing() {
            Err(ApiError::Status { status: 401 }) if !refreshed => {
                self.refresh()?;
                self.request_currently_playing()
            }
            result => result,
        }
    }

    /// The most recent failure to store a refreshed session, if any, since
    /// the last call.
    pub fn take_store_error(&mut self) -> Option<SessionFileError> {
        self.store_error.take()
    }

    /// Downloads an image (album art). Caps the body at 8 MiB.
    pub fn fetch_image(&self, url: &ImageUrl) -> Result<Vec<u8>, ApiError> {
        const BODY_LIMIT: usize = 8 * 1024 * 1024;

        let mut response = self.agent.get(url.as_str()).call().map_err(|source| ApiError::Transport { source })?;

        let status = response.status().as_u16();
        if status != 200 {
            return Err(ApiError::Status { status });
        }

        http::read_body(&mut response, BODY_LIMIT)
    }

    fn request_currently_playing(&self) -> Result<Option<Playback>, ApiError> {
        const BODY_LIMIT: usize = 1024 * 1024;

        let authorization = format!("Bearer {}", self.session.access_token().expose());
        let mut response = self
            .agent
            .get(CURRENTLY_PLAYING_URL)
            .header("Authorization", authorization)
            .call()
            .map_err(|source| ApiError::Transport { source })?;

        match response.status().as_u16() {
            200 => {
                let body = http::read_body(&mut response, BODY_LIMIT)?;
                parse_currently_playing(&body)
            }
            204 => Ok(None),
            429 => Err(http::rate_limited(&response)),
            status => Err(ApiError::Status { status }),
        }
    }

    fn refresh(&mut self) -> Result<(), ApiError> {
        self.session = auth::refresh_session(&self.agent, &self.session)?;

        if let Err(error) = self.store.store(&self.session) {
            self.store_error = Some(error);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T>()
    where
        T: Send,
    {
    }

    #[test]
    fn client_is_send() {
        assert_send::<Client>();
    }

    /// Proves the TLS configuration: the request must reach Spotify and be
    /// rejected for its missing token rather than fail the handshake.
    #[test]
    #[ignore = "requires network access"]
    fn unauthenticated_request_is_unauthorized() {
        let response = http::agent().get(CURRENTLY_PLAYING_URL).call().unwrap();

        assert_eq!(response.status().as_u16(), 401);
    }
}

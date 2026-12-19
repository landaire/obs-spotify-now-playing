use crate::credentials::Session;
use crate::error::SessionFileError;

/// Where [`crate::Client`] persists refreshed sessions.
pub trait SessionStore: Send {
    fn store(&mut self, session: &Session) -> Result<(), SessionFileError>;
}

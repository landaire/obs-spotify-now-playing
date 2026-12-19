use std::fmt;
use std::time::Duration;
use std::time::SystemTime;

/// The client ID of the Spotify app. Not secret: it appears in the authorize URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientId(String);

impl ClientId {
    /// A trimmed, non-empty, ASCII alphanumeric client ID.
    pub fn parse(id: &str) -> Option<Self> {
        let id = id.trim();
        let valid = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric());

        valid.then(|| Self(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone)]
pub struct AccessToken(String);

impl AccessToken {
    pub fn new(token: String) -> Self {
        Self(token)
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AccessToken(<redacted>)")
    }
}

#[derive(Clone)]
pub struct RefreshToken(String);

impl RefreshToken {
    pub fn new(token: String) -> Self {
        Self(token)
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RefreshToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RefreshToken(<redacted>)")
    }
}

/// The tokens of a signed-in user, and the app they were issued to.
#[derive(Clone, Debug)]
pub struct Session {
    client_id: ClientId,
    access_token: AccessToken,
    refresh_token: RefreshToken,
    expires_at: SystemTime,
}

impl Session {
    pub fn new(
        client_id: ClientId,
        access_token: AccessToken,
        refresh_token: RefreshToken,
        expires_at: SystemTime,
    ) -> Self {
        Self { client_id, access_token, refresh_token, expires_at }
    }

    pub fn client_id(&self) -> &ClientId {
        &self.client_id
    }

    /// When the access token expires.
    pub fn expires_at(&self) -> SystemTime {
        self.expires_at
    }

    pub(crate) fn access_token(&self) -> &AccessToken {
        &self.access_token
    }

    pub(crate) fn refresh_token(&self) -> &RefreshToken {
        &self.refresh_token
    }

    /// Whether the access token is expired at `now + margin`.
    pub(crate) fn expires_within(&self, margin: Duration, now: SystemTime) -> bool {
        self.expires_at <= now + margin
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_id_parse() {
        assert_eq!(ClientId::parse("  0123abcDEF\n").unwrap().as_str(), "0123abcDEF");
        assert!(ClientId::parse("").is_none());
        assert!(ClientId::parse("   ").is_none());
        assert!(ClientId::parse("abc def").is_none());
        assert!(ClientId::parse("abc&state=x").is_none());
    }
}

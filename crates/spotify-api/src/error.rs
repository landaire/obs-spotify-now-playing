use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

/// Errors of the session file. File contents never appear in them: they
/// hold tokens.
#[derive(Debug, thiserror::Error)]
pub enum SessionFileError {
    #[error("reading the session file {}: {source}", .path.display())]
    Read { path: PathBuf, source: io::Error },

    #[error("the session file {} is malformed at line {line} column {column}", .path.display())]
    Decode { path: PathBuf, line: usize, column: usize },

    #[error("the session file {} has an invalid client ID", .path.display())]
    InvalidClientId { path: PathBuf },

    #[error("the session file {} has an expiry time out of range", .path.display())]
    ExpiryOutOfRange { path: PathBuf },

    #[error("the session path {} does not name a file", .path.display())]
    NoFileName { path: PathBuf },

    #[error("creating the directory {}: {source}", .path.display())]
    CreateDirectory { path: PathBuf, source: io::Error },

    #[error("writing the session file {}: {source}", .path.display())]
    Write { path: PathBuf, source: io::Error },

    #[error("deleting the session file {}: {source}", .path.display())]
    Delete { path: PathBuf, source: io::Error },
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Spotify rate limited the client; retry after {} seconds", .retry_after.as_secs())]
    RateLimited { retry_after: Duration },

    #[error("the Spotify session was revoked; sign in again")]
    SignInRequired,

    #[error("Spotify answered with HTTP status {status}")]
    Status { status: u16 },

    #[error("the HTTP request failed: {source}")]
    Transport { source: ureq::Error },

    #[error("decoding the Spotify response: {source}")]
    Decode { source: serde_json::Error },

    /// The serde_json error is not kept: its message can quote token values.
    #[error("the Spotify token response is malformed at line {line} column {column}")]
    MalformedTokenResponse { line: usize, column: usize },

    #[error("the Spotify token response has no refresh token")]
    MissingRefreshToken,

    #[error("the response body exceeds {limit} bytes")]
    BodyTooLarge { limit: usize },
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("generating random sign-in values: {source}")]
    Random { source: getrandom::Error },

    #[error("listening on {address} for the Spotify callback: {source}")]
    Bind { address: SocketAddr, source: io::Error },

    #[error("accepting the Spotify callback connection: {source}")]
    Accept { source: io::Error },

    #[error("no Spotify callback arrived within {} seconds", .timeout.as_secs())]
    Timeout { timeout: Duration },

    #[error("the sign-in was cancelled")]
    Cancelled,

    #[error("Spotify did not grant access: {error}")]
    Denied { error: String },

    #[error("exchanging the authorization code: {source}")]
    Exchange { source: ApiError },
}

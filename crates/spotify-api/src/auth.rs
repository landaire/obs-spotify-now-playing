use std::fmt;
use std::time::Duration;
use std::time::SystemTime;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::Digest;
use sha2::Sha256;
use ureq::Agent;

use crate::credentials::AccessToken;
use crate::credentials::ClientId;
use crate::credentials::RefreshToken;
use crate::credentials::Session;
use crate::error::ApiError;
use crate::error::SignInError;
use crate::http;

/// The redirect URI registered in the Spotify app.
pub const REDIRECT_URI: &str = "http://127.0.0.1:8888/callback";

pub const SCOPES: &str = "user-read-currently-playing user-read-playback-state";

const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

/// The OAuth `state` parameter that ties a callback to one sign-in attempt.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AuthorizationState(String);

impl AuthorizationState {
    pub(crate) fn generate() -> Result<Self, SignInError> {
        Ok(Self(random_base64url::<16>()?))
    }

    pub(crate) fn from_callback(state: String) -> Self {
        Self(state)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AuthorizationState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AuthorizationState(<redacted>)")
    }
}

/// The code Spotify passes to the redirect URI.
pub(crate) struct AuthorizationCode(String);

impl AuthorizationCode {
    pub(crate) fn new(code: String) -> Self {
        Self(code)
    }
}

impl fmt::Debug for AuthorizationCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AuthorizationCode(<redacted>)")
    }
}

/// The PKCE code verifier (RFC 7636) of one sign-in attempt.
pub struct CodeVerifier(String);

impl CodeVerifier {
    /// 64 random bytes, base64url-encoded without padding.
    pub fn generate() -> Result<Self, SignInError> {
        Ok(Self(random_base64url::<64>()?))
    }

    /// The S256 challenge: base64url without padding of the SHA-256 of the verifier.
    pub fn challenge(&self) -> CodeChallenge {
        CodeChallenge(URL_SAFE_NO_PAD.encode(Sha256::digest(self.0.as_bytes())))
    }
}

impl fmt::Debug for CodeVerifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CodeVerifier(<redacted>)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeChallenge(String);

impl CodeChallenge {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    // u32 keeps `now + expires_in` far from SystemTime overflow.
    expires_in: u32,
    refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct TokenErrorResponse {
    error: String,
}

/// The URL that asks the user to grant the app access to [`SCOPES`].
pub(crate) fn authorize_url(client_id: &ClientId, state: &AuthorizationState, challenge: &CodeChallenge) -> String {
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id.as_str())
        .append_pair("scope", SCOPES)
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("state", state.as_str())
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", challenge.as_str())
        .finish();

    format!("https://accounts.spotify.com/authorize?{query}")
}

/// Exchanges the code from the sign-in callback for a session.
pub(crate) fn exchange_code(
    agent: &Agent,
    client_id: &ClientId,
    code: &AuthorizationCode,
    verifier: &CodeVerifier,
) -> Result<Session, ApiError> {
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.0.as_str()),
        ("redirect_uri", REDIRECT_URI),
        ("client_id", client_id.as_str()),
        ("code_verifier", verifier.0.as_str()),
    ];
    let body = request_token(agent, &form)?;

    parse_token_response(&body, client_id.clone(), SystemTime::now(), None)
}

/// Exchanges the refresh token of `session` for a new session. Refresh
/// tokens rotate; when Spotify omits one, the old one stays valid.
pub(crate) fn refresh_session(agent: &Agent, session: &Session) -> Result<Session, ApiError> {
    let form = [
        ("grant_type", "refresh_token"),
        ("refresh_token", session.refresh_token().expose()),
        ("client_id", session.client_id().as_str()),
    ];
    let body = request_token(agent, &form)?;

    parse_token_response(&body, session.client_id().clone(), SystemTime::now(), Some(session.refresh_token().clone()))
}

fn random_base64url<const LENGTH: usize>() -> Result<String, SignInError> {
    let mut bytes = [0u8; LENGTH];
    getrandom::fill(&mut bytes).map_err(|source| SignInError::Random { source })?;

    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn request_token(agent: &Agent, form: &[(&str, &str)]) -> Result<Vec<u8>, ApiError> {
    const BODY_LIMIT: usize = 64 * 1024;

    let mut response =
        agent.post(TOKEN_URL).send_form(form.iter().copied()).map_err(|source| ApiError::Transport { source })?;

    let status = response.status().as_u16();
    if status == 429 {
        return Err(http::rate_limited(&response));
    }

    let body = http::read_body(&mut response, BODY_LIMIT)?;
    if status != 200 {
        return Err(token_error(status, &body));
    }

    Ok(body)
}

/// Builds a session from a token endpoint response received at `now`.
/// `previous` is the refresh token to keep when the response has none.
fn parse_token_response(
    body: &[u8],
    client_id: ClientId,
    now: SystemTime,
    previous: Option<RefreshToken>,
) -> Result<Session, ApiError> {
    let response: TokenResponse = serde_json::from_slice(body)
        .map_err(|error| ApiError::MalformedTokenResponse { line: error.line(), column: error.column() })?;

    let refresh_token = match (response.refresh_token, previous) {
        (Some(token), _) => RefreshToken::new(token),
        (None, Some(previous)) => previous,
        (None, None) => return Err(ApiError::MissingRefreshToken),
    };

    let expires_at = now + Duration::from_secs(u64::from(response.expires_in));

    Ok(Session::new(client_id, AccessToken::new(response.access_token), refresh_token, expires_at))
}

/// Maps an error response of the token endpoint. `invalid_grant` means the
/// refresh token or code is no longer valid, so the user must sign in again.
fn token_error(status: u16, body: &[u8]) -> ApiError {
    let invalid_grant = status == 400
        && serde_json::from_slice::<TokenErrorResponse>(body).is_ok_and(|response| response.error == "invalid_grant");

    if invalid_grant { ApiError::SignInRequired } else { ApiError::Status { status } }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;
    use crate::session_file::SessionRecord;

    fn fixture(name: &str) -> Vec<u8> {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(&path).unwrap_or_else(|error| panic!("reading {path}: {error}"))
    }

    fn client_id() -> ClientId {
        ClientId::parse("0123456789abcdef0123456789abcdef").unwrap()
    }

    fn received_at() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_700_000_000)
    }

    fn previous_refresh_token() -> Option<RefreshToken> {
        Some(RefreshToken::new("previous-refresh-token".to_owned()))
    }

    #[test]
    fn pkce_challenge_matches_rfc_7636_appendix_b() {
        let verifier = CodeVerifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_owned());

        assert_eq!(verifier.challenge().as_str(), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn generated_verifier_has_rfc_7636_length() {
        let verifier = CodeVerifier::generate().unwrap();

        // 64 bytes encode to 86 characters; RFC 7636 allows 43 to 128.
        assert_eq!(verifier.0.len(), 86);
    }

    #[test]
    fn refresh_response_with_rotated_refresh_token() {
        let body = fixture("token_with_refresh_token.json");
        let session = parse_token_response(&body, client_id(), received_at(), previous_refresh_token()).unwrap();

        insta::assert_json_snapshot!(SessionRecord::from_session(&session));
    }

    #[test]
    fn refresh_response_without_refresh_token_keeps_previous() {
        let body = fixture("token_without_refresh_token.json");
        let session = parse_token_response(&body, client_id(), received_at(), previous_refresh_token()).unwrap();

        insta::assert_json_snapshot!(SessionRecord::from_session(&session));
    }

    #[test]
    fn code_exchange_without_refresh_token_is_an_error() {
        let body = fixture("token_without_refresh_token.json");
        let result = parse_token_response(&body, client_id(), received_at(), None);

        assert!(matches!(result, Err(ApiError::MissingRefreshToken)));
    }

    #[test]
    fn invalid_grant_requires_sign_in() {
        let error = token_error(400, &fixture("token_error_invalid_grant.json"));

        assert!(matches!(error, ApiError::SignInRequired));
    }

    #[test]
    fn other_token_errors_keep_status() {
        let invalid_client = token_error(400, &fixture("token_error_invalid_client.json"));
        let unparsable = token_error(400, b"<html>Bad Request</html>");
        let server_error = token_error(500, &fixture("token_error_invalid_grant.json"));

        assert!(matches!(invalid_client, ApiError::Status { status: 400 }));
        assert!(matches!(unparsable, ApiError::Status { status: 400 }));
        assert!(matches!(server_error, ApiError::Status { status: 500 }));
    }

    #[test]
    fn authorize_url_encodes_parameters() {
        let state = AuthorizationState::from_callback("c3RhdGU".to_owned());
        let verifier = CodeVerifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_owned());

        insta::assert_snapshot!(authorize_url(&client_id(), &state, &verifier.challenge()));
    }
}

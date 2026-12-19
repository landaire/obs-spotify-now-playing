use std::time::Duration;

use ureq::Agent;
use ureq::Body;
use ureq::http::Response;
use ureq::tls::RootCerts;
use ureq::tls::TlsConfig;
use ureq::tls::TlsProvider;

use crate::error::ApiError;

/// An agent that returns error statuses as responses, verifying TLS with
/// native-tls against the platform roots (webpki roots are not built in).
pub(crate) fn agent() -> Agent {
    const TIMEOUT: Duration = Duration::from_secs(15);

    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();

    Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .build()
        .new_agent()
}

pub(crate) fn read_body(response: &mut Response<Body>, limit: usize) -> Result<Vec<u8>, ApiError> {
    response.body_mut().with_config().limit(limit as u64).read_to_vec().map_err(|source| match source {
        ureq::Error::BodyExceedsLimit(_) => ApiError::BodyTooLarge { limit },
        source => ApiError::Transport { source },
    })
}

/// The error for an HTTP 429 response. Without a readable `Retry-After`
/// header there is no delay to report, so it stays a status error.
pub(crate) fn rate_limited(response: &Response<Body>) -> ApiError {
    // Bounds the pause a malformed or hostile header can impose.
    const MAXIMUM_RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());

    match retry_after {
        Some(seconds) => ApiError::RateLimited { retry_after: Duration::from_secs(seconds).min(MAXIMUM_RETRY_AFTER) },
        None => ApiError::Status { status: 429 },
    }
}

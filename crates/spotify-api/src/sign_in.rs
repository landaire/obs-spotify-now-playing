use std::io;
use std::io::Read;
use std::io::Write;
use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::net::TcpListener;
use std::net::TcpStream;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use crate::auth;
use crate::auth::AuthorizationCode;
use crate::auth::AuthorizationState;
use crate::auth::CodeVerifier;
use crate::credentials::ClientId;
use crate::credentials::Session;
use crate::error::SignInError;
use crate::http;

/// How often waiting loops check the cancellation flag.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// One sign-in attempt: Authorization Code with PKCE, redirecting to a
/// listener on the address of [`crate::REDIRECT_URI`].
pub struct SignIn {
    listener: TcpListener,
    client_id: ClientId,
    state: AuthorizationState,
    verifier: CodeVerifier,
    authorize_url: String,
}

impl SignIn {
    pub const ADDRESS: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8888);

    /// Binds the callback listener and prepares the authorize URL.
    pub fn start(client_id: ClientId) -> Result<Self, SignInError> {
        let listener = TcpListener::bind(Self::ADDRESS)
            .and_then(|listener| listener.set_nonblocking(true).map(|()| listener))
            .map_err(|source| SignInError::Bind { address: Self::ADDRESS, source })?;

        let state = AuthorizationState::generate()?;
        let verifier = CodeVerifier::generate()?;
        let authorize_url = auth::authorize_url(&client_id, &state, &verifier.challenge());

        Ok(Self { listener, client_id, state, verifier, authorize_url })
    }

    /// The URL to open in the browser.
    pub fn authorize_url(&self) -> &str {
        &self.authorize_url
    }

    /// Waits for the browser's callback until `timeout` passes or
    /// `cancelled` becomes true, exchanges the code, and answers the browser
    /// with the outcome. Callbacks without the state of this attempt are
    /// answered with an error page and do not end the wait.
    pub fn finish(self, timeout: Duration, cancelled: &AtomicBool) -> Result<Session, SignInError> {
        let deadline = Instant::now() + timeout;

        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(SignInError::Cancelled);
            }

            if Instant::now() >= deadline {
                return Err(SignInError::Timeout { timeout });
            }

            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(POLL_INTERVAL);
                    continue;
                }
                Err(source) => return Err(SignInError::Accept { source }),
            };

            // Browsers open speculative connections that send nothing; a
            // connection that delivers no request is skipped.
            let Some(request_line) = read_request_line(&stream, cancelled) else {
                continue;
            };

            let (response, outcome) = match parse_callback(&request_line) {
                CallbackRequest::Other => (Response::NotFound, None),
                CallbackRequest::Malformed => (Response::Malformed, None),
                CallbackRequest::Authorized { state, .. } | CallbackRequest::Denied { state: Some(state), .. }
                    if state != self.state =>
                {
                    (Response::WrongState, None)
                }
                CallbackRequest::Denied { state: None, .. } => (Response::WrongState, None),
                CallbackRequest::Authorized { code, .. } => match self.exchange(&code) {
                    Ok(session) => (Response::SignedIn, Some(Ok(session))),
                    Err(error) => (Response::Failed, Some(Err(error))),
                },
                CallbackRequest::Denied { error, .. } => (Response::Failed, Some(Err(SignInError::Denied { error }))),
            };

            // The browser closing early does not affect the sign-in.
            let _ = respond(stream, response);

            if let Some(outcome) = outcome {
                return outcome;
            }
        }
    }

    fn exchange(&self, code: &AuthorizationCode) -> Result<Session, SignInError> {
        auth::exchange_code(&http::agent(), &self.client_id, code, &self.verifier)
            .map_err(|source| SignInError::Exchange { source })
    }
}

#[derive(Debug)]
enum CallbackRequest {
    Authorized { code: AuthorizationCode, state: AuthorizationState },
    Denied { error: String, state: Option<AuthorizationState> },
    Malformed,
    Other,
}

#[derive(Clone, Copy)]
enum Response {
    SignedIn,
    Failed,
    WrongState,
    Malformed,
    NotFound,
}

/// The request line, or `None` when the connection closes, stalls, or the
/// sign-in is cancelled before one arrives.
fn read_request_line(mut stream: &TcpStream, cancelled: &AtomicBool) -> Option<String> {
    const STALL_TIMEOUT: Duration = Duration::from_secs(2);
    const HEAD_LIMIT: usize = 16 * 1024;

    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(POLL_INTERVAL)).ok()?;

    let deadline = Instant::now() + STALL_TIMEOUT;
    let mut head = Vec::new();
    let mut buffer = [0u8; 2048];
    while !head.windows(2).any(|window| window == b"\r\n") && head.len() < HEAD_LIMIT {
        match stream.read(&mut buffer) {
            Ok(0) => return None,
            Ok(count) => head.extend_from_slice(&buffer[..count]),
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if cancelled.load(Ordering::Relaxed) || Instant::now() >= deadline {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }

    // Without a line feed within the limit, the whole head is the line.
    let line_end = head.iter().position(|byte| *byte == b'\n').unwrap_or(head.len());
    let line = &head[..line_end];

    Some(String::from_utf8_lossy(line).trim_end().to_owned())
}

fn parse_callback(request_line: &str) -> CallbackRequest {
    let mut parts = request_line.split_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return CallbackRequest::Other;
    };

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/callback" {
        return CallbackRequest::Other;
    }

    let mut code = None;
    let mut state = None;
    let mut error = None;
    for (key, value) in form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            _ => {}
        }
    }

    let state = state.map(AuthorizationState::from_callback);

    match (code, state, error) {
        (_, state, Some(error)) => CallbackRequest::Denied { error, state },
        (Some(code), Some(state), None) => CallbackRequest::Authorized { code: AuthorizationCode::new(code), state },
        _ => CallbackRequest::Malformed,
    }
}

fn respond(mut stream: TcpStream, response: Response) -> io::Result<()> {
    let (status, message) = match response {
        Response::SignedIn => ("200 OK", "Signed in to Spotify. You can close this tab."),
        Response::Failed => ("400 Bad Request", "Spotify sign-in failed. The application that started it has details."),
        Response::WrongState => ("400 Bad Request", "This callback belongs to a different sign-in attempt."),
        Response::Malformed => ("400 Bad Request", "The callback is incomplete."),
        Response::NotFound => ("404 Not Found", "Not found."),
    };

    let body =
        format!("<!doctype html><html><head><title>Spotify sign-in</title></head><body><p>{message}</p></body></html>");
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );

    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parsed request with its state, which Debug redacts.
    fn describe(request: &CallbackRequest) -> String {
        match request {
            CallbackRequest::Authorized { state, .. } => format!("Authorized state={}", state.as_str()),
            CallbackRequest::Denied { error, state } => {
                format!("Denied error={error} state={:?}", state.as_ref().map(AuthorizationState::as_str))
            }
            CallbackRequest::Malformed => "Malformed".to_owned(),
            CallbackRequest::Other => "Other".to_owned(),
        }
    }

    #[test]
    fn callback_requests() {
        let requests = [
            "GET /callback?code=AQB-fixture-code&state=c3RhdGU HTTP/1.1",
            "GET /callback?error=access_denied&state=c3RhdGU HTTP/1.1",
            "GET /callback?error=access_denied HTTP/1.1",
            "GET /callback?state=c3RhdGU HTTP/1.1",
            "GET /callback?code=AQB-fixture-code HTTP/1.1",
            "GET /favicon.ico HTTP/1.1",
            "POST /callback?code=AQB-fixture-code&state=c3RhdGU HTTP/1.1",
        ];
        let parsed: Vec<(&str, String)> =
            requests.into_iter().map(|request| (request, describe(&parse_callback(request)))).collect();

        insta::assert_debug_snapshot!(parsed);
    }

    #[test]
    fn authorization_code_and_state_are_redacted() {
        let request = parse_callback("GET /callback?code=AQB-fixture-code&state=c3RhdGU HTTP/1.1");
        let debug = format!("{request:?}");

        assert!(!debug.contains("AQB-fixture-code"));
        assert!(!debug.contains("c3RhdGU"));
    }

    /// Binds the fixed callback port, so it does not run by default.
    #[test]
    #[ignore = "binds 127.0.0.1:8888"]
    fn start_offers_s256_challenge_and_finish_honors_cancel() {
        let sign_in = SignIn::start(ClientId::parse("0123456789abcdef0123456789abcdef").unwrap()).unwrap();
        let challenge = sign_in.verifier.challenge();
        println!("{}", sign_in.authorize_url());

        assert!(sign_in.authorize_url().contains("code_challenge_method=S256"));
        assert!(sign_in.authorize_url().contains(&format!("code_challenge={}", challenge.as_str())));

        let cancelled = AtomicBool::new(false);
        let started = Instant::now();
        let (result, wrong_state_response) = thread::scope(|scope| {
            let waiter = scope.spawn(|| sign_in.finish(Duration::from_secs(30), &cancelled));

            // Callbacks of other attempts are answered and do not end this one.
            let mut responses = String::new();
            for request in
                ["GET /callback?code=x&state=other HTTP/1.1\r\n\r\n", "GET /callback?error=x HTTP/1.1\r\n\r\n"]
            {
                let mut stream = TcpStream::connect(SignIn::ADDRESS).unwrap();
                stream.write_all(request.as_bytes()).unwrap();
                stream.read_to_string(&mut responses).unwrap();
            }

            thread::sleep(Duration::from_millis(300));
            cancelled.store(true, Ordering::Relaxed);
            (waiter.join().unwrap(), responses)
        });

        assert_eq!(wrong_state_response.matches("HTTP/1.1 400 Bad Request").count(), 2);
        assert!(matches!(result, Err(SignInError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

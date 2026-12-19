//! Signs in to Spotify and stores the session in the file the OBS plugin reads.
//!
//! `spotify-sign-in [--session PATH] [--client-id ID] [--check]`
//!
//! The client ID comes from `--client-id`, else from a `CLIENT_ID=` line on
//! piped stdin. `--check` prints what the stored session reports as playing.

use std::io;
use std::io::IsTerminal;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use spotify_api::ApiError;
use spotify_api::Client;
use spotify_api::ClientId;
use spotify_api::SessionFile;
use spotify_api::SessionFileError;
use spotify_api::SignIn;
use spotify_api::SignInError;
use spotify_api::browser;
use spotify_api::default_session_path;

const USAGE: &str = "usage: spotify-sign-in [--session PATH] [--client-id ID] [--check]";

struct Arguments {
    session: Option<PathBuf>,
    client_id: Option<String>,
    check: bool,
}

impl Arguments {
    fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Self, CommandError> {
        let mut parsed = Self { session: None, client_id: None, check: false };
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--check" => parsed.check = true,
                "--session" => {
                    let path = arguments.next().ok_or(CommandError::MissingValue { option: "--session" })?;
                    parsed.session = Some(PathBuf::from(path));
                }
                "--client-id" => {
                    let id = arguments.next().ok_or(CommandError::MissingValue { option: "--client-id" })?;
                    parsed.client_id = Some(id);
                }
                _ => return Err(CommandError::UnknownArgument { argument }),
            }
        }

        Ok(parsed)
    }
}

#[derive(Debug, thiserror::Error)]
enum CommandError {
    #[error("unknown argument {argument}; {USAGE}")]
    UnknownArgument { argument: String },

    #[error("{option} needs a value; {USAGE}")]
    MissingValue { option: &'static str },

    #[error("the default session path is unknown because the home directory variable is unset; pass --session PATH")]
    NoSessionPath,

    #[error("reading stdin: {source}")]
    Stdin { source: io::Error },

    #[error("no client ID; pass --client-id ID or pipe a CLIENT_ID= line on stdin")]
    NoClientId,

    #[error("the client ID must be ASCII letters and digits")]
    InvalidClientId,

    #[error("no Spotify session at {}; run spotify-sign-in to sign in", .path.display())]
    NoSession { path: PathBuf },

    #[error("{source}")]
    SessionFile { source: SessionFileError },

    #[error("{source}")]
    SignIn { source: SignInError },

    #[error("{source}")]
    Api { source: ApiError },
}

/// The value of the first `CLIENT_ID=` line. Other keys are ignored.
fn client_id_from_lines(input: &str) -> Option<&str> {
    input
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, value)| key.trim() == "CLIENT_ID" && !value.trim().is_empty())
        .map(|(_, value)| value.trim())
}

fn client_id(argument: Option<String>) -> Result<ClientId, CommandError> {
    let text = match argument {
        Some(text) => text,
        None => {
            let stdin = io::stdin();
            if stdin.is_terminal() {
                return Err(CommandError::NoClientId);
            }

            let mut input = String::new();
            stdin.lock().read_to_string(&mut input).map_err(|source| CommandError::Stdin { source })?;
            client_id_from_lines(&input).ok_or(CommandError::NoClientId)?.to_owned()
        }
    };

    ClientId::parse(&text).ok_or(CommandError::InvalidClientId)
}

fn sign_in(session_file: &SessionFile, client_id: ClientId) -> Result<(), CommandError> {
    const CALLBACK_TIMEOUT: Duration = Duration::from_secs(5 * 60);

    let sign_in = SignIn::start(client_id).map_err(|source| CommandError::SignIn { source })?;

    println!("Open this URL to sign in to Spotify:\n{}", sign_in.authorize_url());
    let browser = match browser::open(sign_in.authorize_url()) {
        Ok(child) => Some(child),
        Err(error) => {
            eprintln!("opening the browser: {error}; open the URL manually");
            None
        }
    };

    println!("Waiting for the browser to return to {}", spotify_api::REDIRECT_URI);
    let never_cancelled = AtomicBool::new(false);
    let result = sign_in.finish(CALLBACK_TIMEOUT, &never_cancelled);

    if let Some(mut child) = browser {
        // The URL handler has done its work; its exit status changes nothing.
        let _ = child.wait();
    }

    let session = result.map_err(|source| CommandError::SignIn { source })?;

    session_file.store(&session).map_err(|source| CommandError::SessionFile { source })?;
    println!("Signed in. The session is stored in {}", session_file.path().display());

    Ok(())
}

fn check(session_file: SessionFile) -> Result<(), CommandError> {
    // The overlay draws art at up to about 600 device pixels.
    const ART_EDGE: u32 = 600;

    let session = session_file
        .load()
        .map_err(|source| CommandError::SessionFile { source })?
        .ok_or_else(|| CommandError::NoSession { path: session_file.path().to_owned() })?;

    let mut client = Client::new(session, Box::new(session_file));
    let playback = client.currently_playing().map_err(|source| CommandError::Api { source })?;
    if let Some(error) = client.take_store_error() {
        eprintln!(
            "spotify-sign-in: {error}; the refreshed session is not saved, so the next run may need a new sign-in"
        );
    }

    let Some(playback) = playback else {
        println!("Nothing is playing.");
        return Ok(());
    };

    let item = &playback.item;
    let state = if playback.is_playing { "playing" } else { "paused" };
    let album = item.album.as_deref().unwrap_or("(none)");
    let year = item.release_year.map_or_else(|| "(unknown)".to_owned(), |year| year.to_string());
    let image = item.best_image(ART_EDGE).map_or("(none)", |image| image.url.as_str());
    let progress = playback.progress.map_or_else(|| "unknown".to_owned(), format_time);

    println!("Title:    {}", item.title);
    println!("Artists:  {}", item.artists.join(", "));
    println!("Album:    {album}");
    println!("Year:     {year}");
    println!("Progress: {progress} / {}", format_time(item.duration));
    println!("State:    {state}");
    println!("Image:    {image}");

    Ok(())
}

fn format_time(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);

    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

fn run() -> Result<(), CommandError> {
    let arguments = Arguments::parse(std::env::args().skip(1))?;

    let path = arguments.session.or_else(default_session_path).ok_or(CommandError::NoSessionPath)?;
    let session_file = SessionFile::new(path);

    if arguments.check { check(session_file) } else { sign_in(&session_file, client_id(arguments.client_id)?) }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("spotify-sign-in: {error}");
            ExitCode::FAILURE
        }
    }
}

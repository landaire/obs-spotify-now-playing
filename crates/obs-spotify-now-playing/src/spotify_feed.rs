use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::Weak;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;

use now_playing_card::Artwork;
use now_playing_card::Playback;
use now_playing_card::Track;
use now_playing_card::TrackId;
use spotify_api::ApiError;
use spotify_api::Client;
use spotify_api::ClientId;
use spotify_api::Item;
use spotify_api::SessionFile;
use spotify_api::SignIn;
use spotify_api::SignInError;

use crate::error::ArtworkFailure;
use crate::error::ConnectError;
use crate::error::SignInFailure;
use crate::feed::Account;
use crate::feed::Feed;
use crate::feed::FeedProvider;
use crate::feed::FeedState;
use crate::feed::FeedStatus;
use crate::module;

/// The feed that every source in the process shares, while any holds it.
static CURRENT: Mutex<Weak<SpotifyFeed>> = Mutex::new(Weak::new());

/// The threads the feeds started that may still run. They run this
/// module's code, so they must finish before libobs unloads it.
static THREADS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Polls Spotify for the signed-in user's playback.
pub struct SpotifyFeedProvider;

impl FeedProvider for SpotifyFeedProvider {
    fn acquire() -> Arc<dyn Feed> {
        let mut current = lock(&CURRENT);
        if let Some(feed) = current.upgrade() {
            return feed;
        }

        let feed = Arc::new(SpotifyFeed::start(module::config_path(c"session.json")));
        *current = Arc::downgrade(&feed);

        feed
    }
}

struct SpotifyFeed {
    shared: Arc<Shared>,
}

impl SpotifyFeed {
    fn start(session_path: Option<PathBuf>) -> Self {
        let shared = Arc::new(Shared {
            session_path,
            state: Mutex::new(FeedState { playback: None, status: FeedStatus::Starting }),
            control: Mutex::new(Control { stopped: false, reconnect: false }),
            wake: Condvar::new(),
            signing_in: AtomicBool::new(false),
            sign_in_cancelled: AtomicBool::new(false),
        });

        let thread_shared = Arc::clone(&shared);
        if let Err(error) = spawn("spotify-now-playing", move || poll_until_stopped(&thread_shared)) {
            shared.publish(FeedStatus::Failed { message: format!("could not start polling: {error}") }, None);
        }

        Self { shared }
    }
}

impl Feed for SpotifyFeed {
    fn state(&self) -> FeedState {
        lock(&self.shared.state).clone()
    }

    fn account(&self) -> Option<&dyn Account> {
        Some(self)
    }
}

impl Account for SpotifyFeed {
    fn sign_in(&self, client_id: ClientId) {
        if self.shared.signing_in.swap(true, Ordering::AcqRel) {
            return;
        }
        self.shared.sign_in_cancelled.store(false, Ordering::Release);

        // The poller lets go of the old session while the user signs in, so
        // it cannot refresh it over the new one.
        self.shared.request_reconnect();
        self.shared.publish_status(FeedStatus::SigningIn);

        let shared = Arc::clone(&self.shared);
        let spawned = spawn("spotify-sign-in", move || {
            let result = sign_in(&shared, client_id);
            shared.signing_in.store(false, Ordering::Release);
            match result {
                Ok(()) => {}
                // Signed out or stopped; the poller reports the state.
                Err(SignInFailure::SignIn { source: SignInError::Cancelled }) => {}
                Err(error) => {
                    let message = format!("sign-in failed: {error}");
                    module::log_warning(&message);
                    shared.publish_status(FeedStatus::Failed { message });
                }
            }
            shared.request_reconnect();
        });
        if let Err(error) = spawned {
            self.shared.signing_in.store(false, Ordering::Release);
            self.shared.publish_status(FeedStatus::Failed { message: format!("could not start the sign-in: {error}") });
        }
    }

    fn sign_out(&self) {
        self.shared.sign_in_cancelled.store(true, Ordering::Release);

        let deleted = match &self.shared.session_path {
            Some(path) => {
                SessionFile::new(path.clone()).delete().map_err(|source| ConnectError::SessionFile { source })
            }
            None => Err(ConnectError::NoConfigFolder),
        };
        if let Err(error) = deleted {
            let message = format!("sign-out failed: {error}");
            module::log_warning(&message);
            self.shared.publish_status(FeedStatus::Failed { message });
            return;
        }

        self.shared.request_reconnect();
    }
}

impl Drop for SpotifyFeed {
    fn drop(&mut self) {
        self.shared.sign_in_cancelled.store(true, Ordering::Release);
        lock(&self.shared.control).stopped = true;
        self.shared.wake.notify_all();
    }
}

struct Shared {
    /// Where the session is stored. `None` when OBS has no config folder
    /// for the plugin.
    session_path: Option<PathBuf>,
    state: Mutex<FeedState>,
    control: Mutex<Control>,
    /// Signalled when `control` changes.
    wake: Condvar,
    /// While set, the poller holds no session and leaves the status to the
    /// sign-in.
    signing_in: AtomicBool,
    /// Stops a sign-in that waits for the browser.
    sign_in_cancelled: AtomicBool,
}

impl Shared {
    fn publish(&self, status: FeedStatus, playback: Option<Playback>) {
        let mut state = lock(&self.state);
        if state.status != status {
            module::log_info(&status.description());
        }

        *state = FeedState { playback, status };
    }

    /// Changes the status and keeps the playback.
    fn publish_status(&self, status: FeedStatus) {
        let playback = lock(&self.state).playback.clone();

        self.publish(status, playback);
    }

    /// Publishes what the poller saw. A sign-in under way, or the failure
    /// it ended with, stays in the status until the poller connects.
    fn publish_poll(&self, status: FeedStatus, playback: Option<Playback>) {
        let status = {
            let state = lock(&self.state);
            let keep = match (&state.status, &status) {
                (FeedStatus::SigningIn, _) => self.signing_in.load(Ordering::Acquire),
                (FeedStatus::Failed { .. }, FeedStatus::SignInRequired) => true,
                _ => false,
            };
            if keep { state.status.clone() } else { status }
        };

        self.publish(status, playback);
    }

    /// Makes the polling thread drop its client and read the session again.
    fn request_reconnect(&self) {
        lock(&self.control).reconnect = true;
        self.wake.notify_all();
    }

    fn take_reconnect(&self) -> bool {
        std::mem::take(&mut lock(&self.control).reconnect)
    }

    /// Waits for `delay`, a reconnect request, or the feed to stop. Returns
    /// whether it stopped.
    fn wait(&self, delay: Duration) -> bool {
        let control = lock(&self.control);
        let (control, _) = self
            .wake
            .wait_timeout_while(control, delay, |control| !control.stopped && !control.reconnect)
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        control.stopped
    }
}

struct Control {
    stopped: bool,
    reconnect: bool,
}

/// The polling loop's state between requests.
struct Poller {
    client: Option<Client>,
    tracks: TrackCache,
    request_failures: u32,
}

impl Poller {
    fn new() -> Self {
        Self { client: None, tracks: TrackCache::new(), request_failures: 0 }
    }

    /// Requests the playback once, publishes it, and returns the delay
    /// before the next request.
    fn poll(&mut self, shared: &Shared) -> Duration {
        const SIGNED_OUT_RETRY: Duration = Duration::from_secs(15);
        // Transient failures keep the last playback, so the overlay does
        // not flicker out for a single dropped request.
        const FAILURES_BEFORE_CLEARING: u32 = 3;

        if shared.take_reconnect() {
            self.client = None;
            self.tracks = TrackCache::new();
        }
        if shared.signing_in.load(Ordering::Acquire) {
            // The sign-in requests a reconnect when it ends.
            return SIGNED_OUT_RETRY;
        }

        let client = match self.client.take() {
            Some(client) => client,
            None => match connect(shared.session_path.as_deref()) {
                Ok(client) => client,
                Err(ConnectError::SignedOut) => {
                    shared.publish_poll(FeedStatus::SignInRequired, None);
                    return SIGNED_OUT_RETRY;
                }
                Err(error) => {
                    shared.publish_poll(FeedStatus::Failed { message: error.to_string() }, None);
                    return SIGNED_OUT_RETRY;
                }
            },
        };
        let client = self.client.insert(client);

        let result = client.currently_playing();
        if let Some(error) = client.take_store_error() {
            module::log_warning(&format!("the refreshed Spotify session was not saved: {error}"));
        }

        let error = match result {
            Ok(Some(playback)) => {
                self.request_failures = 0;
                let track = self.tracks.track_for(client, &playback.item);
                let delay = spotify_api::poll::next_delay(Some(&playback));
                let playback = Playback {
                    track,
                    playing: playback.is_playing,
                    progress: playback.progress,
                    observed_at: Instant::now(),
                };
                shared.publish_poll(FeedStatus::Connected, Some(playback));
                return delay;
            }
            Ok(None) => {
                self.request_failures = 0;
                shared.publish_poll(FeedStatus::Connected, None);
                return spotify_api::poll::next_delay(None);
            }
            Err(error) => error,
        };

        match error {
            ApiError::RateLimited { retry_after } => retry_after,
            ApiError::SignInRequired => {
                self.client = None;
                self.tracks = TrackCache::new();
                shared.publish_poll(FeedStatus::SignInRequired, None);
                SIGNED_OUT_RETRY
            }
            error => {
                self.request_failures += 1;
                let status = FeedStatus::Failed { message: error.to_string() };
                let playback = if self.request_failures < FAILURES_BEFORE_CLEARING {
                    lock(&shared.state).playback.clone()
                } else {
                    None
                };
                shared.publish_poll(status, playback);
                backoff(self.request_failures)
            }
        }
    }
}

/// The track of the current item, with its decoded album art.
struct TrackCache {
    track: Option<Arc<Track>>,
    /// Failed album art downloads of the current item.
    artwork_failures: u32,
}

impl TrackCache {
    fn new() -> Self {
        Self { track: None, artwork_failures: 0 }
    }

    /// The track for `item`, reusing the current one while the item stays
    /// the same. Downloads and decodes the album art of a new item, and
    /// retries a failed download on later polls.
    fn track_for(&mut self, client: &Client, item: &Item) -> Arc<Track> {
        // Spotify serves 64, 300 and 640 px art. The Tile layout draws its
        // art at 536 px at the default render scale.
        const ARTWORK_MIN_EDGE: u32 = 600;
        const ARTWORK_ATTEMPTS: u32 = 3;

        let id = TrackId(item.id.as_str().to_owned());
        let image = item.best_image(ARTWORK_MIN_EDGE);
        if let Some(track) = &self.track
            && track.id == id
        {
            let retry = track.artwork.is_none() && image.is_some() && self.artwork_failures < ARTWORK_ATTEMPTS;
            if !retry {
                return Arc::clone(track);
            }
        } else {
            self.artwork_failures = 0;
        }

        let artwork = image.and_then(|image| match fetch_artwork(client, image) {
            Ok(artwork) => Some(Arc::new(artwork)),
            Err(error) => {
                self.artwork_failures += 1;
                module::log_warning(&format!("album art for \"{}\": {error}", item.title));
                None
            }
        });

        let track = Arc::new(Track {
            id,
            title: item.title.clone(),
            artists: item.artists.clone(),
            album: item.album.clone(),
            release_year: item.release_year,
            duration: item.duration,
            artwork,
        });
        self.track = Some(Arc::clone(&track));

        track
    }
}

pub(crate) fn join_threads() {
    let threads = std::mem::take(&mut *lock(&THREADS));
    for thread in threads {
        // A panicked thread has nothing left to clean up.
        let _ = thread.join();
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    let thread = std::thread::Builder::new().name(name.to_owned()).spawn(body)?;

    let mut threads = lock(&THREADS);
    threads.retain(|thread| !thread.is_finished());
    threads.push(thread);

    Ok(())
}

fn poll_until_stopped(shared: &Shared) {
    const PANIC_RETRY: Duration = Duration::from_secs(30);

    let mut poller = Poller::new();

    loop {
        // A panic would end the thread and freeze every overlay, so it is
        // reported and the poller starts over.
        let delay = match std::panic::catch_unwind(AssertUnwindSafe(|| poller.poll(shared))) {
            Ok(delay) => delay,
            Err(_) => {
                module::log_warning("the Spotify poller panicked; starting over");
                poller = Poller::new();
                shared.publish(FeedStatus::Failed { message: "internal error; see the OBS log".to_owned() }, None);
                PANIC_RETRY
            }
        };
        if shared.wait(delay) {
            return;
        }
    }
}

/// Signs in through the browser and stores the session for the polling
/// thread to pick up.
fn sign_in(shared: &Shared, client_id: ClientId) -> Result<(), SignInFailure> {
    const APPROVAL_TIMEOUT: Duration = Duration::from_secs(5 * 60);

    let path = shared.session_path.clone().ok_or(SignInFailure::NoConfigFolder)?;
    let sign_in = SignIn::start(client_id)?;

    let mut browser = match spotify_api::browser::open(sign_in.authorize_url()) {
        Ok(child) => Some(child),
        Err(error) => {
            module::log_warning(&format!(
                "could not open a browser ({error}); open {} yourself",
                sign_in.authorize_url()
            ));
            None
        }
    };
    let session = sign_in.finish(APPROVAL_TIMEOUT, &shared.sign_in_cancelled);
    if let Some(browser) = &mut browser {
        reap(browser);
    }
    SessionFile::new(path).store(&session?)?;

    Ok(())
}

/// Collects the exit status of the program that opened the browser, if it
/// has exited. One that is still running is left to the system.
fn reap(child: &mut Child) {
    if let Err(error) = child.try_wait() {
        module::log_warning(&format!("checking the browser launcher: {error}"));
    }
}

fn fetch_artwork(client: &Client, image: &spotify_api::Image) -> Result<Artwork, ArtworkFailure> {
    let bytes = client.fetch_image(&image.url)?;

    Ok(Artwork::decode(&bytes)?)
}

fn connect(session_path: Option<&Path>) -> Result<Client, ConnectError> {
    let path = session_path.ok_or(ConnectError::NoConfigFolder)?;
    let file = SessionFile::new(path.to_owned());
    let session = file.load().map_err(|source| ConnectError::SessionFile { source })?.ok_or(ConnectError::SignedOut)?;

    Ok(Client::new(session, Box::new(file)))
}

/// 2, 4, 8 ... seconds, at most a minute.
fn backoff(failures: u32) -> Duration {
    Duration::from_secs(2u64.saturating_pow(failures).min(60))
}

/// The values behind these locks are replaced whole, so a panic on the
/// polling thread while one was held cannot leave it half-written.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

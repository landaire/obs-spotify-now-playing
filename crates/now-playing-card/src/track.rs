use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use crate::artwork::Artwork;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TrackId(pub String);

#[derive(Clone, Debug)]
pub struct Track {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub release_year: Option<u16>,
    pub duration: Duration,
    pub artwork: Option<Arc<Artwork>>,
}

#[derive(Clone, Debug)]
pub struct Playback {
    pub track: Arc<Track>,
    pub playing: bool,

    /// Position at `observed_at`. None when Spotify does not report one.
    pub progress: Option<Duration>,
    pub observed_at: Instant,
}

/// Position within a track, extrapolated while playing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ProgressClock {
    pub progress: Option<Duration>,
    pub observed_at: Instant,
    pub playing: bool,
    pub duration: Duration,
}

impl ProgressClock {
    pub fn from_playback(playback: &Playback) -> ProgressClock {
        ProgressClock {
            progress: playback.progress,
            observed_at: playback.observed_at,
            playing: playback.playing,
            duration: playback.track.duration,
        }
    }

    pub fn at(&self, now: Instant) -> Option<Duration> {
        let progress = self.progress?;
        let elapsed = if self.playing { now.saturating_duration_since(self.observed_at) } else { Duration::ZERO };

        Some((progress + elapsed).min(self.duration))
    }

    /// The clock stopped at its position at `now`.
    pub fn frozen(&self, now: Instant) -> ProgressClock {
        ProgressClock { progress: self.at(now), observed_at: now, playing: false, duration: self.duration }
    }

    /// Played fraction of the track at `position`, 0.0 to 1.0.
    pub fn fraction(&self, position: Duration) -> f32 {
        // A zero-length track has no played part to show.
        if self.duration.is_zero() {
            return 0.0;
        }

        (position.as_secs_f64() / self.duration.as_secs_f64()) as f32
    }
}

/// `m:ss`, or `h:mm:ss` from one hour, with seconds truncated.
pub fn format_clock(time: Duration) -> String {
    let total = time.as_secs();
    let hours = total / 3600;
    let minutes = total / 60 % 60;
    let seconds = total % 60;

    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_format_boundaries() {
        let cases = [
            (Duration::ZERO, "0:00"),
            (Duration::from_millis(59_999), "0:59"),
            (Duration::from_secs(60), "1:00"),
            (Duration::from_secs(10 * 60 + 5), "10:05"),
            (Duration::from_secs(3599), "59:59"),
            (Duration::from_secs(3600), "1:00:00"),
            (Duration::from_secs(3600 + 61), "1:01:01"),
        ];
        for (time, expected) in cases {
            assert_eq!(format_clock(time), expected);
        }
    }

    #[test]
    fn progress_extrapolates_while_playing_and_clamps() {
        let start = Instant::now();
        let clock = ProgressClock {
            progress: Some(Duration::from_secs(100)),
            observed_at: start,
            playing: true,
            duration: Duration::from_secs(101),
        };

        assert_eq!(clock.at(start + Duration::from_millis(500)), Some(Duration::from_millis(100_500)));
        assert_eq!(clock.at(start + Duration::from_secs(5)), Some(Duration::from_secs(101)));
        assert_eq!(ProgressClock { playing: false, ..clock }.at(start + Duration::from_secs(5)), clock.progress);
    }

    #[test]
    fn unknown_progress_stays_unknown() {
        let start = Instant::now();
        let clock =
            ProgressClock { progress: None, observed_at: start, playing: true, duration: Duration::from_secs(101) };

        assert_eq!(clock.at(start + Duration::from_secs(5)), None);
        assert_eq!(clock.frozen(start + Duration::from_secs(5)).progress, None);
    }
}

//! Request pacing for the currently-playing endpoint.

use std::time::Duration;

use crate::playback::Playback;

/// Delay before the next currently-playing request.
///
/// Playing: 2 s, but 250 ms after the expected end of the item when that is
/// sooner (at least 500 ms); 2 s when the position is unknown. Paused: 1 s,
/// so a resume shows quickly. Nothing playing: 5 s.
pub fn next_delay(state: Option<&Playback>) -> Duration {
    const PLAYING: Duration = Duration::from_secs(2);
    const PAUSED: Duration = Duration::from_secs(1);
    const IDLE: Duration = Duration::from_secs(5);
    const AFTER_END: Duration = Duration::from_millis(250);
    const MINIMUM: Duration = Duration::from_millis(500);

    let Some(playback) = state else {
        return IDLE;
    };

    if !playback.is_playing {
        return PAUSED;
    }

    let Some(progress) = playback.progress else {
        return PLAYING;
    };

    let remaining = playback.item.duration.saturating_sub(progress);

    (remaining + AFTER_END).clamp(MINIMUM, PLAYING)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::parse_currently_playing;

    fn playback(is_playing: bool, remaining: Duration) -> Playback {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/currently_playing_track.json");
        let mut playback = parse_currently_playing(&std::fs::read(path).unwrap()).unwrap().unwrap();
        playback.is_playing = is_playing;
        playback.progress = Some(playback.item.duration - remaining);
        playback
    }

    #[test]
    fn nothing_playing() {
        assert_eq!(next_delay(None), Duration::from_secs(5));
    }

    #[test]
    fn paused_ignores_track_end() {
        assert_eq!(next_delay(Some(&playback(false, Duration::from_millis(100)))), Duration::from_secs(1));
        assert_eq!(next_delay(Some(&playback(false, Duration::from_secs(60)))), Duration::from_secs(1));
    }

    #[test]
    fn playing_boundaries() {
        let cases = [
            (Duration::from_secs(60), Duration::from_secs(2)),
            (Duration::from_millis(1750), Duration::from_secs(2)),
            (Duration::from_millis(1749), Duration::from_millis(1999)),
            (Duration::from_secs(1), Duration::from_millis(1250)),
            (Duration::from_millis(250), Duration::from_millis(500)),
            (Duration::from_millis(251), Duration::from_millis(501)),
            (Duration::ZERO, Duration::from_millis(500)),
        ];

        for (remaining, expected) in cases {
            assert_eq!(next_delay(Some(&playback(true, remaining))), expected, "remaining {remaining:?}");
        }
    }

    #[test]
    fn playing_past_reported_duration() {
        let mut overrun = playback(true, Duration::ZERO);
        overrun.progress = Some(overrun.item.duration + Duration::from_secs(3));

        assert_eq!(next_delay(Some(&overrun)), Duration::from_millis(500));
    }

    #[test]
    fn playing_with_unknown_progress() {
        let mut unknown = playback(true, Duration::ZERO);
        unknown.progress = None;

        assert_eq!(next_delay(Some(&unknown)), Duration::from_secs(2));
    }
}

use std::time::Instant;

/// Audio quieter than this counts as silence, whatever the boost.
pub(crate) const GATE_DB: f32 = -70.0;

/// Level the reference is boosted toward: a loud master's RMS.
const TARGET_DB: f32 = -12.0;

/// Largest boost of quiet input.
const MAX_BOOST_DB: f32 = 36.0;

/// How fast the reference falls after loud audio, in dB per second.
const FALL_DB_PER_SECOND: f32 = 4.0;

/// Recent peak RMS level of the input: rises at once and falls slowly, so
/// quiet sources such as a lowered fader still fill the visualizer.
pub(crate) struct LevelReference {
    /// Reference level in dBFS and when it was last updated. None before the
    /// first audio above the gate.
    level: Option<ReferenceLevel>,
}

#[derive(Clone, Copy, Debug)]
struct ReferenceLevel {
    decibels: f32,
    at: Instant,
}

impl LevelReference {
    pub fn new() -> LevelReference {
        LevelReference { level: None }
    }

    /// Takes the RMS level of the newest audio, in dBFS relative to a full
    /// scale sine, and returns the power gain to apply, or None when the
    /// audio is below the gate.
    pub fn update(&mut self, now: Instant, decibels: f32) -> Option<f32> {
        if decibels < GATE_DB {
            return None;
        }

        let reference = match self.level {
            Some(level) => {
                let fallen =
                    level.decibels - FALL_DB_PER_SECOND * now.saturating_duration_since(level.at).as_secs_f32();
                decibels.max(fallen)
            }
            None => decibels,
        };
        self.level = Some(ReferenceLevel { decibels: reference, at: now });

        let boost = (TARGET_DB - reference).clamp(0.0, MAX_BOOST_DB);

        Some(10f32.powf(boost / 10.0))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn boosts_quiet_input_up_to_the_limit() {
        let start = Instant::now();

        let gain = LevelReference::new().update(start, -40.0).expect("above the gate");
        assert!((10.0 * gain.log10() - 28.0).abs() < 1e-3);

        let gain = LevelReference::new().update(start, -65.0).expect("above the gate");
        assert!((10.0 * gain.log10() - MAX_BOOST_DB).abs() < 1e-3);

        assert_eq!(LevelReference::new().update(start, -6.0), Some(1.0));
        assert_eq!(LevelReference::new().update(start, -80.0), None);
    }

    #[test]
    fn rises_at_once_and_falls_slowly() {
        let start = Instant::now();
        let mut reference = LevelReference::new();
        reference.update(start, -40.0);

        // A loud passage takes the boost away immediately.
        assert_eq!(reference.update(start + Duration::from_millis(10), -6.0), Some(1.0));

        // Quiet again: the reference falls 4 dB per second from the loud
        // level instead of jumping to the quiet one.
        let gain = reference.update(start + Duration::from_millis(1010), -40.0).expect("above the gate");
        assert!(10.0 * gain.log10() < 1e-3);
        let gain = reference.update(start + Duration::from_millis(5010), -40.0).expect("above the gate");
        assert!((10.0 * gain.log10() - 14.0).abs() < 0.1);
    }
}

use std::num::NonZeroU32;

/// Samples per second of one channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SampleRate(NonZeroU32);

impl SampleRate {
    pub fn new(hertz: u32) -> Option<SampleRate> {
        NonZeroU32::new(hertz).map(SampleRate)
    }

    pub fn get(self) -> u32 {
        self.0.get()
    }

    pub(crate) fn hertz(self) -> f32 {
        self.0.get() as f32
    }
}

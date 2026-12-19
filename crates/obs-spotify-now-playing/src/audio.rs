//! Audio from an OBS source, for the visualizer.

use std::ffi::CStr;
use std::ffi::CString;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Instant;

use audio_analysis::Analysis;
use audio_analysis::Analyzer;
use audio_analysis::SampleQueue;
use audio_analysis::SampleRate;
use now_playing_card::VisualizerFrame;
use obs_sys::obs_source_t;
use obs_sys::obs_weak_source_t;

/// About a third of a second at 48 kHz; more than a frame's worth even when
/// the graphics thread stalls.
const QUEUE_CAPACITY: usize = 16_384;

/// The audio source a now playing source listens to, and its analysis.
pub(crate) struct AudioInput {
    /// The source's name as the settings store it.
    name: String,
    /// The format the analyzer and the tap were made for.
    format: AudioFormat,
    /// `None` until a source with that name exists.
    tap: Option<AudioTap>,
    analyzer: Analyzer,
    analysis: Analysis,
    frame: VisualizerFrame,
    /// When attaching was last tried, so a missing source is looked up again
    /// now and then rather than every frame.
    last_attempt: Option<Instant>,
}

impl AudioInput {
    /// Listens to the source named `name`, or waits for it to appear.
    /// Returns `None` when OBS reports no audio format.
    pub(crate) fn new(name: String) -> Option<Self> {
        let format = AudioFormat::current()?;

        Some(Self {
            name,
            format,
            tap: None,
            analyzer: Analyzer::new(format.sample_rate),
            analysis: Analysis::new(),
            frame: VisualizerFrame::default(),
            last_attempt: None,
        })
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Analyzes the audio received since the previous frame.
    pub(crate) fn frame(&mut self, now: Instant) -> &VisualizerFrame {
        // Sources load in scene-file order, so the audio source may appear
        // after this one, be created later by the user, or be removed and
        // made again.
        const RETRY: std::time::Duration = std::time::Duration::from_secs(2);

        // OBS can reset its audio with another sample rate or speaker layout
        // while no output runs.
        if let Some(format) = AudioFormat::current()
            && format != self.format
        {
            self.format = format;
            self.analyzer = Analyzer::new(format.sample_rate);
            self.tap = None;
            self.last_attempt = None;
        }

        if self.tap.as_ref().is_some_and(AudioTap::expired) {
            self.tap = None;
        }
        let retry = self.last_attempt.is_none_or(|attempt| now.duration_since(attempt) >= RETRY);
        if self.tap.is_none() && retry {
            self.last_attempt = Some(now);
            self.tap = AudioTap::attach(&self.name, self.format.channels);
        }

        if let Some(tap) = &self.tap {
            tap.queue.samples.drain_into(&mut self.analyzer);
        }
        self.analyzer.analyze_into(now, &mut self.analysis);

        self.frame.waveform.clone_from(&self.analysis.waveform);
        self.frame.levels.clone_from(&self.analysis.levels);
        self.frame.loudness = self.analysis.loudness;
        self.frame.history.clone_from(&self.analysis.history);
        self.frame.history_phase = self.analysis.history_phase;

        &self.frame
    }
}

/// Copies the audio of one OBS source into a queue, from the thread that
/// outputs the source's audio, until dropped.
struct AudioTap {
    source: NonNull<obs_weak_source_t>,
    /// The capture callback's parameter. It stays alive until the callback
    /// is removed in `drop`.
    queue: Arc<CaptureQueue>,
}

// The weak reference and the queue may be used from any thread.
unsafe impl Send for AudioTap {}

impl AudioTap {
    /// Whether the source was destroyed, which also dropped the callback.
    fn expired(&self) -> bool {
        // SAFETY: the weak reference was made in `attach`.
        unsafe { obs_sys::obs_weak_source_expired(self.source.as_ptr()) }
    }

    /// Starts listening to the source named `name`, when it exists and
    /// outputs audio.
    fn attach(name: &str, channels: ChannelCount) -> Option<Self> {
        let name = CString::new(name).ok()?;

        // SAFETY: `name` is NUL-terminated; the returned reference is
        // released below.
        let source = NonNull::new(unsafe { obs_sys::obs_get_source_by_name(name.as_ptr()) })?;
        // SAFETY: `source` is a live reference.
        let has_audio =
            unsafe { obs_sys::obs_source_get_output_flags(source.as_ptr()) } & obs_sys::OBS_SOURCE_AUDIO != 0;
        // SAFETY: `source` is a live reference; the weak reference is kept
        // by the tap or released below.
        let weak = NonNull::new(unsafe { obs_sys::obs_source_get_weak_source(source.as_ptr()) });

        let tap = match weak {
            Some(weak) if has_audio => {
                let queue = Arc::new(CaptureQueue { samples: SampleQueue::new(QUEUE_CAPACITY), channels });
                // SAFETY: `source` is live. The parameter points into
                // `queue`, which the tap keeps until it removes the callback.
                unsafe {
                    obs_sys::obs_source_add_audio_capture_callback(
                        source.as_ptr(),
                        Some(captured),
                        Arc::as_ptr(&queue).cast_mut().cast(),
                    )
                };
                Some(Self { source: weak, queue })
            }
            Some(weak) => {
                // SAFETY: obtained above and not kept.
                unsafe { obs_sys::obs_weak_source_release(weak.as_ptr()) };
                None
            }
            None => None,
        };

        // SAFETY: obtained from `obs_get_source_by_name` above.
        unsafe { obs_sys::obs_source_release(source.as_ptr()) };

        tap
    }
}

impl Drop for AudioTap {
    fn drop(&mut self) {
        // SAFETY: the weak reference was made in `attach`. Removing the
        // callback waits for a call in progress, so the queue is unused once
        // this returns. A destroyed source has dropped its callbacks already.
        unsafe {
            let source = obs_sys::obs_weak_source_get_source(self.source.as_ptr());
            if !source.is_null() {
                obs_sys::obs_source_remove_audio_capture_callback(
                    source,
                    Some(captured),
                    Arc::as_ptr(&self.queue).cast_mut().cast(),
                );
                obs_sys::obs_source_release(source);
            }
            obs_sys::obs_weak_source_release(self.source.as_ptr());
        }
    }
}

struct CaptureQueue {
    samples: SampleQueue,
    channels: ChannelCount,
}

/// The number of audio channels OBS mixes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChannelCount(usize);

/// The audio format OBS mixes in: planar 32-bit floats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AudioFormat {
    sample_rate: SampleRate,
    channels: ChannelCount,
}

impl AudioFormat {
    fn current() -> Option<Self> {
        let mut info =
            obs_sys::obs_audio_info { samples_per_sec: 0, speakers: obs_sys::speaker_layout::SPEAKERS_UNKNOWN };
        // SAFETY: `info` is a valid output location.
        if !unsafe { obs_sys::obs_get_audio_info(&mut info) } {
            return None;
        }

        Some(Self { sample_rate: SampleRate::new(info.samples_per_sec)?, channels: channel_count(info.speakers)? })
    }
}

/// The OBS audio capture callback.
unsafe extern "C" fn captured(
    param: *mut c_void,
    _source: *mut obs_source_t,
    audio: *const obs_sys::audio_data,
    muted: bool,
) {
    // Muted audio is not heard, so it is not shown.
    if muted || audio.is_null() {
        return;
    }

    // SAFETY: registered in `AudioTap::attach` with a `CaptureQueue` that
    // outlives the registration; libobs passes valid audio data.
    let (queue, audio) = unsafe { (&*param.cast::<CaptureQueue>(), &*audio) };

    // MAX_AV_PLANES in libobs; the binding below fails to compile if it
    // changes.
    const PLANES: usize = 8;
    let data: [*mut u8; PLANES] = audio.data;

    let mut planes: [&[f32]; PLANES] = [&[]; PLANES];
    let channels = queue.channels.0.min(PLANES);
    for (plane, data) in planes.iter_mut().zip(data).take(channels) {
        if data.is_null() {
            return;
        }
        // SAFETY: OBS mixes planar float audio; each plane holds `frames`
        // samples.
        *plane = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), audio.frames as usize) };
    }

    queue.samples.push_planar(&planes[..channels]);
}

fn channel_count(layout: obs_sys::speaker_layout) -> Option<ChannelCount> {
    use obs_sys::speaker_layout;

    let channels = match layout {
        speaker_layout::SPEAKERS_MONO => 1,
        speaker_layout::SPEAKERS_STEREO => 2,
        speaker_layout::SPEAKERS_2POINT1 => 3,
        speaker_layout::SPEAKERS_4POINT0 => 4,
        speaker_layout::SPEAKERS_4POINT1 => 5,
        speaker_layout::SPEAKERS_5POINT1 => 6,
        speaker_layout::SPEAKERS_7POINT1 => 8,
        _ => return None,
    };

    Some(ChannelCount(channels))
}

/// The names of the sources that output audio, for the settings list: the
/// global audio devices first, then the other sources by name.
pub(crate) fn audio_source_names() -> Vec<String> {
    // The desktop and microphone channels that OBS's audio settings set up.
    const GLOBAL_CHANNELS: std::ops::RangeInclusive<u32> = 1..=6;

    let mut names = Vec::new();
    for channel in GLOBAL_CHANNELS {
        // SAFETY: returns a new reference or null; released below.
        let Some(source) = NonNull::new(unsafe { obs_sys::obs_get_output_source(channel) }) else {
            continue;
        };
        // SAFETY: `source` is live.
        if let Some(name) = unsafe { source_name(source) } {
            names.push(name);
        }
        // SAFETY: obtained above.
        unsafe { obs_sys::obs_source_release(source.as_ptr()) };
    }

    let mut others = Vec::new();
    // SAFETY: the callback only reads the source it is given.
    unsafe { obs_sys::obs_enum_sources(Some(collect_audio_source), (&raw mut others).cast()) };
    others.sort();
    for name in others {
        if !names.contains(&name) {
            names.push(name);
        }
    }

    names
}

unsafe extern "C" fn collect_audio_source(param: *mut c_void, source: *mut obs_source_t) -> bool {
    // SAFETY: `param` is the vector `audio_source_names` passed; libobs passes
    // a live source.
    let (names, source) = unsafe { (&mut *param.cast::<Vec<String>>(), source) };
    let Some(source) = NonNull::new(source) else {
        return true;
    };

    // SAFETY: `source` is live for the call.
    let has_audio = unsafe { obs_sys::obs_source_get_output_flags(source.as_ptr()) } & obs_sys::OBS_SOURCE_AUDIO != 0;
    if has_audio && let Some(name) = unsafe { source_name(source) } {
        names.push(name);
    }

    true
}

/// # Safety
/// `source` is live.
unsafe fn source_name(source: NonNull<obs_source_t>) -> Option<String> {
    // SAFETY: forwarded; libobs returns a NUL-terminated name or null.
    let name = unsafe { obs_sys::obs_source_get_name(source.as_ptr()) };
    if name.is_null() {
        return None;
    }

    // SAFETY: checked for null above.
    Some(unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned())
}

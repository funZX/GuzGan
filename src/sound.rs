//! Wooden click played on engine moves.
//!
//! The click is a pre-rendered 16-bit PCM sample embedded in the binary as
//! bytes and resampled once to the audio device's rate when the sound
//! thread starts — no file is read at runtime and no decoder is needed.
//! Identical samples play every time. Playback runs on a dedicated audio
//! thread so device setup and stream callbacks never block the UI. Any
//! initialization or device failure degrades to a silent no-op player
//! instead of failing the app.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{self, Receiver, Sender};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::thread;

#[cfg(not(target_arch = "wasm32"))]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
#[cfg(not(target_arch = "wasm32"))]
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

/// Unit-test output rate (production uses the device's configured rate).
#[cfg(test)]
const DEFAULT_SAMPLE_RATE: u32 = 44_100;
/// Peak amplitude after normalization; headroom below full scale.
const CLICK_PEAK: f32 = 0.8;
/// Sample rate of the embedded PCM click.
const CLICK_PCM_SAMPLE_RATE: u32 = 24_000;
/// Pre-rendered wooden click: 75 ms from the second click of the Pixabay
/// "chess pieces" recording (sound 60890), mono signed 16-bit little-endian
/// PCM at 24 kHz. Embedded at compile time as a byte array.
const CLICK_PCM: &[u8] = include_bytes!("../assets/sound/wood_click.pcm");

/// One playback request handled by the audio thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(not(target_arch = "wasm32"))]
pub enum SoundCommand {
    /// Play the wooden piece-move click once.
    PieceMoved,
}

/// Non-blocking sound handle owned by the GUI. Constructing it with
/// `enabled = false` spawns no thread and leaks no channels.
#[cfg(not(target_arch = "wasm32"))]
pub struct SoundPlayer {
    commands: Option<Sender<SoundCommand>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SoundPlayer {
    /// Create the player. When enabled, a dedicated thread initializes the
    /// default output device; failures log a warning and leave the player
    /// silent without affecting gameplay.
    pub fn new(enabled: bool) -> Self {
        if !enabled {
            return Self { commands: None };
        }
        let (commands, receiver) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("guzgan-sound".to_owned())
            .spawn(move || {
                if let Err(error) = run_audio(receiver) {
                    log::warn!("sound disabled: audio output unavailable: {error}");
                }
            });
        match spawned {
            Ok(_) => Self {
                commands: Some(commands),
            },
            Err(error) => {
                log::warn!("sound disabled: could not start audio thread: {error}");
                Self { commands: None }
            }
        }
    }

    /// Ask the audio thread to play the wooden click. Never blocks; a dead
    /// or disabled backend silently ignores the request.
    pub fn piece_moved(&self) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(SoundCommand::PieceMoved);
        }
    }
}

/// Decode and resample the embedded click to `sample_rate`, normalized to
/// [`CLICK_PEAK`]. Called once when the audio thread starts; the returned
/// buffer is reused verbatim for every playback.
pub fn wooden_click_samples(sample_rate: u32) -> Vec<f32> {
    if sample_rate == 0 {
        return Vec::new();
    }
    let source: Vec<f32> = CLICK_PCM
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| i16::from_le_bytes(*bytes) as f32 / 32_768.0)
        .collect();
    if source.is_empty() {
        return Vec::new();
    }

    let ratio = CLICK_PCM_SAMPLE_RATE as f64 / sample_rate as f64;
    let total = (source.len() as f64 * sample_rate as f64 / CLICK_PCM_SAMPLE_RATE as f64)
        .round()
        .max(1.0) as usize;
    let mut samples = Vec::with_capacity(total);
    for index in 0..total {
        let position = index as f64 * ratio;
        let base = position.floor() as usize;
        let fraction = (position - base as f64) as f32;
        let first = source.get(base).copied().unwrap_or(0.0);
        let second = source.get(base + 1).copied().unwrap_or(first);
        samples.push(first + (second - first) * fraction);
    }

    let peak = samples
        .iter()
        .map(|sample| sample.abs())
        .fold(0.0_f32, f32::max);
    if peak > f32::EPSILON {
        let gain = CLICK_PEAK / peak;
        for sample in &mut samples {
            *sample *= gain;
        }
    }
    samples
}

/// Cursor into the click buffer owned by the audio callback.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[cfg(not(target_arch = "wasm32"))]
struct PlaybackState {
    playing: bool,
    position: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl PlaybackState {
    fn trigger(&mut self) {
        self.playing = true;
        self.position = 0;
    }
}

/// Read the next mono sample for the callback. Returning to silence after
/// one pass keeps every click identical and bounded to the click buffer.
#[cfg(not(target_arch = "wasm32"))]
fn next_sample(click: &[f32], state: &mut PlaybackState) -> f32 {
    if !state.playing || state.position >= click.len() {
        state.playing = false;
        return 0.0;
    }
    let sample = click[state.position];
    state.position += 1;
    if state.position >= click.len() {
        state.playing = false;
    }
    sample
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_output<T>(
    data: &mut [T],
    channels: usize,
    click: &[f32],
    playback: &Mutex<PlaybackState>,
) where
    T: SizedSample + FromSample<f32> + Copy,
{
    let mut state = playback
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for frame in data.chunks_mut(channels) {
        let sample = T::from_sample(next_sample(click, &mut state));
        for output in frame {
            *output = sample;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
type AudioResult<T> = Result<T, Box<dyn std::error::Error>>;

/// Audio-thread body: open the default output stream, keep it alive while
/// handling playback requests, and stop when the GUI drops its sender.
#[cfg(not(target_arch = "wasm32"))]
fn run_audio(receiver: Receiver<SoundCommand>) -> AudioResult<()> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no default output device".to_owned())?;
    let supported = device.default_output_config()?;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let click = Arc::new(wooden_click_samples(config.sample_rate));
    let playback = Arc::new(Mutex::new(PlaybackState::default()));

    let stream = match sample_format {
        SampleFormat::F32 => build_stream::<f32>(
            &device,
            config,
            Arc::clone(&click),
            Arc::clone(&playback),
        )?,
        SampleFormat::I16 => build_stream::<i16>(
            &device,
            config,
            Arc::clone(&click),
            Arc::clone(&playback),
        )?,
        SampleFormat::U16 => build_stream::<u16>(
            &device,
            config,
            Arc::clone(&click),
            Arc::clone(&playback),
        )?,
        other => return Err(format!("unsupported output sample format: {other:?}").into()),
    };
    stream.play()?;

    for command in receiver {
        match command {
            SoundCommand::PieceMoved => {
                let mut state = playback
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.trigger();
            }
        }
    }
    drop(stream);
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    click: Arc<Vec<f32>>,
    playback: Arc<Mutex<PlaybackState>>,
) -> AudioResult<cpal::Stream>
where
    T: SizedSample + FromSample<f32> + Copy + 'static,
{
    let channels = usize::from(config.channels.max(1));
    let stream = device.build_output_stream::<T, _, _>(
        config,
        move |data, _info| fill_output(data, channels, &click, &playback),
        |error| log::warn!("audio stream error: {error}"),
        None,
    )?;
    Ok(stream)
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{AudioBuffer, AudioContext};

    use super::wooden_click_samples;

    struct BrowserAudio {
        context: AudioContext,
        click: AudioBuffer,
    }

    /// Optional Web Audio player. Context creation and resume are deferred
    /// until `activate`, which the app calls directly from its Play gesture.
    pub struct SoundPlayer {
        enabled: bool,
        activation_attempted: bool,
        audio: Option<BrowserAudio>,
    }

    impl SoundPlayer {
        pub fn new(enabled: bool) -> Self {
            Self {
                enabled,
                activation_attempted: false,
                audio: None,
            }
        }

        /// Initialize synchronously during a trusted browser gesture. The
        /// resume call is issued before scheduling any future to observe it.
        pub fn activate(&mut self) {
            if !self.enabled || self.activation_attempted {
                return;
            }
            self.activation_attempted = true;

            let Ok(context) = AudioContext::new() else {
                return;
            };
            if let Ok(resume) = context.resume() {
                spawn_local(async move {
                    // Audio is optional; consume policy/device rejection.
                    let _ = JsFuture::from(resume).await;
                });
            }

            let rate = context.sample_rate().round() as u32;
            let click = wooden_click_samples(rate);
            if click.is_empty() || click.len() > u32::MAX as usize {
                return;
            }
            let Ok(buffer) = context.create_buffer(1, click.len() as u32, rate as f32) else {
                return;
            };
            if buffer.copy_to_channel(&click, 0).is_err() {
                return;
            }

            self.audio = Some(BrowserAudio { context, click: buffer });
        }

        /// Play a fresh one-shot source over the cached context and buffer.
        /// Every Web Audio graph operation is best-effort.
        pub fn piece_moved(&self) {
            if !self.enabled {
                return;
            }
            let Some(audio) = &self.audio else {
                return;
            };
            let Ok(source) = audio.context.create_buffer_source() else {
                return;
            };
            source.set_buffer(Some(&audio.click));
            if source
                .connect_with_audio_node(&audio.context.destination())
                .is_err()
            {
                return;
            }
            let _ = source.start();
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use browser::SoundPlayer;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn wooden_click_is_deterministic_and_bounded() {
        let first = wooden_click_samples(DEFAULT_SAMPLE_RATE);
        let second = wooden_click_samples(DEFAULT_SAMPLE_RATE);

        assert_eq!(first, second, "every playback buffer must be identical");
        assert!(!first.is_empty());
        assert!(first.iter().all(|sample| sample.is_finite()));
        let peak = first
            .iter()
            .map(|sample| sample.abs())
            .fold(0.0_f32, f32::max);
        assert!((peak - CLICK_PEAK).abs() < 1e-6, "peak {peak}");
        assert!(first[0].abs() < 1e-3, "faded onset avoids a pop");
        assert!(
            first.last().copied().unwrap_or(1.0).abs() < 1e-3,
            "faded tail ends near silence"
        );
        assert!(
            first.iter().any(|sample| sample.abs() > 0.1),
            "click is audible"
        );
    }

    #[test]
    fn embedded_click_resamples_to_common_device_rates() {
        let source_frames = CLICK_PCM.len() / 2;
        for rate in [CLICK_PCM_SAMPLE_RATE, DEFAULT_SAMPLE_RATE, 48_000] {
            let samples = wooden_click_samples(rate);
            let expected = ((source_frames as f64) * rate as f64 / CLICK_PCM_SAMPLE_RATE as f64)
                .round() as usize;
            assert_eq!(samples.len(), expected.max(1), "rate {rate}");
            assert!(
                samples.iter().all(|sample| sample.is_finite()),
                "rate {rate} produced a non-finite sample"
            );
            let peak = samples
                .iter()
                .map(|sample| sample.abs())
                .fold(0.0_f32, f32::max);
            assert!((peak - CLICK_PEAK).abs() < 1e-6, "rate {rate} peak {peak}");
        }
    }

    #[test]
    fn invalid_sample_rate_produces_no_samples() {
        assert!(wooden_click_samples(0).is_empty());
    }

    #[test]
    fn disabled_player_spawns_no_channel_and_ignores_requests() {
        let player = SoundPlayer::new(false);

        assert!(player.commands.is_none());
        player.piece_moved();
    }

    #[test]
    fn enabled_player_sends_one_command_per_move() {
        let (commands, receiver) = mpsc::channel();
        let player = SoundPlayer {
            commands: Some(commands),
        };

        player.piece_moved();
        player.piece_moved();

        assert_eq!(receiver.try_recv(), Ok(SoundCommand::PieceMoved));
        assert_eq!(receiver.try_recv(), Ok(SoundCommand::PieceMoved));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn callback_duplicates_mono_across_channels_and_repeats_identically() {
        let click = [0.25_f32, -0.5];
        let playback = Mutex::new(PlaybackState::default());
        let mut data = [0.0_f32; 8];

        fill_output(&mut data, 2, &click, &playback);
        assert_eq!(data, [0.0; 8], "silent before the first trigger");

        playback.lock().unwrap().trigger();
        fill_output(&mut data, 2, &click, &playback);
        assert_eq!(data, [0.25, 0.25, -0.5, -0.5, 0.0, 0.0, 0.0, 0.0]);

        playback.lock().unwrap().trigger();
        fill_output(&mut data, 2, &click, &playback);
        assert_eq!(
            data,
            [0.25, 0.25, -0.5, -0.5, 0.0, 0.0, 0.0, 0.0],
            "a new trigger replays the same samples"
        );

        // A trigger while playing restarts from the beginning.
        playback.lock().unwrap().trigger();
        let mut partial = [0.0_f32; 2];
        fill_output(&mut partial, 2, &click, &playback);
        assert_eq!(partial, [0.25, 0.25]);
        playback.lock().unwrap().trigger();
        fill_output(&mut partial, 2, &click, &playback);
        assert_eq!(partial, [0.25, 0.25]);
    }

    #[test]
    fn empty_click_stays_silent() {
        let playback = Mutex::new(PlaybackState::default());
        playback.lock().unwrap().trigger();
        let mut data = [1.0_f32; 4];

        fill_output(&mut data, 2, &[], &playback);

        assert_eq!(data, [0.0; 4]);
    }
}

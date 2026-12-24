//! Procedural wooden click for engine moves.
//!
//! The click is synthesized once per audio player from fixed parameters —
//! no asset file, no decoder, and identical samples every time. Playback
//! runs on a dedicated audio thread so device setup and stream callbacks
//! never block the UI. Any initialization or device failure degrades to a
//! silent no-op player instead of failing the app.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

/// Synthesis rate used by the unit tests (production uses the output
/// device's configured rate).
#[cfg(test)]
const DEFAULT_SAMPLE_RATE: u32 = 44_100;
/// Audible length of the click in seconds.
const CLICK_DURATION_SECONDS: f64 = 0.09;
/// Peak amplitude after normalization; headroom below full scale.
const CLICK_PEAK: f32 = 0.8;
/// Maximum length of the linear attack ramp in seconds, preventing a pop.
const ATTACK_SECONDS: f64 = 0.0015;
/// Maximum length of the linear release ramp in seconds.
const RELEASE_SECONDS: f64 = 0.003;
/// Fixed LCG seed for the tiny noise transient — same every synthesis.
const NOISE_SEED: u32 = 0x1234_5678;

/// One playback request handled by the audio thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundCommand {
    /// Play the wooden piece-move click once.
    PieceMoved,
}

/// Non-blocking sound handle owned by the GUI. Constructing it with
/// `enabled = false` spawns no thread and leaks no channels.
pub struct SoundPlayer {
    commands: Option<Sender<SoundCommand>>,
}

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

/// Pure, deterministic wooden-click synthesis. Calling this twice with the
/// same sample rate returns identical samples; the generated buffer is
/// reused verbatim for every playback.
pub fn wooden_click_samples(sample_rate: u32) -> Vec<f32> {
    if sample_rate == 0 {
        return Vec::new();
    }
    let total = ((sample_rate as f64) * CLICK_DURATION_SECONDS).round() as usize;
    if total == 0 {
        return Vec::new();
    }

    let mut samples = Vec::with_capacity(total);
    let mut noise_state = NOISE_SEED;
    let mut filtered_noise = 0.0_f32;
    let mut peak = 0.0_f32;

    for index in 0..total {
        let t = index as f64 / sample_rate as f64;
        let remaining = (total - index) as f64 / sample_rate as f64;
        let attack = (t / ATTACK_SECONDS).min(1.0);
        let release = (remaining / RELEASE_SECONDS).min(1.0);

        // Damped wooden resonances: body, knock, and brightness.
        let body = ((t * std::f64::consts::TAU * 720.0).sin() * (-t / 0.018).exp()) * 0.55;
        let knock = ((t * std::f64::consts::TAU * 1_490.0).sin() * (-t / 0.011).exp()) * 0.30;
        let bright = ((t * std::f64::consts::TAU * 2_630.0).sin() * (-t / 0.006).exp()) * 0.18;

        // Deterministic noise transient with a fixed one-pole low-pass.
        noise_state = noise_state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        let white = ((noise_state >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0;
        filtered_noise = filtered_noise * 0.65 + white * 0.35;
        let transient = filtered_noise * ((-t / 0.004).exp() as f32) * 0.35;

        let envelope = attack * release;
        let sample = ((body + knock + bright) as f32 + transient) * envelope as f32;
        peak = peak.max(sample.abs());
        samples.push(sample);
    }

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
struct PlaybackState {
    playing: bool,
    position: usize,
}

impl PlaybackState {
    fn trigger(&mut self) {
        self.playing = true;
        self.position = 0;
    }
}

/// Read the next mono sample for the callback. Returning to silence after
/// one pass keeps every click identical and bounded to the generated buffer.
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

type AudioResult<T> = Result<T, Box<dyn std::error::Error>>;

/// Audio-thread body: open the default output stream, keep it alive while
/// handling playback requests, and stop when the GUI drops its sender.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wooden_click_is_deterministic_and_bounded() {
        let first = wooden_click_samples(DEFAULT_SAMPLE_RATE);
        let second = wooden_click_samples(DEFAULT_SAMPLE_RATE);

        assert_eq!(first, second, "every synthesis must be identical");
        assert!(!first.is_empty());
        assert!(first.iter().all(|sample| sample.is_finite()));
        let peak = first
            .iter()
            .map(|sample| sample.abs())
            .fold(0.0_f32, f32::max);
        assert!((peak - CLICK_PEAK).abs() < 1e-6, "peak {peak}");
        assert!(first[0].abs() < 1e-3, "attack ramp avoids an onset pop");
        assert!(
            first.last().copied().unwrap_or(1.0).abs() < 1e-3,
            "release ramp ends near silence"
        );
        assert!(
            first.iter().any(|sample| sample.abs() > 0.1),
            "click is audible"
        );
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

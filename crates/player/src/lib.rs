//! Audio playback on top of rodio.
//!
//! Every track — cached mp3, local file or network stream — is decoded by an
//! ffmpeg child process into raw f32 samples and fed to rodio through a
//! bounded channel. Using one path everywhere keeps seeking, video-container
//! support and pitch-preserving speed changes consistent.
//!
//! The player owns the output stream for its whole lifetime. It is meant to
//! live on the UI thread (rodio's stream handle is not `Send`).

use std::{
    io::Read,
    path::Path,
    process::{Child, Stdio},
    sync::mpsc::{Receiver, TryRecvError, sync_channel},
    thread,
    time::Duration,
};

use oxitune_core::EQ_BANDS;
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};

pub mod eq;
pub mod video;

pub use video::{VIDEO_HEIGHT, VIDEO_WIDTH, VideoFrame, VideoStream};

use eq::EqSource;

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error("no audio output device available: {0}")]
    NoDevice(#[from] rodio::StreamError),
    #[error("could not start playback: {0}")]
    Playback(#[from] rodio::PlayError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("seeking is not supported for this track")]
    SeekNotSupported,
    #[error("could not stream audio: {0}")]
    Stream(String),
}

/// What the current ffmpeg process is decoding, plus the offset it started at.
#[derive(Clone)]
struct PipeInfo {
    input: String,
    offset: Duration,
    network: bool,
}

/// Pulls raw f32le stereo samples from ffmpeg's stdout through a bounded
/// channel, so the audio callback never blocks on the decoder.
struct PcmStream {
    rx: Receiver<Vec<f32>>,
    pending: std::vec::IntoIter<f32>,
    child: Child,
}

impl Iterator for PcmStream {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
            if let Some(sample) = self.pending.next() {
                return Some(sample);
            }
            match self.rx.try_recv() {
                Ok(samples) => self.pending = samples.into_iter(),
                // Never block the audio callback: emit silence while the
                // decoder buffer refills, then resume seamlessly.
                Err(TryRecvError::Empty) => return Some(0.0),
                Err(TryRecvError::Disconnected) => return None,
            }
        }
    }
}

impl Source for PcmStream {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        2
    }

    fn sample_rate(&self) -> u32 {
        48_000
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

impl Drop for PcmStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Position of the track (seconds) for a sink that has been running for
/// `sink_secs` since the decoder started at `offset_secs`. `sink_secs` is
/// output time, so it is scaled by `speed` (ffmpeg `atempo` keeps the media
/// timeline, not the output one).
fn media_position(offset_secs: f64, sink_secs: f64, speed: f32, duration_secs: Option<f64>) -> f64 {
    let position = (offset_secs + sink_secs * f64::from(speed)).max(0.0);
    duration_secs.map_or(position, |duration| position.min(duration))
}

/// Owns the audio device and the current sink.
pub struct Player {
    _stream: OutputStream,
    handle: OutputStreamHandle,
    sink: Option<Sink>,
    volume: f32,
    eq_enabled: bool,
    eq_gains: [f32; EQ_BANDS],
    speed: f32,
    pipe: Option<PipeInfo>,
    duration: Option<Duration>,
}

impl Player {
    /// Open the default audio output device.
    pub fn new() -> Result<Self, PlayerError> {
        let (stream, handle) = OutputStream::try_default()?;
        Ok(Self {
            _stream: stream,
            handle,
            sink: None,
            volume: 1.0,
            eq_enabled: false,
            eq_gains: [0.0; EQ_BANDS],
            speed: 1.0,
            pipe: None,
            duration: None,
        })
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(sink) = &self.sink {
            sink.set_volume(self.volume);
        }
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Start playing an audio or video container file.
    pub fn play_file(&mut self, path: &Path) -> Result<(), PlayerError> {
        let input = path.to_string_lossy().into_owned();
        self.play_pipe(&input, Duration::ZERO, false)
    }

    /// Start playing a remote audio URL immediately.
    pub fn play_stream(&mut self, url: &str, offset: Duration) -> Result<(), PlayerError> {
        self.play_pipe(url, offset, true)
    }

    /// ffmpeg `atempo` chain that changes tempo while keeping the pitch.
    fn atempo_filter(&self) -> Option<String> {
        if (self.speed - 1.0).abs() < 0.001 {
            return None;
        }
        let mut remaining = self.speed.clamp(0.25, 4.0);
        let mut parts: Vec<String> = Vec::new();
        while remaining > 2.0 {
            parts.push("atempo=2.0".to_owned());
            remaining /= 2.0;
        }
        while remaining < 0.5 {
            parts.push("atempo=0.5".to_owned());
            remaining /= 0.5;
        }
        parts.push(format!("atempo={remaining:.4}"));
        Some(parts.join(","))
    }

    fn play_pipe(
        &mut self,
        input: &str,
        offset: Duration,
        network: bool,
    ) -> Result<(), PlayerError> {
        self.stop();
        let mut command = oxitune_tools::command("ffmpeg");
        command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if network {
            command.args([
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1",
                "-reconnect_delay_max",
                "5",
            ]);
        }
        command
            .args(["-ss", &format!("{:.3}", offset.as_secs_f64())])
            .arg("-i")
            .arg(input)
            .args(["-vn"]);
        if let Some(filter) = self.atempo_filter() {
            command.args(["-af", &filter]);
        }
        let mut child = command
            .args(["-f", "f32le", "-ac", "2", "-ar", "48000", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| PlayerError::Stream(format!("could not start ffmpeg: {err}")))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| PlayerError::Stream("ffmpeg produced no output".to_owned()))?;

        let (tx, rx) = sync_channel::<Vec<f32>>(24);
        thread::Builder::new()
            .name("audio-stream".to_owned())
            .spawn(move || {
                let mut buffer = vec![0u8; 32 * 1024];
                loop {
                    match stdout.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => {
                            let samples: Vec<f32> = buffer[..read]
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .map(|bytes| {
                                    f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
                                })
                                .collect();
                            if tx.send(samples).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|err| PlayerError::Stream(err.to_string()))?;

        let sink = Sink::try_new(&self.handle)?;
        sink.set_volume(self.volume);
        let gains = if self.eq_enabled {
            self.eq_gains
        } else {
            [0.0; EQ_BANDS]
        };
        let source = EqSource::new(
            PcmStream {
                rx,
                pending: Vec::new().into_iter(),
                child,
            },
            &gains,
        );
        sink.append(source);
        self.sink = Some(sink);
        self.pipe = Some(PipeInfo {
            input: input.to_owned(),
            offset,
            network,
        });
        Ok(())
    }

    /// Apply equalizer settings to the current track and future ones.
    pub fn set_eq(&mut self, enabled: bool, gains: [f32; EQ_BANDS]) -> Result<(), PlayerError> {
        self.eq_enabled = enabled;
        self.eq_gains = gains;
        self.reload()
    }

    /// Set the known length of the current track, so `position` never runs
    /// past it. Pass `None` when the duration is unknown.
    pub fn set_duration(&mut self, duration: Option<Duration>) {
        self.duration = duration;
    }

    /// Apply playback speed (pitch preserved) to the current track.
    pub fn set_speed(&mut self, speed: f32) -> Result<(), PlayerError> {
        // `position` scales sink time by the *old* speed, so read it before
        // the change or the restart offset jumps by the speed delta.
        let position = self.position().unwrap_or_default();
        self.speed = speed.clamp(0.25, 4.0);
        self.restart_at(position)
    }

    /// Restart the current input at `position` (seconds of the track),
    /// keeping the latest settings and pause state.
    fn restart_at(&mut self, position: Duration) -> Result<(), PlayerError> {
        let Some(pipe) = self.pipe.clone() else {
            return Ok(());
        };
        let paused = self.is_paused();
        self.play_pipe(&pipe.input, position, pipe.network)?;
        if paused && let Some(sink) = &self.sink {
            sink.pause();
        }
        Ok(())
    }

    /// Restart the current input with the latest settings, keeping position.
    fn reload(&mut self) -> Result<(), PlayerError> {
        let position = self.position().unwrap_or_default();
        self.restart_at(position)
    }

    pub fn stop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self.pipe = None;
    }

    pub fn toggle_pause(&mut self) {
        if let Some(sink) = &self.sink {
            if sink.is_paused() {
                sink.play();
            } else {
                sink.pause();
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.sink.as_ref().is_some_and(Sink::is_paused)
    }

    /// True when a track is loaded and has played to its end.
    pub fn is_finished(&self) -> bool {
        self.sink.as_ref().is_some_and(Sink::empty)
    }

    pub fn has_track(&self) -> bool {
        self.sink.is_some()
    }

    /// True when the current audio comes from a network stream.
    pub fn is_streaming(&self) -> bool {
        self.pipe.as_ref().is_some_and(|pipe| pipe.network)
    }

    /// Restart the current stream at `position` (used to recover from a
    /// dropped connection without skipping the rest of the track).
    pub fn replay_stream(&mut self, position: Duration) -> Result<(), PlayerError> {
        if self.pipe.is_none() {
            return Err(PlayerError::SeekNotSupported);
        }
        self.restart_at(position)
    }

    /// Current position in seconds of the track (`offset + sink * speed`),
    /// clamped to `0..=duration` when the duration is known.
    pub fn position(&self) -> Option<Duration> {
        let sink = self.sink.as_ref()?;
        let secs = media_position(
            self.pipe
                .as_ref()
                .map_or(0.0, |pipe| pipe.offset.as_secs_f64()),
            sink.get_pos().as_secs_f64(),
            self.speed,
            self.duration.map(|duration| duration.as_secs_f64()),
        );
        Some(Duration::from_secs_f64(secs))
    }

    pub fn seek(&mut self, position: Duration) -> Result<(), PlayerError> {
        if self.pipe.is_none() {
            return Err(PlayerError::SeekNotSupported);
        }
        self.restart_at(position)
    }
}

#[cfg(test)]
mod tests {
    use super::media_position;

    fn assert_secs(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}s, got {actual}s"
        );
    }

    #[test]
    fn sink_time_is_scaled_by_speed() {
        // 1 s into the track, then 5 s of output at 2x = 10 s of media.
        assert_secs(media_position(1.0, 5.0, 2.0, None), 11.0);
    }

    #[test]
    fn normal_speed_keeps_sink_time() {
        assert_secs(media_position(0.0, 5.0, 1.0, None), 5.0);
        assert_secs(media_position(3.0, 5.0, 1.0, None), 8.0);
    }

    #[test]
    fn position_starts_at_the_seek_offset() {
        // seek(42) at 2x: ffmpeg is started at 42 s, the sink restarts at 0.
        assert_secs(media_position(42.0, 0.0, 2.0, None), 42.0);
    }

    #[test]
    fn position_is_clamped_to_duration_and_zero() {
        assert_secs(media_position(10.0, 5.0, 2.0, Some(15.0)), 15.0);
        assert_secs(media_position(0.0, 0.0, 1.0, None), 0.0);
        assert_secs(media_position(-5.0, 0.0, 1.0, None), 0.0);
    }
}

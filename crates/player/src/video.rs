//! Video decoding for the theatre view.
//!
//! A DASH video-only URL is decoded by an ffmpeg child process into fixed
//! 640x360 RGB frames. The decode thread prepares the newest frame for the
//! renderer. A slow renderer skips frames instead of accumulating latency.
//!
//! shortcut: audio and video run as two independent ffmpeg processes started
//! at the same offset. Video is paced by the realtime filter; audio is
//! paced by the audio device. Clock drift over a long track is possible
//! (tens of ms); if that becomes visible, drive frame selection from
//! `Player::position` instead of the decoder's own pacing.

use std::{
    io::Read,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crate::PlayerError;

pub const VIDEO_WIDTH: u32 = 640;
pub const VIDEO_HEIGHT: u32 = 360;
const MAX_FPS: u32 = 24;

fn video_filter() -> String {
    // Drop frames before scaling and transferring RGB over the pipe.
    // Some inputs have no declared rate. Keep 24 as the fallback for those.
    format!(
        "fps='if(gt(source_fps,0),min(source_fps,{MAX_FPS}),{MAX_FPS})',\
         scale={VIDEO_WIDTH}:{VIDEO_HEIGHT}:force_original_aspect_ratio=decrease,\
         pad={VIDEO_WIDTH}:{VIDEO_HEIGHT}:(ow-iw)/2:(oh-ih)/2,realtime"
    )
}

/// One decoded frame in tightly packed RGB24.
#[derive(Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl VideoFrame {
    /// Reinterpret the frame as RGBA for egui without an extra dependency.
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(self.rgb.len() / 3 * 4);
        for pixel in self.rgb.as_chunks::<3>().0 {
            rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
        rgba
    }
}

/// A running video decoder. Dropping it stops ffmpeg.
pub struct VideoStream<T = VideoFrame> {
    frame: Arc<Mutex<Option<T>>>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl VideoStream {
    /// Start decoding `input` (a direct URL or a local path) from `offset`.
    pub fn open(input: &str, offset: Duration) -> Result<Self, PlayerError> {
        Self::open_with_notify(input, offset, || {})
    }

    /// Wake the UI only when a new frame can be consumed.
    pub fn open_with_notify(
        input: &str,
        offset: Duration,
        notify: impl Fn() + Send + 'static,
    ) -> Result<Self, PlayerError> {
        Self::open_mapped(
            input,
            offset,
            false,
            |rgb| VideoFrame {
                width: VIDEO_WIDTH,
                height: VIDEO_HEIGHT,
                rgb: rgb.to_vec(),
            },
            notify,
        )
    }
}

impl<T: Send + 'static> VideoStream<T> {
    /// Convert RGB24 on the reader thread with no intermediate copy. The
    /// conversion is outside the mailbox lock so the UI never waits on it.
    pub fn open_mapped(
        input: &str,
        offset: Duration,
        hardware: bool,
        mut prepare: impl FnMut(&[u8]) -> T + Send + 'static,
        notify: impl Fn() + Send + 'static,
    ) -> Result<Self, PlayerError> {
        let stop = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let frame = Arc::new(Mutex::new(None));
        let pending = Arc::clone(&frame);
        let input = input.to_owned();
        let flag = Arc::clone(&stop);
        let slot = Arc::clone(&child_slot);
        let thread = thread::Builder::new()
            .name("video-decode".to_owned())
            .spawn(move || {
                let spawned = oxitune_tools::command("ffmpeg")
                    .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
                    .args(["-hwaccel", if hardware { "auto" } else { "none" }])
                    .args(["-threads", "4", "-filter_threads", "1"])
                    .args(["-ss", &format!("{:.3}", offset.as_secs_f64())])
                    // Pace the filtered output, not the source. At 30 -> 24 fps,
                    // input pacing alternates short and long frame intervals.
                    .args(["-i", &input, "-an"])
                    .args(["-vf", &video_filter(), "-pix_fmt", "rgb24", "-threads", "1"])
                    .args(["-f", "rawvideo", "pipe:1"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn();
                let Ok(mut child) = spawned else {
                    return;
                };
                let Some(mut stdout) = child.stdout.take() else {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                };
                *slot.lock().expect("video child slot poisoned") = Some(child);

                let size = (VIDEO_WIDTH * VIDEO_HEIGHT * 3) as usize;
                let mut buffer = vec![0u8; size];
                loop {
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    if stdout.read_exact(&mut buffer).is_err() {
                        break;
                    }
                    let ready = prepare(&buffer);
                    let old = pending.lock().unwrap().replace(ready);
                    if old.is_none() {
                        notify();
                    }
                }
                if let Some(mut child) = slot.lock().expect("video child slot poisoned").take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            })
            .map_err(|err| PlayerError::Stream(format!("could not start video: {err}")))?;

        Ok(Self {
            frame,
            stop,
            child: child_slot,
            thread: Some(thread),
        })
    }

    /// Newest decoded frame, discarding older ones.
    pub fn latest(&self) -> Option<T> {
        self.frame.lock().unwrap().take()
    }
}

impl<T> Drop for VideoStream<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut child) = self.child.lock().expect("video child slot poisoned").take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn ffmpeg() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    #[test]
    fn video_rate_is_capped_without_speeding_up_slow_sources() {
        if !ffmpeg() {
            return;
        }
        // Each input is one second long. Count emitted frames rather than
        // relying on wall-clock timing or the speed of the CI runner.
        for (source, expected) in [(10, 10), (23, 23), (24, 24), (25, 24), (60, 24)] {
            let input = format!("testsrc=duration=1:size=160x90:rate={source}");
            let output = Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", &input])
                .args(["-vf", &video_filter(), "-pix_fmt", "rgb24", "-threads", "1"])
                .args(["-f", "framehash", "pipe:1"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let count = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| line.starts_with("0,"))
                .count();
            assert_eq!(count, expected, "input at {source} fps");
        }
    }

    #[test]
    fn decodes_frames_from_a_local_video() {
        if !ffmpeg() {
            return; // ffmpeg is a runtime dependency; skip without it.
        }
        let dir = std::env::temp_dir().join(format!("oxitune-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("testsrc.mp4");
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args([
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=160x90:rate=10",
            ])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&file)
            .status()
            .unwrap();
        assert!(status.success(), "could not generate test video");

        let stream = VideoStream::open(file.to_str().unwrap(), Duration::ZERO).unwrap();
        let mut frame = None;
        for _ in 0..100 {
            if let Some(candidate) = stream.latest() {
                frame = Some(candidate);
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let frame = frame.expect("no frame decoded");
        assert_eq!((frame.width, frame.height), (VIDEO_WIDTH, VIDEO_HEIGHT));
        assert_eq!(frame.rgb.len(), (VIDEO_WIDTH * VIDEO_HEIGHT * 3) as usize);
        assert_eq!(
            frame.to_rgba().len(),
            (VIDEO_WIDTH * VIDEO_HEIGHT * 4) as usize
        );
        drop(stream);
        let _ = std::fs::remove_dir_all(dir);
    }
}

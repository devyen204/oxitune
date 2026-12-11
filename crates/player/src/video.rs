//! Video decoding for the theatre view.
//!
//! A DASH video-only URL is decoded by an ffmpeg child process into fixed
//! 640x360 RGB frames. The UI thread turns the newest frame into an egui
//! texture, so no extra Rust decoder dependency is needed (ffmpeg already
//! ships with the app).
//!
//! shortcut: audio and video run as two independent ffmpeg processes started
//! at the same offset with `-re`. Clock drift over a long track is possible
//! (tens of ms); if that becomes visible, drive frame selection from
//! `Player::position` instead of the decoder's own pacing.

use std::{
    io::Read,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, sync_channel},
    },
    thread,
    time::Duration,
};

use crate::PlayerError;

pub const VIDEO_WIDTH: u32 = 640;
pub const VIDEO_HEIGHT: u32 = 360;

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
pub struct VideoStream {
    frames: Receiver<VideoFrame>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl VideoStream {
    /// Start decoding `input` (a direct URL or a local path) from `offset`.
    pub fn open(input: &str, offset: Duration) -> Result<Self, PlayerError> {
        let stop = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let (tx, rx) = sync_channel::<VideoFrame>(2);

        let scale = format!(
            "scale={VIDEO_WIDTH}:{VIDEO_HEIGHT}:force_original_aspect_ratio=decrease,\
             pad={VIDEO_WIDTH}:{VIDEO_HEIGHT}:(ow-iw)/2:(oh-ih)/2"
        );
        let input = input.to_owned();
        let flag = Arc::clone(&stop);
        let slot = Arc::clone(&child_slot);
        let thread = thread::Builder::new()
            .name("video-decode".to_owned())
            .spawn(move || {
                let spawned = oxitune_tools::command("ffmpeg")
                    .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
                    .args(["-ss", &format!("{:.3}", offset.as_secs_f64())])
                    .args(["-re", "-i", &input, "-an"])
                    .args(["-vf", &scale, "-pix_fmt", "rgb24"])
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
                    let frame = VideoFrame {
                        width: VIDEO_WIDTH,
                        height: VIDEO_HEIGHT,
                        rgb: buffer.clone(),
                    };
                    // Never block the decoder when the UI is paused or slow:
                    // dropping a frame is invisible at 30 fps, back-pressure
                    // would desynchronise audio.
                    if tx.try_send(frame).is_err() {
                        continue;
                    }
                }
                if let Some(mut child) = slot.lock().expect("video child slot poisoned").take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            })
            .map_err(|err| PlayerError::Stream(format!("could not start video: {err}")))?;

        Ok(Self {
            frames: rx,
            stop,
            child: child_slot,
            thread: Some(thread),
        })
    }

    /// Newest decoded frame, discarding older ones.
    pub fn latest(&self) -> Option<VideoFrame> {
        let mut newest = None;
        while let Ok(frame) = self.frames.try_recv() {
            newest = Some(frame);
        }
        newest
    }
}

impl Drop for VideoStream {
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

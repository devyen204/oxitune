//! Desktop media controls through souvlaki: MPRIS on Linux.
//!
//! Windows SMTC and macOS Now Playing need a window handle that egui only
//! exposes after the window exists, so they are disabled for now; the rest of
//! the app works the same.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum MprisCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    SeekBy(f64),
    SetPosition(Duration),
    SetVolume(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Playback {
    Playing,
    Paused,
    Stopped,
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{
        sync::mpsc::{self, Receiver},
        time::Duration,
    };

    use oxitune_core::Track;
    use souvlaki::{
        MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition,
        PlatformConfig, SeekDirection,
    };

    use super::{MprisCommand, Playback};

    pub struct Mpris {
        controls: Option<MediaControls>,
        commands: Receiver<MprisCommand>,
        last_track: Option<String>,
        last_duration: Option<u64>,
        last_playback: Option<Playback>,
        last_position_secs: u64,
        last_volume: f64,
    }

    impl Mpris {
        pub fn new() -> Self {
            let (tx, commands) = mpsc::channel();

            let config = PlatformConfig {
                dbus_name: "oxitune",
                display_name: "Oxitune",
                hwnd: None,
            };

            let controls = MediaControls::new(config).ok().and_then(|mut controls| {
                controls
                    .attach(move |event: MediaControlEvent| {
                        let command = match event {
                            MediaControlEvent::Play => MprisCommand::Play,
                            MediaControlEvent::Pause => MprisCommand::Pause,
                            MediaControlEvent::Toggle => MprisCommand::Toggle,
                            MediaControlEvent::Next => MprisCommand::Next,
                            MediaControlEvent::Previous => MprisCommand::Previous,
                            MediaControlEvent::Stop => MprisCommand::Stop,
                            MediaControlEvent::SetPosition(MediaPosition(position)) => {
                                MprisCommand::SetPosition(position)
                            }
                            MediaControlEvent::SeekBy(direction, amount) => {
                                MprisCommand::SeekBy(signed(direction, amount.as_secs_f64()))
                            }
                            MediaControlEvent::Seek(direction) => {
                                MprisCommand::SeekBy(signed(direction, 5.0))
                            }
                            MediaControlEvent::SetVolume(volume) => MprisCommand::SetVolume(volume),
                            _ => return,
                        };
                        let _ = tx.send(command);
                    })
                    .ok()
                    .map(|()| controls)
            });

            Self {
                controls,
                commands,
                last_track: None,
                last_duration: None,
                last_playback: None,
                last_position_secs: 0,
                last_volume: -1.0,
            }
        }

        pub fn poll(&self) -> Vec<MprisCommand> {
            self.commands.try_iter().collect()
        }

        /// Push metadata/state to the OS controls, only when something changed.
        pub fn update(
            &mut self,
            track: Option<&Track>,
            playback: Playback,
            position: Duration,
            volume: f32,
        ) {
            let Some(controls) = &mut self.controls else {
                return;
            };

            let track_id = track.map(|track| track.id.clone());
            let duration = track.and_then(|track| track.duration);
            if track_id != self.last_track || duration != self.last_duration {
                let metadata = match track {
                    Some(track) => MediaMetadata {
                        title: Some(track.title.as_str()),
                        artist: Some(track.artist.as_str()),
                        album: track.album.as_deref(),
                        cover_url: track.thumbnail.as_deref(),
                        duration: track.duration.map(Duration::from_secs),
                    },
                    None => MediaMetadata {
                        title: None,
                        artist: None,
                        album: None,
                        cover_url: None,
                        duration: None,
                    },
                };
                let _ = controls.set_metadata(metadata);
                self.last_track = track_id;
                self.last_duration = duration;
            }

            let volume = f64::from(volume);
            if (volume - self.last_volume).abs() > 0.005 {
                let _ = controls.set_volume(volume);
                self.last_volume = volume;
            }

            let secs = position.as_secs();
            if self.last_playback != Some(playback) || secs.abs_diff(self.last_position_secs) >= 1 {
                let media = match playback {
                    Playback::Playing => MediaPlayback::Playing {
                        progress: Some(MediaPosition(position)),
                    },
                    Playback::Paused => MediaPlayback::Paused {
                        progress: Some(MediaPosition(position)),
                    },
                    Playback::Stopped => MediaPlayback::Stopped,
                };
                let _ = controls.set_playback(media);
                self.last_playback = Some(playback);
                self.last_position_secs = secs;
            }
        }
    }

    fn signed(direction: SeekDirection, amount: f64) -> f64 {
        match direction {
            SeekDirection::Forward => amount,
            SeekDirection::Backward => -amount,
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::time::Duration;

    use oxitune_core::Track;

    use super::{MprisCommand, Playback};

    /// Media controls are not wired up on this platform yet.
    pub struct Mpris;

    impl Mpris {
        pub fn new() -> Self {
            Self
        }

        pub fn poll(&self) -> Vec<MprisCommand> {
            Vec::new()
        }

        pub fn update(&mut self, _: Option<&Track>, _: Playback, _: Duration, _: f32) {}
    }
}

pub use platform::Mpris;

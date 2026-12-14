use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{RepeatMode, Track};

/// Number of equalizer bands (31 Hz … 16 kHz).
pub const EQ_BANDS: usize = 10;

/// UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    En,
    /// Vietnamese is the default: most users of this build are Vietnamese.
    #[default]
    Vi,
}

/// User settings persisted between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Playback volume in `0.0..=1.0`.
    pub volume: f32,
    pub repeat: RepeatMode,
    /// Last track played, restored on startup.
    pub last_track: Option<Track>,
    /// UI language.
    pub language: Lang,
    pub eq_enabled: bool,
    /// Per-band gain in dB (-12..=12).
    pub eq_gains: [f32; EQ_BANDS],
    /// Playback speed factor (1.0 = normal).
    pub playback_speed: f32,
    pub sponsorblock_enabled: bool,
    pub lyrics_enabled: bool,
    /// Play the music video (theatre view) when the track has one.
    #[serde(default = "enabled_by_default")]
    pub video_enabled: bool,
    /// Let FFmpeg select a hardware decoder when one is available.
    pub video_hwaccel: bool,
    /// Remember what was played, to personalise the home page and radios.
    #[serde(default = "enabled_by_default")]
    pub history_enabled: bool,
    /// Show optional release notifications. Minimum-version checks always run.
    #[serde(default = "enabled_by_default")]
    pub check_updates: bool,
    /// Where the window was last, so it opens there again.
    pub window: Option<WindowPlacement>,
    /// Keep a private copy of `yt-dlp` at its latest release.
    #[serde(default = "enabled_by_default")]
    pub update_yt_dlp: bool,
    /// Append similar songs when the queue ends.
    pub autoplay: bool,
    /// Shuffle is applied when toggled; the resulting order is kept.
    pub shuffle: bool,
    /// Destination for "download track", `None` means the music folder.
    pub download_dir: Option<PathBuf>,
    /// Queue restored on startup.
    pub queue: Vec<Track>,
    pub queue_index: Option<usize>,
}

/// Older config files predate video playback: keep it on for them.
fn enabled_by_default() -> bool {
    true
}

/// Position of the window frame and size of its content, in UI points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowPlacement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl WindowPlacement {
    /// A minimised window reports a sliver far off screen; that must never be
    /// remembered, nor restored from a hand-edited file.
    pub fn is_usable(&self) -> bool {
        let finite = [self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite() && value.abs() < 20_000.0);
        finite && self.width >= 700.0 && self.height >= 460.0
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 0.8,
            repeat: RepeatMode::Off,
            last_track: None,
            language: Lang::default(),
            eq_enabled: false,
            eq_gains: [0.0; EQ_BANDS],
            playback_speed: 1.0,
            sponsorblock_enabled: false,
            lyrics_enabled: true,
            video_enabled: true,
            video_hwaccel: false,
            history_enabled: true,
            check_updates: true,
            update_yt_dlp: true,
            window: None,
            autoplay: true,
            shuffle: false,
            download_dir: None,
            queue: Vec::new(),
            queue_index: None,
        }
    }
}

impl Settings {
    /// Clamp out-of-range values coming from a hand-edited config file.
    pub fn sanitized(mut self) -> Self {
        if !self.volume.is_finite() {
            self.volume = Self::default().volume;
        }
        self.volume = self.volume.clamp(0.0, 1.0);

        for gain in &mut self.eq_gains {
            if !gain.is_finite() {
                *gain = 0.0;
            }
            *gain = gain.clamp(-12.0, 12.0);
        }

        if !self.playback_speed.is_finite() {
            self.playback_speed = 1.0;
        }
        self.playback_speed = self.playback_speed.clamp(0.25, 4.0);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_remembers_a_minimised_window() {
        let normal = WindowPlacement {
            x: 120.0,
            y: 90.0,
            width: 950.0,
            height: 650.0,
            maximized: false,
        };
        assert!(normal.is_usable());
        // What Windows reports for a minimised window.
        let minimised = WindowPlacement {
            x: -32_000.0,
            y: -32_000.0,
            ..normal
        };
        assert!(!minimised.is_usable());
        assert!(
            !WindowPlacement {
                width: 80.0,
                ..normal
            }
            .is_usable()
        );
    }

    #[test]
    fn defaults_are_sane() {
        let settings = Settings::default();
        assert!((0.0..=1.0).contains(&settings.volume));
        assert_eq!(settings.repeat, RepeatMode::Off);
        assert!(settings.last_track.is_none());
        assert_eq!(settings.playback_speed, 1.0);
        assert_eq!(settings.eq_gains, [0.0; EQ_BANDS]);
        assert!(settings.queue.is_empty());
    }

    #[test]
    fn sanitize_clamps_values() {
        let settings = Settings {
            volume: 7.5,
            eq_gains: [99.0; EQ_BANDS],
            playback_speed: 0.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(settings.volume, 1.0);
        assert_eq!(settings.eq_gains, [12.0; EQ_BANDS]);
        assert_eq!(settings.playback_speed, 0.25);

        let settings = Settings {
            volume: f32::NAN,
            eq_gains: [f32::NAN; EQ_BANDS],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(settings.volume, Settings::default().volume);
        assert_eq!(settings.eq_gains, [0.0; EQ_BANDS]);
    }

    #[test]
    fn serde_round_trip_with_missing_fields() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, Settings::default());

        let settings = Settings {
            last_track: Some(Track::new("id", "title", "artist")),
            queue: vec![Track::new("q", "queued", "artist")],
            queue_index: Some(0),
            eq_enabled: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
    }
}

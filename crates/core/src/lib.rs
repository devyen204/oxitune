//! Domain model shared by the Oxitune crates: tracks, playback queue,
//! lyrics, playlists, SponsorBlock segments and settings.

mod history;
mod lyrics;
mod playlist;
mod queue;
mod settings;
mod sponsorblock;
mod track;

pub use history::{History, Play, Taste, primary_artist};
pub use lyrics::{LyricLine, Lyrics, parse_lrc};
pub use playlist::{Library, Playlist};
pub use queue::{Queue, RepeatMode};
pub use settings::{EQ_BANDS, Lang, Settings, WindowPlacement};
pub use sponsorblock::{SkipSegment, SkipSegments};
pub use track::{Track, cleanup_artist, cleanup_title, format_duration};

/// Errors produced by the domain layer.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("queue index {index} is out of bounds (len {len})")]
    IndexOutOfBounds { index: usize, len: usize },
}

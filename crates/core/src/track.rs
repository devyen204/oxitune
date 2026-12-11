use serde::{Deserialize, Serialize};

/// A playable song, identified by its YouTube video id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// YouTube video id, e.g. `dQw4w9WgXcQ`.
    pub id: String,
    pub title: String,
    pub artist: String,
    /// Album name when the source knows it.
    #[serde(default)]
    pub album: Option<String>,
    /// Duration in seconds when known (live streams have none).
    pub duration: Option<u64>,
    pub thumbnail: Option<String>,
}

impl Track {
    pub fn new(id: impl Into<String>, title: impl Into<String>, artist: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            album: None,
            duration: None,
            thumbnail: None,
        }
    }

    /// Canonical YouTube Music watch URL for this track.
    pub fn watch_url(&self) -> String {
        format!("https://music.youtube.com/watch?v={}", self.id)
    }

    /// Human readable duration, e.g. `3:42` or `1:02:03`.
    pub fn duration_label(&self) -> String {
        match self.duration {
            Some(secs) => format_duration(secs),
            None => "--:--".to_owned(),
        }
    }
}

/// Bracketed decorations that YouTube appends to upload titles and that are
/// not part of the song name. Matching is case-insensitive.
const TITLE_TAGS: &[&str] = &[
    "official video",
    "official music video",
    "official audio",
    "official lyric video",
    "lyric video",
    "lyrics",
    "audio",
    "hd",
    "hq",
    "4k",
    "8k",
    "visualizer",
    "live",
    "explicit",
];

/// Strip decorations such as `(Official Video)` or `[Lyrics]` from a title,
/// keeping meaningful parentheses like `(feat. X)`.
pub fn cleanup_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let close = if rest.as_bytes()[open] == b'(' {
            ')'
        } else {
            ']'
        };
        let Some(offset) = rest[open..].find(close) else {
            break;
        };
        let end = open + offset;
        let tag = rest[open + 1..end].trim().to_ascii_lowercase();
        out.push_str(&rest[..open]);
        if !TITLE_TAGS.contains(&tag.as_str()) {
            out.push_str(&rest[open..=end]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);

    let cleaned = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        title.trim().to_owned()
    } else {
        cleaned
    }
}

/// Remove channel decorations from an artist name: `X - Topic`, `XVEVO`.
pub fn cleanup_artist(artist: &str) -> String {
    let mut name = artist.trim();
    for suffix in [" - Topic", " - topic", "VEVO"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.trim_end();
        }
    }
    name.to_owned()
}

/// Format seconds as `m:ss` or `h:mm:ss`.
pub fn format_duration(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(222), "3:42");
        assert_eq!(format_duration(3723), "1:02:03");
    }

    #[test]
    fn track_without_duration_shows_placeholder() {
        let track = Track::new("id", "title", "artist");
        assert_eq!(track.duration_label(), "--:--");
    }

    #[test]
    fn builds_watch_url() {
        let track = Track::new("abc123", "title", "artist");
        assert_eq!(
            track.watch_url(),
            "https://music.youtube.com/watch?v=abc123"
        );
    }

    #[test]
    fn cleans_upload_decorations() {
        assert_eq!(cleanup_title("Song Name (Official Video)"), "Song Name");
        assert_eq!(
            cleanup_title("Song Name [Official Music Video]"),
            "Song Name"
        );
        assert_eq!(cleanup_title("Song (Lyrics) (HD)"), "Song");
        assert_eq!(
            cleanup_title("Song (feat. Someone) [Audio]"),
            "Song (feat. Someone)"
        );
        assert_eq!(cleanup_title("(Official Video)"), "(Official Video)");
    }

    #[test]
    fn cleans_channel_names() {
        assert_eq!(cleanup_artist("Artist - Topic"), "Artist");
        assert_eq!(cleanup_artist("ArtistVEVO"), "Artist");
        assert_eq!(cleanup_artist("Artist"), "Artist");
    }
}

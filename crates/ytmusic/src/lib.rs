//! YouTube Music backend.
//!
//! For the MVP all network work goes through the `yt-dlp` executable: it is
//! battle-tested against YouTube's frequent changes and already handles
//! search, format selection and conversion. A native Innertube client can
//! replace it later behind this same API. Lyrics (lrclib.net) and SponsorBlock
//! segments are fetched over plain HTTP.

use std::path::{Path, PathBuf};

use oxitune_core::{SkipSegment, SkipSegments, Track, cleanup_artist, cleanup_title};
use serde_json::Value;

/// `INNERTUBE_CLIENT_VERSION` of the live YouTube Music web client
/// (checked 2026-12-08). Old values keep working but new endpoints and
/// features are gated on recent ones, so bump it when requests regress.
const CLIENT_VERSION: &str = "1.20261206.14.00";

/// `yt-dlp` options, tried in order. Without a JavaScript runtime it asks
/// YouTube as a client whose URLs play as they are; with one (Deno), it picks a
/// TV client whose URLs YouTube often answers with 403. The second entry is the
/// way out should the first stop working.
const CLIENTS: [&[&str]; 2] = [&["--no-js-runtimes"], &[]];

#[derive(Debug, thiserror::Error)]
pub enum YtError {
    #[error("yt-dlp is not installed or not on PATH")]
    NotInstalled,
    #[error("yt-dlp failed: {0}")]
    CommandFailed(String),
    #[error("could not parse yt-dlp output: {0}")]
    InvalidOutput(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("no playable audio found for {0}")]
    NoAudio(String),
    #[error("http error: {0}")]
    Http(String),
    #[error("not a web URL: {0}")]
    InvalidUrl(String),
}

/// Lyrics returned by lrclib.net: LRC (synced) and/or plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsResponse {
    pub synced: Option<String>,
    pub plain: Option<String>,
}

/// Direct stream URLs resolved in one yt-dlp call.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamUrls {
    pub audio: String,
    /// Present only for tracks that ship a real video stream.
    pub video: Option<String>,
    /// Track length reported by yt-dlp, when known.
    pub duration: Option<f64>,
}

/// One row of the YouTube Music home page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeShelf {
    pub title: String,
    pub items: Vec<HomeItem>,
}

/// A card on the home page: an auto-generated radio mix or a playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeItem {
    Mix {
        seed: String,
        title: String,
        subtitle: String,
        thumbnail: Option<String>,
    },
    Playlist {
        id: String,
        title: String,
        subtitle: String,
        thumbnail: Option<String>,
    },
}

impl HomeItem {
    pub fn title(&self) -> &str {
        match self {
            Self::Mix { title, .. } | Self::Playlist { title, .. } => title,
        }
    }

    pub fn subtitle(&self) -> &str {
        match self {
            Self::Mix { subtitle, .. } | Self::Playlist { subtitle, .. } => subtitle,
        }
    }

    pub fn thumbnail(&self) -> Option<&str> {
        match self {
            Self::Mix { thumbnail, .. } | Self::Playlist { thumbnail, .. } => thumbnail.as_deref(),
        }
    }
}

/// Thin client around the `yt-dlp` executable plus the optional online
/// services (lyrics, SponsorBlock).
#[derive(Debug, Clone)]
pub struct YtMusic {
    yt_dlp: PathBuf,
    /// Directory prepended to `PATH` for child processes, so `ffmpeg` placed
    /// next to the executable is found as well.
    bin_dir: Option<PathBuf>,
}

impl Default for YtMusic {
    fn default() -> Self {
        Self::new("yt-dlp")
    }
}

impl YtMusic {
    pub fn new(yt_dlp: impl Into<PathBuf>) -> Self {
        Self {
            yt_dlp: yt_dlp.into(),
            bin_dir: None,
        }
    }

    /// Also look for helper binaries (ffmpeg) in `dir`.
    pub fn with_bin_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.bin_dir = Some(dir.into());
        self
    }

    /// Search YouTube Music and return up to `limit` tracks: official songs
    /// first, then videos. Innertube answers in about a second, while starting
    /// yt-dlp for the same job takes about four.
    pub fn search(&self, query: &str, limit: u32) -> Result<Vec<Track>, YtError> {
        // The web client's "Songs" and "Videos" filter chips.
        const SONGS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
        const VIDEOS: &str = "EgWKAQIQAWoMEA4QChADEAQQCRAF";
        let find = |params: &str| -> Result<Vec<Track>, YtError> {
            let body = serde_json::json!({
                "context": client_context(),
                "query": query,
                "params": params
            });
            Ok(parse_search(&self.innertube("search", &body)?))
        };
        let (songs, videos) = std::thread::scope(|scope| {
            let songs = scope.spawn(|| find(SONGS));
            let videos = find(VIDEOS);
            (songs.join().expect("search thread panicked"), videos)
        });
        let limit = limit as usize;
        let mut tracks = songs?;
        tracks.truncate(limit * 3 / 5);
        for video in videos? {
            if tracks.len() < limit && tracks.iter().all(|track| track.id != video.id) {
                tracks.push(video);
            }
        }
        Ok(tracks)
    }

    /// Tracks from the auto-generated "radio" mix for `track`, excluding the
    /// seed track itself. Used for autoplay when the queue runs out.
    ///
    /// This talks to YouTube Music's Innertube `next` endpoint directly; the
    /// mix playlist URLs are not extractable through yt-dlp.
    pub fn related(&self, track: &Track) -> Result<Vec<Track>, YtError> {
        let body = serde_json::json!({
            "context": client_context(),
            "videoId": track.id,
            "playlistId": format!("RDAMVM{}", track.id),
            "isAudioOnly": true
        });
        let value = self.innertube_with_referer("next", &body, &track.watch_url())?;
        Ok(parse_related(&value)
            .into_iter()
            .filter(|related| related.id != track.id)
            .collect())
    }

    /// Shelves from the unauthenticated YouTube Music home page.
    pub fn home(&self) -> Result<Vec<HomeShelf>, YtError> {
        let body = serde_json::json!({
            "context": client_context(),
            "browseId": "FEmusic_home"
        });
        let value = self.innertube("browse", &body)?;
        Ok(parse_home(&value))
    }

    fn innertube(&self, endpoint: &str, body: &Value) -> Result<Value, YtError> {
        self.innertube_with_referer(endpoint, body, "https://music.youtube.com/")
    }

    fn innertube_with_referer(
        &self,
        endpoint: &str,
        body: &Value,
        referer: &str,
    ) -> Result<Value, YtError> {
        let url = format!("https://music.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false");
        let mut response = ureq::post(&url)
            .header("Content-Type", "application/json")
            .header("Origin", "https://music.youtube.com")
            .header("Referer", referer)
            .header("X-YouTube-Client-Name", "67")
            .header("X-YouTube-Client-Version", CLIENT_VERSION)
            .header("User-Agent", "Mozilla/5.0")
            .send(body.to_string())
            .map_err(|err| YtError::Http(err.to_string()))?;
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|err| YtError::Http(err.to_string()))?;
        Ok(serde_json::from_str(&body)?)
    }

    /// Load any public YouTube playlist or mix URL into tracks.
    pub fn import_playlist(&self, url: &str) -> Result<Vec<Track>, YtError> {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(YtError::InvalidUrl(url.to_owned()));
        }
        let output = self.run(&["--flat-playlist", "-J", "--no-warnings", url])?;
        let value: Value = serde_json::from_slice(&output)?;
        Ok(parse_tracks(&value))
    }

    /// Download (and convert to mp3) the audio of `track` into `dir`,
    /// naming the file after the video id.
    ///
    /// Returns the path of the resulting file. The id keeps the cache stable,
    /// so repeated calls are cheap: yt-dlp reuses the download.
    pub fn download_audio(&self, track: &Track, dir: &Path) -> Result<PathBuf, YtError> {
        self.download_with(track, dir, "%(id)s.%(ext)s", &[])
    }

    /// Same as [`Self::download_audio`] but for files the user keeps: named
    /// after the song title (plus the id, to stay unique and traceable), with
    /// ID3 tags and the thumbnail embedded as cover art.
    pub fn download_audio_named(&self, track: &Track, dir: &Path) -> Result<PathBuf, YtError> {
        self.download_with(
            track,
            dir,
            "%(title)s [%(id)s].%(ext)s",
            &["--embed-metadata", "--embed-thumbnail"],
        )
    }

    /// Direct audio URL for progressive playback: ffmpeg can read it while it
    /// downloads, so playback starts in about a second instead of waiting for
    /// the whole track to be fetched and converted to mp3.
    pub fn stream_url(&self, track: &Track) -> Result<String, YtError> {
        let output = self.run(&[
            "--no-playlist",
            "--no-warnings",
            "-g",
            "-f",
            "bestaudio/best",
            &track.watch_url(),
        ])?;
        String::from_utf8_lossy(&output)
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("http"))
            .map(str::to_owned)
            .ok_or_else(|| YtError::NoAudio(track.id.clone()))
    }

    /// Audio URL plus, when the track has a real video stream, the matching
    /// video-only DASH URL, and the duration yt-dlp reports. One call resolves
    /// everything so playback and the seek bar never disagree. URLs YouTube
    /// refuses to serve are not handed out.
    pub fn stream_urls(&self, track: &Track, with_video: bool) -> Result<StreamUrls, YtError> {
        let format = if with_video {
            "bv*[height<=720]+ba/b[height<=720]/best"
        } else {
            "bestaudio/best"
        };
        let url = track.watch_url();
        let args = [
            "--no-playlist",
            "--no-warnings",
            "-g",
            "--print",
            "%(duration)s",
            "-f",
            format,
            &url,
        ];
        self.with_fallback(&args, |output| {
            let urls = parse_stream_urls(&String::from_utf8_lossy(&output), with_video)
                .ok_or_else(|| YtError::NoAudio(track.id.clone()))?;
            check_served(&urls.audio)?;
            Ok(urls)
        })
    }

    /// Run `yt-dlp` with each of [`CLIENTS`] until one gives a usable answer.
    fn with_fallback<T>(
        &self,
        args: &[&str],
        accept: impl Fn(Vec<u8>) -> Result<T, YtError>,
    ) -> Result<T, YtError> {
        let mut failure = None;
        for client in CLIENTS {
            match self.run(&[client, args].concat()).and_then(&accept) {
                Ok(found) => return Ok(found),
                Err(YtError::NotInstalled) => return Err(YtError::NotInstalled),
                // The first answer says what is wrong; later ones are the
                // fallback failing too.
                Err(err) => failure = failure.or(Some(err)),
            }
        }
        Err(failure.expect("there is at least one client"))
    }

    /// Audio URL plus the duration yt-dlp reports for the track, in seconds.
    /// One call, so callers do not need a separate metadata lookup.
    pub fn stream_url_and_duration(&self, track: &Track) -> Result<(String, Option<f64>), YtError> {
        let output = self.run(&[
            "--no-playlist",
            "--no-warnings",
            "-f",
            "bestaudio/best",
            "-g",
            "--print",
            "%(duration)s",
            &track.watch_url(),
        ])?;
        let (url, duration) = parse_stream_and_duration(&String::from_utf8_lossy(&output));
        url.map(|url| (url, duration))
            .ok_or_else(|| YtError::NoAudio(track.id.clone()))
    }

    fn download_with(
        &self,
        track: &Track,
        dir: &Path,
        template: &str,
        extra_args: &[&str],
    ) -> Result<PathBuf, YtError> {
        std::fs::create_dir_all(dir)?;
        let template = dir.join(template);
        let template = template.to_string_lossy().into_owned();
        let watch_url = track.watch_url();
        let mut args = vec![
            "-f",
            "bestaudio/best",
            "-x",
            "--audio-format",
            "mp3",
            "--no-playlist",
            "--no-warnings",
            "--no-part",
            "-o",
            &template,
            "--print",
            "after_move:filepath",
        ];
        args.extend_from_slice(extra_args);
        args.push(&watch_url);
        self.with_fallback(&args, |output| {
            String::from_utf8_lossy(&output)
                .lines()
                .last()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| YtError::NoAudio(track.id.clone()))
        })
    }

    /// Look up lyrics on lrclib.net. `Ok(None)` means "not found".
    ///
    /// A miss on the exact `/api/get` lookup falls back to `/api/search` with
    /// the track and artist names (the core `Track` has no album field).
    pub fn fetch_lyrics(&self, track: &Track) -> Result<Option<LyricsResponse>, YtError> {
        let mut url = format!(
            "https://lrclib.net/api/get?artist_name={}&track_name={}",
            urlencoding::encode(&track.artist),
            urlencoding::encode(&track.title),
        );
        if let Some(duration) = track.duration {
            url.push_str(&format!("&duration={duration}"));
        }
        if let Some(body) = http_get(&url)? {
            let lyrics = parse_lyrics_body(&body)?;
            if lyrics.synced.is_some() || lyrics.plain.is_some() {
                return Ok(Some(lyrics));
            }
        }
        self.search_lyrics(track)
    }

    fn search_lyrics(&self, track: &Track) -> Result<Option<LyricsResponse>, YtError> {
        let url = format!(
            "https://lrclib.net/api/search?track_name={}&artist_name={}",
            urlencoding::encode(&track.title),
            urlencoding::encode(&track.artist),
        );
        match http_get(&url)? {
            Some(body) => {
                let candidates = parse_lyrics_candidates(&body)?;
                Ok(select_lyrics(&candidates, &track.artist, track.duration))
            }
            None => Ok(None),
        }
    }

    /// Fetch SponsorBlock segments for a track. An empty set means none.
    pub fn fetch_skip_segments(&self, track: &Track) -> Result<SkipSegments, YtError> {
        let categories = urlencoding::encode(
            r#"["sponsor","selfpromo","intro","outro","interaction","music_offtopic"]"#,
        );
        let url = format!(
            "https://sponsor.ajay.app/api/skipSegments?videoID={}&categories={categories}",
            urlencoding::encode(&track.id)
        );
        match http_get(&url)? {
            Some(body) => parse_skip_segments(&body),
            None => Ok(SkipSegments::default()),
        }
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, YtError> {
        let mut command = oxitune_tools::command(&self.yt_dlp);
        command.args(args);
        if let Some(dir) = &self.bin_dir {
            let mut paths = vec![dir.clone()];
            paths.extend(std::env::split_paths(&oxitune_tools::search_path()));
            if let Ok(joined) = std::env::join_paths(paths) {
                command.env("PATH", joined);
            }
        }
        let output = command.output().map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => YtError::NotInstalled,
            _ => YtError::Io(err),
        })?;
        if !output.status.success() {
            return Err(YtError::CommandFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(output.stdout)
    }
}

/// Fails when the server refuses `url`, as it would refuse the player.
fn check_served(url: &str) -> Result<(), YtError> {
    match ureq::get(url).header("Range", "bytes=0-1").call() {
        Err(ureq::Error::StatusCode(code)) => Err(YtError::Http(format!(
            "YouTube refused the stream ({code})"
        ))),
        // Anything else is for the player, which reconnects on its own.
        _ => Ok(()),
    }
}

/// GET a URL. `Ok(None)` for HTTP 404.
fn http_get(url: &str) -> Result<Option<String>, YtError> {
    match ureq::get(url).call() {
        Ok(mut response) => response
            .body_mut()
            .read_to_string()
            .map(Some)
            .map_err(|err| YtError::Http(err.to_string())),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(err) => Err(YtError::Http(err.to_string())),
    }
}

fn parse_lyrics_body(body: &str) -> Result<LyricsResponse, YtError> {
    let value: Value = serde_json::from_str(body)?;
    Ok(LyricsResponse {
        synced: non_empty(value.get("syncedLyrics").and_then(Value::as_str)),
        plain: non_empty(value.get("plainLyrics").and_then(Value::as_str)),
    })
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// One entry of an lrclib `/api/search` response, trimmed to what selection
/// needs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LyricsCandidate {
    artist: String,
    duration: Option<u64>,
    instrumental: bool,
    synced: Option<String>,
    plain: Option<String>,
}

fn parse_lyrics_candidates(body: &str) -> Result<Vec<LyricsCandidate>, YtError> {
    let value: Value = serde_json::from_str(body)?;
    Ok(value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(LyricsCandidate {
                artist: entry.get("artistName")?.as_str()?.to_owned(),
                duration: entry
                    .get("duration")
                    .and_then(Value::as_f64)
                    .filter(|secs| *secs > 0.0)
                    .map(|secs| secs.round() as u64),
                instrumental: entry
                    .get("instrumental")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                synced: non_empty(entry.get("syncedLyrics").and_then(Value::as_str)),
                plain: non_empty(entry.get("plainLyrics").and_then(Value::as_str)),
            })
        })
        .collect())
}

/// Pick the best `/api/search` hit: drop instrumentals, require a
/// case-insensitive artist match, reject candidates more than 15 s away from
/// the known track duration, prefer synced lyrics, then the closest duration.
fn select_lyrics(
    candidates: &[LyricsCandidate],
    artist: &str,
    duration: Option<u64>,
) -> Option<LyricsResponse> {
    const MAX_DURATION_DIFF: u64 = 15;
    let artist = artist.trim().to_lowercase();
    let duration = duration.filter(|secs| *secs > 0);

    let candidates: Vec<&LyricsCandidate> = candidates
        .iter()
        .filter(|candidate| !candidate.instrumental)
        .filter(|candidate| candidate.artist.trim().to_lowercase() == artist)
        .filter(|candidate| match (duration, candidate.duration) {
            (Some(wanted), Some(found)) => wanted.abs_diff(found) <= MAX_DURATION_DIFF,
            _ => true,
        })
        .filter(|candidate| candidate.synced.is_some() || candidate.plain.is_some())
        .collect();

    let wants_synced = candidates
        .iter()
        .any(|candidate| candidate.synced.is_some());
    candidates
        .into_iter()
        .filter(|candidate| candidate.synced.is_some() == wants_synced)
        .min_by_key(|candidate| match (duration, candidate.duration) {
            (Some(wanted), Some(found)) => wanted.abs_diff(found),
            (Some(_), None) => u64::MAX,
            _ => 0,
        })
        .map(|candidate| LyricsResponse {
            synced: candidate.synced.clone(),
            plain: candidate.plain.clone(),
        })
}

/// Split `yt-dlp -g --print "%(duration)s"` output into stream URLs and the
/// duration. With a `bv*+ba` format the video URL comes first, then audio.
fn parse_stream_urls(output: &str, with_video: bool) -> Option<StreamUrls> {
    let mut urls = Vec::new();
    let mut duration = None;
    for line in output.lines().map(str::trim) {
        if line.starts_with("http") {
            urls.push(line.to_owned());
        } else if duration.is_none() {
            duration = line.parse::<f64>().ok().filter(|secs| *secs > 0.0);
        }
    }
    let audio = urls.last()?.clone();
    let video = (with_video && urls.len() >= 2).then(|| urls[0].clone());
    Some(StreamUrls {
        audio,
        video,
        duration,
    })
}

/// Split combined `yt-dlp -g --print %(duration)s` output into the first URL
/// and the duration. Non-numeric markers such as `NA` are ignored.
fn parse_stream_and_duration(output: &str) -> (Option<String>, Option<f64>) {
    let mut url = None;
    let mut duration = None;
    for line in output.lines().map(str::trim) {
        if line.starts_with("http") {
            if url.is_none() {
                url = Some(line.to_owned());
            }
        } else if duration.is_none() {
            duration = line.parse::<f64>().ok().filter(|secs| *secs > 0.0);
        }
    }
    (url, duration)
}

fn parse_skip_segments(body: &str) -> Result<SkipSegments, YtError> {
    let value: Value = serde_json::from_str(body)?;
    let segments = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let segment = entry.get("segment")?.as_array()?;
            Some(SkipSegment {
                start: segment.first()?.as_f64()?,
                end: segment.get(1)?.as_f64()?,
            })
        })
        .collect();
    Ok(SkipSegments::new(segments))
}

/// Join the text of every run, so "A", " & ", "B" becomes "A & B".
fn join_runs(value: &Value) -> Option<String> {
    let runs = value.get("runs")?.as_array()?;
    let text: String = runs
        .iter()
        .filter_map(|run| run.get("text").and_then(Value::as_str))
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Pull the radio queue out of an Innertube `next` response.
fn parse_related(value: &Value) -> Vec<Track> {
    value
        .pointer(
            "/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs/0/tabRenderer/content/musicQueueRenderer/content/playlistPanelRenderer/contents",
        )
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let renderer = item.get("playlistPanelVideoRenderer")?;
            if renderer.get("unplayableText").is_some() {
                return None;
            }
            let thumbnail = renderer
                .pointer("/thumbnail/thumbnails")
                .and_then(Value::as_array)
                .and_then(|thumbs| {
                    thumbs
                        .iter()
                        .rev()
                        .find_map(|thumb| thumb.get("url").and_then(Value::as_str))
                })
                .map(str::to_owned);
            // "Artist • Album • 2026" for songs, "Artist • 1M views" for videos.
            let byline = renderer
                .get("longBylineText")
                .and_then(join_runs)
                .unwrap_or_else(|| "Unknown artist".to_owned());
            let parts: Vec<&str> = byline.split(" • ").collect();
            let album = (parts.len() > 1 && !parts[1].ends_with("views")).then(|| parts[1].to_owned());
            Some(Track {
                id: renderer.get("videoId")?.as_str()?.to_owned(),
                title: cleanup_title(
                    renderer.pointer("/title/runs/0/text")?.as_str()?,
                ),
                artist: cleanup_artist(parts[0]),
                album,
                duration: renderer
                    .pointer("/lengthText/runs/0/text")
                    .or_else(|| renderer.pointer("/lengthText/simpleText"))
                    .and_then(Value::as_str)
                    .and_then(parse_duration_label),
                thumbnail,
            })
        })
        .collect()
}

/// Pull the rows out of an Innertube `search` response, wherever the sections
/// nest them.
fn parse_search(value: &Value) -> Vec<Track> {
    match value {
        Value::Object(map) => match map.get("musicResponsiveListItemRenderer") {
            Some(item) => search_row(item).into_iter().collect(),
            None => map.values().flat_map(parse_search).collect(),
        },
        Value::Array(items) => items.iter().flat_map(parse_search).collect(),
        _ => Vec::new(),
    }
}

/// A song row reads "artist • album • 3:42", a video row "artist • views • 3:42".
fn search_row(item: &Value) -> Option<Track> {
    let column = |index: usize| {
        item.pointer(&format!(
            "/flexColumns/{index}/musicResponsiveListItemFlexColumnRenderer/text"
        ))
        .and_then(join_runs)
    };
    let details = column(1).unwrap_or_default();
    let parts: Vec<&str> = details.split(" • ").collect();
    let album = (parts.len() == 3 && !parts[1].ends_with("views")).then(|| parts[1].to_owned());
    Some(Track {
        id: item
            .pointer("/playlistItemData/videoId")?
            .as_str()?
            .to_owned(),
        title: cleanup_title(&column(0)?),
        artist: cleanup_artist(parts.first().filter(|artist| !artist.is_empty())?),
        album,
        duration: parts.last().and_then(|label| parse_duration_label(label)),
        // Song art comes as a 120px square; ask for one that fits the player.
        thumbnail: item
            .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
            .and_then(best_thumbnail)
            .map(|url| url.replace("=w120-h120-", "=w544-h544-")),
    })
}

/// Shared Innertube client identity for the unauthenticated web music client.
fn client_context() -> Value {
    serde_json::json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": CLIENT_VERSION,
            "hl": "en",
            "gl": "US"
        }
    })
}

/// Pull the shelves out of an Innertube `browse` home response.
fn parse_home(value: &Value) -> Vec<HomeShelf> {
    let sections = value
        .pointer(
            "/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
        )
        .and_then(Value::as_array)
        .into_iter()
        .flatten();

    sections
        .into_iter()
        .filter_map(|section| {
            let renderer = section.get("musicCarouselShelfRenderer")?;
            let title = renderer
                .pointer("/header/musicCarouselShelfBasicHeaderRenderer/title/runs/0/text")
                .and_then(Value::as_str)
                .unwrap_or("YouTube Music");
            let items: Vec<HomeItem> = renderer
                .get("contents")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(home_item)
                .collect();
            (!items.is_empty()).then(|| HomeShelf {
                title: title.to_owned(),
                items,
            })
        })
        .collect()
}

fn home_item(value: &Value) -> Option<HomeItem> {
    if let Some(item) = value.get("musicResponsiveListItemRenderer") {
        let seed = item
            .pointer(
                "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
            )
            .or_else(|| item.pointer("/playlistItemData/videoId"))
            .and_then(Value::as_str)?;
        let title = item
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
            .or_else(|| item.pointer("/title/runs/0/text"))
            .and_then(Value::as_str)?;
        let subtitle = item
            .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
            .and_then(Value::as_str)
            .unwrap_or("Mix");
        return Some(HomeItem::Mix {
            seed: seed.to_owned(),
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            thumbnail: item
                .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
                .and_then(best_thumbnail),
        });
    }

    let item = value.get("musicTwoRowItemRenderer")?;
    let title = item.pointer("/title/runs/0/text")?.as_str()?.to_owned();
    let subtitle = item
        .pointer("/subtitle/runs/0/text")
        .and_then(Value::as_str)
        .unwrap_or("Playlist")
        .to_owned();
    let thumbnail = item
        .pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(best_thumbnail);
    if let Some(id) = item
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .and_then(|id| id.strip_prefix("VL"))
    {
        return Some(HomeItem::Playlist {
            id: id.to_owned(),
            title,
            subtitle,
            thumbnail,
        });
    }
    let seed = item
        .pointer("/navigationEndpoint/watchEndpoint/videoId")
        .and_then(Value::as_str)?;
    Some(HomeItem::Mix {
        seed: seed.to_owned(),
        title,
        subtitle,
        thumbnail,
    })
}

/// Innertube thumbnails go from smallest to largest; keep the last one.
fn best_thumbnail(thumbs: &Value) -> Option<String> {
    thumbs
        .as_array()?
        .iter()
        .rev()
        .find_map(|thumb| thumb.get("url").and_then(Value::as_str))
        .map(str::to_owned)
}

/// Parse a "3:42" / "1:02:03" label as rendered by YouTube into seconds.
fn parse_duration_label(label: &str) -> Option<u64> {
    let mut secs = 0u64;
    for part in label.split(':') {
        secs = secs * 60 + part.trim().parse::<u64>().ok()?;
    }
    (secs > 0).then_some(secs)
}

fn parse_tracks(value: &Value) -> Vec<Track> {
    value
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(parse_entry)
        .collect()
}

fn parse_entry(entry: &Value) -> Option<Track> {
    let id = entry.get("id")?.as_str()?.to_owned();
    let title = cleanup_title(entry.get("title")?.as_str()?);
    let artist = cleanup_artist(
        ["artist", "uploader", "channel"]
            .iter()
            .find_map(|key| entry.get(*key).and_then(Value::as_str))
            .unwrap_or("Unknown artist"),
    );
    let album = entry
        .get("album")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|album| !album.is_empty())
        .map(str::to_owned);
    let duration = entry
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|secs| *secs > 0.0)
        .map(|secs| secs.round() as u64);
    let thumbnail = entry
        .get("thumbnails")
        .and_then(Value::as_array)
        .and_then(|thumbs| {
            thumbs
                .iter()
                .rev()
                .find_map(|thumb| thumb.get("url").and_then(Value::as_str))
        })
        .map(str::to_owned);

    Some(Track {
        id,
        title,
        artist,
        album,
        duration,
        thumbnail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_rows() {
        let row = |id: &str, details: &str| {
            serde_json::json!({"musicResponsiveListItemRenderer": {
                "playlistItemData": {"videoId": id},
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Title"}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": details}]}}}
                ],
                "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                    {"url": "https://lh3/a=w120-h120-l90-rj"}
                ]}}}
            }})
        };
        let response = serde_json::json!({"contents": [
            row("song", "Artist • Album • 3:42"),
            {"nested": row("video", "Channel • 60M views • 1:02:03")}
        ]});
        let tracks = parse_search(&response);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].artist, "Artist");
        assert_eq!(tracks[0].album.as_deref(), Some("Album"));
        assert_eq!(tracks[0].duration, Some(222));
        assert_eq!(
            tracks[0].thumbnail.as_deref(),
            Some("https://lh3/a=w544-h544-l90-rj")
        );
        assert_eq!(tracks[1].album, None);
        assert_eq!(tracks[1].duration, Some(3723));
    }

    const SEARCH_JSON: &str = r#"{
        "id": "lofi",
        "_type": "playlist",
        "entries": [
            {
                "id": "abc123",
                "title": "Song A",
                "channel": "Channel A",
                "duration": 222.4,
                "thumbnails": [
                    {"url": "https://img/small.jpg"},
                    {"url": "https://img/large.jpg"}
                ]
            },
            {"id": "live1", "title": "Live set", "uploader": "DJ X", "duration": null},
            {"title": "no id, dropped"},
            null
        ]
    }"#;

    #[test]
    fn parses_search_entries() {
        let value: Value = serde_json::from_str(SEARCH_JSON).unwrap();
        let tracks = parse_tracks(&value);
        assert_eq!(tracks.len(), 2);

        assert_eq!(tracks[0].id, "abc123");
        assert_eq!(tracks[0].artist, "Channel A");
        assert_eq!(tracks[0].duration, Some(222));
        assert_eq!(
            tracks[0].thumbnail.as_deref(),
            Some("https://img/large.jpg")
        );

        assert_eq!(tracks[1].id, "live1");
        assert_eq!(tracks[1].artist, "DJ X");
        assert_eq!(tracks[1].duration, None);
    }

    #[test]
    fn parses_related_queue() {
        let value: Value = serde_json::from_str(
            r#"{
              "contents": {
                "singleColumnMusicWatchNextResultsRenderer": {
                  "tabbedRenderer": {
                    "watchNextTabbedResultsRenderer": {
                      "tabs": [{
                        "tabRenderer": {
                          "content": {
                            "musicQueueRenderer": {
                              "content": {
                                "playlistPanelRenderer": {
                                  "contents": [
                                    {"playlistPanelVideoRenderer": {
                                      "videoId": "seed",
                                      "title": {"runs": [{"text": "Seed song"}]},
                                      "longBylineText": {"runs": [{"text": "Artist"}, {"text": " • "}, {"text": "Album"}, {"text": " • "}, {"text": "2026"}]},
                                      "lengthText": {"runs": [{"text": "3:42"}]},
                                      "thumbnail": {"thumbnails": [{"url": "https://img/a.jpg"}, {"url": "https://img/b.jpg"}]}
                                    }},
                                    {"playlistPanelVideoRenderer": {
                                      "videoId": "next1",
                                      "title": {"runs": [{"text": "Next song"}]},
                                      "longBylineText": {"runs": [{"text": "Other artist"}]},
                                      "lengthText": {"simpleText": "1:02:03"}
                                    }},
                                    {"playlistPanelVideoRenderer": {
                                      "videoId": "blocked",
                                      "unplayableText": {"runs": [{"text": "Unavailable"}]}
                                    }},
                                    {"playlistPanelVideoRenderer": {
                                      "videoId": "no-title"
                                    }}
                                  ]
                                }
                              }
                            }
                          }
                        }
                      }]
                    }
                  }
                }
              }
            }"#,
        )
        .unwrap();

        let tracks = parse_related(&value);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id, "seed");
        assert_eq!(tracks[0].artist, "Artist");
        assert_eq!(tracks[0].album.as_deref(), Some("Album"));
        assert_eq!(tracks[0].duration, Some(222));
        assert_eq!(tracks[0].thumbnail.as_deref(), Some("https://img/b.jpg"));
        assert_eq!(tracks[1].id, "next1");
        assert_eq!(tracks[1].artist, "Other artist");
        assert_eq!(tracks[1].duration, Some(3723));
    }

    #[test]
    fn parses_duration_labels() {
        assert_eq!(parse_duration_label("3:42"), Some(222));
        assert_eq!(parse_duration_label("1:02:03"), Some(3723));
        assert_eq!(parse_duration_label("0:00"), None);
        assert_eq!(parse_duration_label("live"), None);
    }

    #[test]
    fn missing_entries_is_empty() {
        let value: Value = serde_json::from_str(r#"{"_type": "playlist"}"#).unwrap();
        assert!(parse_tracks(&value).is_empty());
    }

    #[test]
    fn parses_lyrics_body() {
        let body = r#"{"syncedLyrics": "[00:01.00]Hi", "plainLyrics": "Hi"}"#;
        let lyrics = parse_lyrics_body(body).unwrap();
        assert_eq!(lyrics.synced.as_deref(), Some("[00:01.00]Hi"));
        assert_eq!(lyrics.plain.as_deref(), Some("Hi"));

        let body = r#"{"syncedLyrics": null, "plainLyrics": "Hi"}"#;
        let lyrics = parse_lyrics_body(body).unwrap();
        assert_eq!(lyrics.synced, None);
    }

    fn candidate(
        artist: &str,
        duration: Option<u64>,
        synced: Option<&str>,
        plain: Option<&str>,
    ) -> LyricsCandidate {
        LyricsCandidate {
            artist: artist.to_owned(),
            duration,
            instrumental: false,
            synced: synced.map(str::to_owned),
            plain: plain.map(str::to_owned),
        }
    }

    #[test]
    fn lyrics_search_prefers_nearest_synced_hit() {
        let candidates = vec![
            candidate("Other artist", Some(200), Some("other"), None),
            candidate("Artist", Some(200), None, Some("plain")),
            candidate("ARTIST", Some(206), Some("close"), Some("plain close")),
            candidate("Artist", Some(230), Some("too far"), None),
        ];
        let selected = select_lyrics(&candidates, "artist", Some(200)).unwrap();
        assert_eq!(selected.synced.as_deref(), Some("close"));
        assert_eq!(selected.plain.as_deref(), Some("plain close"));
    }

    #[test]
    fn lyrics_search_drops_instrumental_and_falls_back_to_plain() {
        let candidates = vec![
            LyricsCandidate {
                instrumental: true,
                ..candidate("Artist", Some(200), Some("instrumental"), None)
            },
            candidate("Artist", Some(199), None, Some("plain")),
        ];
        let selected = select_lyrics(&candidates, "Artist", Some(200)).unwrap();
        assert_eq!(selected.synced, None);
        assert_eq!(selected.plain.as_deref(), Some("plain"));
    }

    #[test]
    fn parses_lyrics_search_candidates() {
        let body = r#"[
            {"artistName": "A", "duration": 200.4, "instrumental": false,
             "syncedLyrics": "[00:01.00]Hi", "plainLyrics": "Hi"},
            {"artistName": "B", "duration": null, "instrumental": true,
             "syncedLyrics": null, "plainLyrics": null},
            {"artistName": "C", "duration": 42, "syncedLyrics": "  ", "plainLyrics": ""}
        ]"#;
        let candidates = parse_lyrics_candidates(body).unwrap();
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0].duration, Some(200));
        assert!(candidates[1].instrumental);
        assert_eq!(candidates[2].synced, None);
        assert_eq!(candidates[2].plain, None);
    }

    #[test]
    fn parses_stream_urls_with_duration() {
        let out = "213\nhttps://rr.example/video\nhttps://rr.example/audio\n";
        let urls = parse_stream_urls(out, true).unwrap();
        assert_eq!(urls.video.as_deref(), Some("https://rr.example/video"));
        assert_eq!(urls.audio, "https://rr.example/audio");
        assert_eq!(urls.duration, Some(213.0));

        let urls = parse_stream_urls("https://rr.example/audio\nNA\n", false).unwrap();
        assert_eq!(urls.video, None);
        assert_eq!(urls.duration, None);

        assert!(parse_stream_urls("NA\n", false).is_none());
    }

    #[test]
    fn parses_stream_url_and_duration_output() {
        let (url, duration) = parse_stream_and_duration("https://rr.example/audio\n212.5\n");
        assert_eq!(url.as_deref(), Some("https://rr.example/audio"));
        assert_eq!(duration, Some(212.5));

        let (url, duration) = parse_stream_and_duration("NA\nhttps://rr.example/live\n");
        assert_eq!(url.as_deref(), Some("https://rr.example/live"));
        assert_eq!(duration, None);
    }

    #[test]
    fn parses_skip_segments() {
        let body = r#"[
            {"category": "sponsor", "segment": [30.0, 45.5]},
            {"category": "intro", "segment": [0.0, 8.0]},
            {"category": "broken"}
        ]"#;
        let segments = parse_skip_segments(body).unwrap();
        assert_eq!(segments.segments().len(), 2);
        assert_eq!(segments.skip_to(35.0), Some(45.5));
    }

    #[test]
    #[ignore = "requires network"]
    fn searches_youtube_music() {
        let ytmusic = YtMusic::default();
        let tracks = ytmusic.search("lofi hip hop", 3).unwrap();
        assert!(!tracks.is_empty());
        assert!(tracks.iter().all(|track| !track.id.is_empty()));
    }

    #[test]
    #[ignore = "requires network, yt-dlp and ffmpeg"]
    fn downloads_real_audio() {
        // "Me at the zoo": short, stable, public video.
        let track = Track::new("jNQXAC9IVRw", "Me at the zoo", "jawed");
        let dir = std::env::temp_dir().join("oxitune-test-cache");
        let ytmusic = YtMusic::default();
        let path = ytmusic.download_audio(&track, &dir).unwrap();
        assert!(path.is_file());
        assert_eq!(path.extension().unwrap(), "mp3");
        assert_eq!(path.file_name().unwrap(), "jNQXAC9IVRw.mp3");

        // User-facing downloads are named after the title, not the id.
        let named_dir = dir.join("named");
        let named = ytmusic.download_audio_named(&track, &named_dir).unwrap();
        let name = named.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.contains("Me at the zoo"), "unexpected name: {name}");
        assert!(
            name.ends_with("jNQXAC9IVRw].mp3"),
            "unexpected name: {name}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "requires network and yt-dlp on PATH"]
    fn loads_related_radio() {
        let ytmusic = YtMusic::default();
        let seed = Track::new("jNQXAC9IVRw", "Me at the zoo", "jawed");
        let related = ytmusic.related(&seed).unwrap();
        assert!(!related.is_empty());
        assert!(related.iter().all(|track| track.id != seed.id));
    }

    #[test]
    #[ignore = "requires network and yt-dlp on PATH"]
    fn imports_a_playlist_url() {
        let ytmusic = YtMusic::default();
        let tracks = ytmusic
            .import_playlist("https://www.youtube.com/playlist?list=PLBCF2DAC6FFB574DE")
            .unwrap();
        assert!(!tracks.is_empty());
    }

    #[test]
    fn rejects_non_http_playlist_urls() {
        let ytmusic = YtMusic::default();
        assert!(matches!(
            ytmusic.import_playlist("file:///etc/passwd"),
            Err(YtError::InvalidUrl(_))
        ));
    }

    #[test]
    #[ignore = "requires network"]
    fn fetches_online_services() {
        let ytmusic = YtMusic::default();
        let track = Track::new("jNQXAC9IVRw", "Me at the zoo", "jawed");
        // Both must at least answer without error; content may be absent.
        ytmusic.fetch_skip_segments(&track).unwrap();
        let _ = ytmusic.fetch_lyrics(&track).unwrap();
    }
}

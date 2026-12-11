//! Background worker: all yt-dlp and HTTP calls stay off the UI thread.

use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

use oxitune_core::{SkipSegments, Track};
use oxitune_ytmusic::{LyricsResponse, YtMusic};

use crate::update::{self, Release};

pub enum Command {
    Search {
        query: String,
        limit: u32,
    },
    /// Resolve stream URLs for the track (audio, plus video when requested).
    Prepare {
        track: Track,
        video: bool,
    },
    /// Resolve the next track's URLs while the current one plays.
    Prefetch {
        track: Track,
        video: bool,
    },
    /// Download the track as mp3 into `dir` (the user's music folder).
    DownloadTo {
        track: Track,
        dir: PathBuf,
    },
    FetchLyrics(Track),
    FetchSkipSegments(Track),
    /// Load the radio mix around `track` for autoplay.
    FetchRelated(Track),
    ImportPlaylist(String),
    /// Shelves for the Home view.
    FetchHome,
    CheckUpdate {
        /// Asked for by the user, who then wants to hear the answer.
        manual: bool,
    },
    InstallUpdate(Release),
    Discover(Vec<Track>),
}

pub enum Event {
    SearchDone(Result<Vec<Track>, String>),
    TrackReady {
        track: Track,
        result: Result<PathBuf, String>,
    },
    /// A direct audio URL is ready for progressive playback.
    StreamReady {
        track: Track,
        result: Result<oxitune_ytmusic::StreamUrls, String>,
    },
    /// URLs resolved ahead of time for a track that was next in the queue.
    Prefetched {
        track: Track,
        result: Result<oxitune_ytmusic::StreamUrls, String>,
    },
    Downloaded {
        track: Track,
        result: Result<PathBuf, String>,
    },
    LyricsReady {
        track: Track,
        result: Result<Option<LyricsResponse>, String>,
    },
    SkipSegmentsReady {
        track: Track,
        result: Result<SkipSegments, String>,
    },
    RelatedReady {
        track: Track,
        result: Result<Vec<Track>, String>,
    },
    PlaylistImported(Result<Vec<Track>, String>),
    /// Radio picks around the seeds, mixed one seed at a time.
    DiscoverReady(Vec<Track>),
    UpdateChecked {
        manual: bool,
        result: Result<Option<Release>, String>,
    },
    /// The executable was replaced; restart from this path.
    UpdateInstalled(Result<PathBuf, String>),
    HomeReady(Result<Vec<oxitune_ytmusic::HomeShelf>, String>),
}

/// Handle to the yt-dlp worker thread.
pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Worker {
    pub fn spawn(yt_dlp: PathBuf, bin_dir: Option<PathBuf>, cache_dir: PathBuf) -> Self {
        let (command_tx, command_rx) = mpsc::channel::<Command>();
        let (event_tx, event_rx) = mpsc::channel::<Event>();

        thread::Builder::new()
            .name("ytmusic-worker".to_owned())
            .spawn(move || {
                let ytmusic = match bin_dir {
                    Some(dir) => YtMusic::new(yt_dlp).with_bin_dir(dir),
                    None => YtMusic::new(yt_dlp),
                };
                // One thread per command: a slow yt-dlp lookup (prefetch,
                // download) must not delay the track the user just clicked.
                while let Ok(command) = command_rx.recv() {
                    let ytmusic = ytmusic.clone();
                    let cache_dir = cache_dir.clone();
                    let event_tx = event_tx.clone();
                    thread::spawn(move || {
                        let event = match command {
                            Command::Search { query, limit } => Event::SearchDone(
                                ytmusic.search(&query, limit).map_err(|err| err.to_string()),
                            ),
                            Command::Prepare { track, video } => {
                                // Cached files start instantly; otherwise resolve a
                                // direct URL and stream it, falling back to a full
                                // download if the stream URL cannot be resolved.
                                let cached = cache_dir.join(format!("{}.mp3", track.id));
                                if cached.is_file() {
                                    Event::TrackReady {
                                        track,
                                        result: Ok(cached),
                                    }
                                } else {
                                    match ytmusic.stream_urls(&track, video) {
                                        Ok(urls) => Event::StreamReady {
                                            track,
                                            result: Ok(urls),
                                        },
                                        Err(stream_err) => {
                                            let result = ytmusic
                                                .download_audio(&track, &cache_dir)
                                                .map_err(|err| {
                                                    format!("{stream_err}; download failed: {err}")
                                                });
                                            Event::TrackReady { track, result }
                                        }
                                    }
                                }
                            }
                            Command::Prefetch { track, video } => {
                                // Cached files need no URL; Prepare will find them.
                                if cache_dir.join(format!("{}.mp3", track.id)).is_file() {
                                    return;
                                }
                                let result = ytmusic
                                    .stream_urls(&track, video)
                                    .map_err(|err| err.to_string());
                                Event::Prefetched { track, result }
                            }
                            Command::DownloadTo { track, dir } => {
                                let result = ytmusic
                                    .download_audio_named(&track, &dir)
                                    .map_err(|err| err.to_string());
                                Event::Downloaded { track, result }
                            }
                            Command::FetchLyrics(track) => {
                                let result =
                                    ytmusic.fetch_lyrics(&track).map_err(|err| err.to_string());
                                Event::LyricsReady { track, result }
                            }
                            Command::FetchSkipSegments(track) => {
                                let result = ytmusic
                                    .fetch_skip_segments(&track)
                                    .map_err(|err| err.to_string());
                                Event::SkipSegmentsReady { track, result }
                            }
                            Command::FetchRelated(track) => {
                                let result = ytmusic.related(&track).map_err(|err| err.to_string());
                                Event::RelatedReady { track, result }
                            }
                            Command::ImportPlaylist(url) => Event::PlaylistImported(
                                ytmusic.import_playlist(&url).map_err(|err| err.to_string()),
                            ),
                            Command::Discover(seeds) => {
                                // A seed that fails only leaves the shelf shorter.
                                let radios: Vec<Vec<Track>> = seeds
                                    .iter()
                                    .filter_map(|seed| ytmusic.related(seed).ok())
                                    .collect();
                                let longest = radios.iter().map(Vec::len).max().unwrap_or(0);
                                Event::DiscoverReady(
                                    (0..longest)
                                        .flat_map(|i| radios.iter().filter_map(move |r| r.get(i)))
                                        .cloned()
                                        .collect(),
                                )
                            }
                            Command::CheckUpdate { manual } => Event::UpdateChecked {
                                manual,
                                result: update::check(),
                            },
                            Command::InstallUpdate(release) => {
                                Event::UpdateInstalled(update::install(&release))
                            }
                            Command::FetchHome => {
                                Event::HomeReady(ytmusic.home().map_err(|err| err.to_string()))
                            }
                        };
                        let _ = event_tx.send(event);
                    });
                }
            })
            .expect("failed to spawn ytmusic worker thread");

        Self {
            commands: command_tx,
            events: event_rx,
        }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

/// Where "download track" saves files when the user has not picked a folder.
pub fn default_download_dir() -> PathBuf {
    dirs::audio_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Oxitune")
}

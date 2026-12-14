//! Background worker: all yt-dlp and HTTP calls stay off the UI thread.

use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    sync::{Arc, Mutex, RwLock},
    thread,
};

use oxitune_core::{SkipSegments, Track};
use oxitune_tools::{Tool, ytdlp};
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
    /// Look for missing programs and, when asked, bring yt-dlp up to date.
    CheckTools {
        update: bool,
    },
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
        urls: Option<oxitune_ytmusic::StreamUrls>,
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
        result: Result<update::Check, String>,
    },
    /// The executable was replaced; restart from this path.
    UpdateInstalled(Result<PathBuf, String>),
    ToolsChecked {
        missing: Vec<Tool>,
        yt_dlp: Option<String>,
        /// The version just installed, or why that failed.
        updated: Result<Option<String>, String>,
    },
    HomeReady(Result<Vec<oxitune_ytmusic::HomeShelf>, String>),
}

type Job = Box<dyn FnOnce() + Send>;

/// Only the newest waiting request of each kind can still affect playback.
/// A separate limit per kind keeps prefetch and metadata off the playback path.
#[derive(Default)]
struct Latest {
    running: usize,
    waiting: Option<Job>,
}

impl Latest {
    fn submit(state: &Arc<Mutex<Self>>, limit: usize, mut job: Job) {
        let mut slots = state.lock().unwrap();
        if slots.running >= limit {
            slots.waiting = Some(job);
            return;
        }
        slots.running += 1;
        drop(slots);
        let state = Arc::clone(state);
        thread::spawn(move || {
            loop {
                job();
                let mut slots = state.lock().unwrap();
                match slots.waiting.take() {
                    Some(next) => job = next,
                    None => {
                        slots.running -= 1;
                        break;
                    }
                }
            }
        });
    }
}

/// Handle to the yt-dlp worker thread.
pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Worker {
    /// `app_dir` holds programs shipped beside the app; `tools_dir` is where
    /// the managed `yt-dlp` lives.
    pub fn spawn(app_dir: Option<PathBuf>, tools_dir: PathBuf, cache_dir: PathBuf) -> Self {
        let (command_tx, command_rx) = mpsc::channel::<Command>();
        let (event_tx, event_rx) = mpsc::channel::<Event>();

        // Nothing is running yet, so superseded versions can go.
        ytdlp::prune(&tools_dir);
        // A first guess without starting any program; `CheckTools` refines it.
        let name = format!("yt-dlp{}", std::env::consts::EXE_SUFFIX);
        let yt_dlp = Arc::new(RwLock::new(
            ytdlp::managed(&tools_dir)
                .map(|installed| installed.path)
                .or_else(|| {
                    let beside = app_dir.as_ref()?.join(&name);
                    beside.is_file().then_some(beside)
                })
                .unwrap_or_else(|| PathBuf::from(name)),
        ));

        thread::Builder::new()
            .name("ytmusic-worker".to_owned())
            .spawn(move || {
                let [prepare, prefetch, lyrics, segments, related] =
                    std::array::from_fn(|_| Arc::new(Mutex::new(Latest::default())));
                while let Ok(command) = command_rx.recv() {
                    let lane = match &command {
                        Command::Prepare { .. } => Some((&prepare, 2)),
                        Command::Prefetch { .. } => Some((&prefetch, 1)),
                        Command::FetchLyrics(_) => Some((&lyrics, 1)),
                        Command::FetchSkipSegments(_) => Some((&segments, 1)),
                        Command::FetchRelated(_) => Some((&related, 1)),
                        _ => None,
                    };
                    let mut ytmusic =
                        YtMusic::new(yt_dlp.read().expect("yt-dlp path poisoned").clone());
                    if let Some(dir) = &app_dir {
                        ytmusic = ytmusic.with_bin_dir(dir);
                    }
                    let app_dir = app_dir.clone();
                    let tools_dir = tools_dir.clone();
                    let yt_dlp = yt_dlp.clone();
                    let cache_dir = cache_dir.clone();
                    let event_tx = event_tx.clone();
                    let job = move || {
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
                                let urls = if cache_dir.join(format!("{}.mp3", track.id)).is_file()
                                {
                                    None
                                } else {
                                    ytmusic.stream_urls(&track, video).ok()
                                };
                                Event::Prefetched { track, urls }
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
                            Command::CheckTools { update } => {
                                let app_dir = app_dir.as_deref();
                                oxitune_tools::refresh_search_path();
                                let missing = oxitune_tools::missing(app_dir);
                                let mut current = ytdlp::newest(&tools_dir, app_dir);
                                let use_now = |path: PathBuf| {
                                    *yt_dlp.write().expect("yt-dlp path poisoned") = path;
                                };
                                if let Some(installed) = &current {
                                    use_now(installed.path.clone());
                                }
                                let version = current.as_ref().map(|c| c.version.as_str());
                                let updated = if update {
                                    ytdlp::update(&tools_dir, version)
                                } else {
                                    Ok(None)
                                };
                                let updated = updated.map(|new| {
                                    new.map(|installed| {
                                        use_now(installed.path.clone());
                                        current = Some(installed.clone());
                                        installed.version
                                    })
                                });
                                Event::ToolsChecked {
                                    missing,
                                    yt_dlp: current.map(|installed| installed.version),
                                    updated,
                                }
                            }
                            Command::FetchHome => {
                                Event::HomeReady(ytmusic.home().map_err(|err| err.to_string()))
                            }
                        };
                        let _ = event_tx.send(event);
                    };
                    if let Some((state, limit)) = lane {
                        Latest::submit(state, limit, Box::new(job));
                    } else {
                        // Downloads, imports and updates must never be superseded.
                        thread::spawn(job);
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn busy_lane_keeps_the_last_selection_and_other_lanes_progress() {
        let playback = Arc::new(Mutex::new(Latest::default()));
        let metadata = Arc::new(Mutex::new(Latest::default()));
        let (tx, results) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        Latest::submit(&playback, 1, Box::new(move || gate.recv().unwrap()));
        for title in ["skipped", "selected"] {
            let tx = tx.clone();
            Latest::submit(&playback, 1, Box::new(move || tx.send(title).unwrap()));
        }
        Latest::submit(&metadata, 1, Box::new(move || tx.send("lyrics").unwrap()));
        assert_eq!(results.recv_timeout(timeout).unwrap(), "lyrics");
        release.send(()).unwrap();
        assert_eq!(results.recv_timeout(timeout).unwrap(), "selected");
        assert_eq!(
            results.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}

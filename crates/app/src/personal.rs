//! Keeps the listening history on disk and turns it into home shelves.

use std::{collections::HashSet, path::PathBuf, time::Instant};

use chrono::Timelike;
use oxitune_core::{History, Lang, Play, Taste, Track, primary_artist};
use oxitune_ytmusic::{HomeItem, HomeShelf};

use crate::i18n::tr;

const SHELF: usize = 20;

pub struct Habits {
    history: History,
    path: PathBuf,
    /// Track being listened to and the seconds of it actually heard.
    current: Option<(Track, f64)>,
    ticked_at: Instant,
    /// Radio picks around the favourites, for the discovery shelf.
    pub discover: Vec<Track>,
}

impl Habits {
    pub fn load(path: PathBuf) -> Self {
        let history = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        Self {
            history,
            path,
            current: None,
            ticked_at: Instant::now(),
            discover: Vec::new(),
        }
    }

    /// A track started playing; the one before it is written down.
    pub fn start(&mut self, track: Track) {
        self.finish();
        // Dropped files have no radio to learn from.
        if !track.id.starts_with("local:") {
            self.current = Some((track, 0.0));
        }
    }

    /// Forget the listen in progress without writing it down.
    pub fn discard(&mut self) {
        self.current = None;
    }

    /// Call every frame. `speed` is the playback speed while audible, else 0.
    pub fn tick(&mut self, speed: f64) {
        // Capped so that a suspended machine does not count as listening.
        let elapsed = self.ticked_at.elapsed().as_secs_f64().min(2.0);
        self.ticked_at = Instant::now();
        if let Some((_, heard)) = &mut self.current {
            *heard += elapsed * speed;
        }
    }

    /// Write down the current listen. True when the history changed.
    pub fn finish(&mut self) -> bool {
        let Some((track, heard)) = self.current.take() else {
            return false;
        };
        if heard < 2.0 {
            return false;
        }
        let (at, hour) = now();
        self.history.record(Play {
            track,
            at,
            played_secs: heard as u32,
            hour,
        });
        self.save();
        true
    }

    pub fn clear(&mut self) {
        self.current = None;
        self.discover.clear();
        self.history.clear();
        self.save();
    }

    /// Written beside the old file and renamed, so a crash cannot truncate it.
    fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let temporary = self.path.with_extension("tmp");
        if let Ok(json) = serde_json::to_string(&self.history)
            && std::fs::write(&temporary, json).is_ok()
        {
            let _ = std::fs::rename(&temporary, &self.path);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.history.is_empty()
    }

    pub fn taste(&self) -> Taste {
        let (at, hour) = now();
        Taste::new(&self.history, at, hour)
    }

    /// Full details for a card of a personal shelf.
    pub fn track(&self, id: &str) -> Option<Track> {
        self.history
            .track(id)
            .or_else(|| self.discover.iter().find(|track| track.id == id))
            .cloned()
    }

    pub fn shelves(&self, lang: Lang) -> Vec<HomeShelf> {
        let taste = self.taste();
        let song = |track: Track| HomeItem::Mix {
            seed: track.id,
            title: track.title,
            subtitle: track.artist,
            thumbnail: track.thumbnail,
        };
        let artist = |track: Track| HomeItem::Mix {
            seed: track.id,
            title: format!("Mix {}", primary_artist(&track.artist)),
            subtitle: "Radio".to_owned(),
            thumbnail: track.thumbnail,
        };
        let mut seen = HashSet::new();
        let again = taste.listen_again(SHELF);
        let mut usual = taste.for_this_time(SHELF);
        // With a short history both shelves hold the same songs.
        if usual.len() == again.len() && usual.iter().all(|track| again.contains(track)) {
            usual.clear();
        }
        let fresh = self
            .discover
            .iter()
            .filter(|track| !taste.knows(&track.id) && seen.insert(track.id.clone()))
            .take(SHELF)
            .cloned();

        [
            (
                tr(lang, "Listen again", "Nghe lại"),
                again.into_iter().map(song).collect(),
            ),
            (
                tr(lang, "Your usual at this hour", "Hay nghe lúc này"),
                usual.into_iter().map(song).collect(),
            ),
            (
                tr(lang, "Mixed for you", "Mix cho bạn"),
                taste.top_artists(6).into_iter().map(artist).collect(),
            ),
            (
                tr(lang, "Discover", "Khám phá"),
                fresh.map(song).collect::<Vec<_>>(),
            ),
        ]
        .into_iter()
        .filter(|(_, items): &(_, Vec<HomeItem>)| !items.is_empty())
        .map(|(title, items)| HomeShelf {
            title: title.to_owned(),
            items,
        })
        .collect()
    }
}

/// Unix seconds and the local hour.
fn now() -> (u64, u8) {
    let now = chrono::Local::now();
    (now.timestamp().max(0) as u64, now.hour() as u8)
}

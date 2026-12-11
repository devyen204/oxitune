//! Listening history and the taste it implies: what to offer again, and how to
//! order a radio. Pure logic; the app owns the clock and the file.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::Track;

const KEEP: usize = 5000;
const DAY: u64 = 86_400;
const HALF_LIFE_DAYS: f64 = 30.0;
const SAME_TIME_BOOST: f64 = 1.5;
/// Heard this long (or half of the song) counts as a full listen.
const FULL_LISTEN_SECS: u32 = 240;
/// Left before this counts against the song.
const EARLY_SKIP_SECS: u32 = 30;
const AGAIN_DAYS: u64 = 14;
const JUST_HEARD_SECS: u64 = 3 * 3600;
/// A time-of-day shelf with fewer songs than this says nothing yet.
const MIN_TIME_SHELF: usize = 5;
const MAX_FAMILIAR: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Play {
    pub track: Track,
    /// Unix seconds.
    pub at: u64,
    pub played_secs: u32,
    /// Local hour of day, 0..24.
    pub hour: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct History {
    plays: Vec<Play>,
}

impl History {
    pub fn record(&mut self, play: Play) {
        self.plays.push(play);
        let excess = self.plays.len().saturating_sub(KEEP);
        self.plays.drain(..excess);
    }

    pub fn clear(&mut self) {
        self.plays.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.plays.is_empty()
    }

    /// The latest known details of a track that was played before.
    pub fn track(&self, id: &str) -> Option<&Track> {
        self.plays
            .iter()
            .rev()
            .map(|play| &play.track)
            .find(|track| track.id == id)
    }
}

/// +1 for a full listen, -1 for an early skip, a little for anything between.
fn verdict(play: &Play) -> f64 {
    let half = play
        .track
        .duration
        .is_some_and(|total| u64::from(play.played_secs) * 2 >= total);
    if half || play.played_secs >= FULL_LISTEN_SECS {
        1.0
    } else if play.played_secs < EARLY_SKIP_SECS {
        -1.0
    } else {
        0.3
    }
}

/// Morning, afternoon, evening, night.
fn time_of_day(hour: u8) -> u8 {
    match hour {
        5..11 => 0,
        11..17 => 1,
        17..22 => 2,
        _ => 3,
    }
}

/// The lead name of a credit, so that "A & B" also counts for "A".
pub fn primary_artist(artist: &str) -> &str {
    artist.split(['&', ',']).next().unwrap_or(artist).trim()
}

fn artist_key(artist: &str) -> String {
    primary_artist(artist).to_lowercase()
}

struct Stat {
    track: Track,
    score: f64,
    /// Score of the plays made at the current time of day only.
    now_score: f64,
    last_at: u64,
    early_skips: u32,
    full_listens: u32,
}

/// The history summed up per track and per artist, as of one moment.
pub struct Taste {
    stats: HashMap<String, Stat>,
    artists: HashMap<String, f64>,
    now: u64,
}

impl Taste {
    pub fn new(history: &History, now: u64, hour: u8) -> Self {
        let mut stats: HashMap<String, Stat> = HashMap::new();
        let mut artists: HashMap<String, f64> = HashMap::new();
        for play in &history.plays {
            let age_days = now.saturating_sub(play.at) as f64 / DAY as f64;
            let decay = 0.5_f64.powf(age_days / HALF_LIFE_DAYS);
            let same_time = time_of_day(play.hour) == time_of_day(hour);
            let verdict = verdict(play);
            let value = verdict * decay * if same_time { SAME_TIME_BOOST } else { 1.0 };

            *artists.entry(artist_key(&play.track.artist)).or_default() += value;
            let stat = stats.entry(play.track.id.clone()).or_insert_with(|| Stat {
                track: play.track.clone(),
                score: 0.0,
                now_score: 0.0,
                last_at: 0,
                early_skips: 0,
                full_listens: 0,
            });
            stat.track = play.track.clone();
            stat.score += value;
            if same_time {
                stat.now_score += value;
            }
            stat.last_at = stat.last_at.max(play.at);
            stat.early_skips += u32::from(verdict < 0.0);
            stat.full_listens += u32::from(verdict >= 1.0);
        }
        Self {
            stats,
            artists,
            now,
        }
    }

    pub fn knows(&self, id: &str) -> bool {
        self.stats.contains_key(id)
    }

    /// Tracks passing `value` with a positive number, best first.
    fn best(&self, limit: usize, value: impl Fn(&Stat) -> f64) -> Vec<Track> {
        let mut found: Vec<(f64, &Stat)> = self
            .stats
            .values()
            .map(|stat| (value(stat), stat))
            .filter(|(value, _)| *value > 0.0)
            .collect();
        found.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.track.id.cmp(&b.1.track.id))
        });
        found
            .into_iter()
            .take(limit)
            .map(|(_, stat)| stat.track.clone())
            .collect()
    }

    /// Liked recently, newest first.
    pub fn listen_again(&self, limit: usize) -> Vec<Track> {
        self.best(limit, |stat| {
            let recent = self.now.saturating_sub(stat.last_at) <= AGAIN_DAYS * DAY;
            if recent && stat.score > 0.0 {
                stat.last_at as f64
            } else {
                0.0
            }
        })
    }

    /// What usually plays at this time of day.
    pub fn for_this_time(&self, limit: usize) -> Vec<Track> {
        let tracks = self.best(limit, |stat| stat.now_score);
        if tracks.len() < MIN_TIME_SHELF {
            Vec::new()
        } else {
            tracks
        }
    }

    pub fn favourites(&self, limit: usize) -> Vec<Track> {
        self.best(limit, |stat| stat.score)
    }

    /// The favourite track of each of the most played artists.
    pub fn top_artists(&self, limit: usize) -> Vec<Track> {
        let mut seen = HashSet::new();
        let mut best_of: Vec<Track> = self
            .favourites(usize::MAX)
            .into_iter()
            .filter(|track| seen.insert(artist_key(&track.artist)))
            .collect();
        best_of.sort_by(|a, b| self.artist_score(b).total_cmp(&self.artist_score(a)));
        best_of.retain(|track| self.artist_score(track) > 0.0);
        best_of.truncate(limit);
        best_of
    }

    fn artist_score(&self, track: &Track) -> f64 {
        self.artists
            .get(&artist_key(&track.artist))
            .copied()
            .unwrap_or(0.0)
    }

    fn disliked(&self, id: &str) -> bool {
        self.stats
            .get(id)
            .is_some_and(|stat| stat.early_skips >= 2 && stat.full_listens == 0)
    }

    fn just_heard(&self, id: &str) -> bool {
        self.stats
            .get(id)
            .is_some_and(|stat| self.now.saturating_sub(stat.last_at) < JUST_HEARD_SECS)
    }

    /// Reorder a radio around the taste: familiar artists and songs first,
    /// rejected and just-heard ones out, a few favourites by the same artists
    /// mixed in. Without history the radio is returned untouched.
    pub fn rank(&self, radio: Vec<Track>, playing: &str) -> Vec<Track> {
        if self.stats.is_empty() {
            return radio;
        }
        let offered: HashSet<&str> = radio.iter().map(|track| track.id.as_str()).collect();
        let radio_artists: HashSet<String> = radio
            .iter()
            .map(|track| artist_key(&track.artist))
            .collect();
        let familiar: Vec<Track> = self
            .favourites(usize::MAX)
            .into_iter()
            .filter(|track| {
                track.id != playing
                    && !offered.contains(track.id.as_str())
                    && radio_artists.contains(&artist_key(&track.artist))
                    && !self.just_heard(&track.id)
            })
            .take(MAX_FAMILIAR)
            .collect();

        let top_artist = self.artists.values().copied().fold(1.0, f64::max);
        let top_track = self.stats.values().map(|s| s.score).fold(1.0, f64::max);
        let weight = |track: &Track, position: f64| {
            let artist = (self.artist_score(track) / top_artist).clamp(-1.0, 1.0);
            let own = self.stats.get(&track.id).map_or(0.0, |stat| stat.score);
            position + 2.0 * artist + (own / top_track).clamp(-1.0, 1.0)
        };

        let count = radio.len() as f64;
        let mut ranked: Vec<(f64, Track)> = radio
            .iter()
            .enumerate()
            .filter(|(_, track)| !self.disliked(&track.id) && !self.just_heard(&track.id))
            .map(|(index, track)| (weight(track, 1.0 - index as f64 / count), track.clone()))
            .collect();
        ranked.extend(
            familiar
                .into_iter()
                .map(|track| (weight(&track, 0.5), track)),
        );
        if ranked.is_empty() {
            // Never leave the radio silent.
            return radio;
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        spread_artists(ranked.into_iter().map(|(_, track)| track).collect())
    }
}

/// No more than two songs of one artist in a row, when others are left.
fn spread_artists(mut waiting: VecDeque<Track>) -> Vec<Track> {
    let mut out: Vec<Track> = Vec::with_capacity(waiting.len());
    while !waiting.is_empty() {
        let blocked = match out.as_slice() {
            [.., a, b] if artist_key(&a.artist) == artist_key(&b.artist) => {
                Some(artist_key(&b.artist))
            }
            _ => None,
        };
        let pick = waiting
            .iter()
            .position(|track| blocked.as_deref() != Some(&artist_key(&track.artist)))
            .unwrap_or(0);
        out.extend(waiting.remove(pick));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000 * DAY;

    fn track(id: &str, artist: &str) -> Track {
        let mut track = Track::new(id, id, artist);
        track.duration = Some(200);
        track
    }

    fn play(history: &mut History, id: &str, artist: &str, days_ago: u64, secs: u32, hour: u8) {
        history.record(Play {
            track: track(id, artist),
            at: NOW - days_ago * DAY,
            played_secs: secs,
            hour,
        });
    }

    fn ids(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|track| track.id.as_str()).collect()
    }

    #[test]
    fn tells_a_listen_from_a_skip() {
        let mut history = History::default();
        for (id, secs) in [("full", 100), ("half-way", 60), ("skipped", 10)] {
            play(&mut history, id, id, 1, secs, 9);
        }
        let taste = Taste::new(&history, NOW, 9);
        assert_eq!(ids(&taste.favourites(9)), ["full", "half-way"]);
    }

    #[test]
    fn old_plays_fade_and_the_time_of_day_counts() {
        let mut history = History::default();
        play(&mut history, "old", "a", 90, 200, 9);
        play(&mut history, "new", "b", 1, 200, 20);
        assert_eq!(
            ids(&Taste::new(&history, NOW, 9).favourites(9)),
            ["new", "old"]
        );
        assert_eq!(ids(&Taste::new(&history, NOW, 9).listen_again(9)), ["new"]);
        // Fewer than five songs: no time-of-day shelf yet.
        assert!(Taste::new(&history, NOW, 9).for_this_time(9).is_empty());
        for id in ["m1", "m2", "m3", "m4"] {
            play(&mut history, id, id, 1, 200, 8);
        }
        let morning = Taste::new(&history, NOW, 9).for_this_time(9);
        assert_eq!(morning.len(), 5);
        assert!(!ids(&morning).contains(&"new"));
    }

    #[test]
    fn radio_is_untouched_without_history() {
        let radio = vec![track("x", "a"), track("y", "b")];
        let taste = Taste::new(&History::default(), NOW, 9);
        assert_eq!(taste.rank(radio.clone(), "seed"), radio);
    }

    #[test]
    fn radio_follows_the_taste() {
        let mut history = History::default();
        play(&mut history, "liked", "fav", 2, 200, 9);
        play(&mut history, "no", "meh", 2, 5, 9);
        play(&mut history, "no", "meh", 3, 5, 9);
        play(&mut history, "heard", "other", 0, 200, 9);
        let radio = vec![
            track("no", "meh"),
            track("heard", "other"),
            track("new", "stranger"),
            track("more", "fav"),
        ];
        let ranked = Taste::new(&history, NOW, 9).rank(radio, "seed");
        // "no" was rejected, "heard" just played; "liked" is mixed back in.
        assert_eq!(ids(&ranked), ["liked", "more", "new"]);
        // The song that seeded the radio is not mixed back in.
        let radio = vec![track("more", "fav")];
        let ranked = Taste::new(&history, NOW, 9).rank(radio, "liked");
        assert_eq!(ids(&ranked), ["more"]);
    }

    #[test]
    fn a_collaboration_counts_for_the_lead_artist() {
        let mut history = History::default();
        play(&mut history, "duet", "Fav & Guest", 1, 200, 9);
        let radio = vec![track("new", "stranger"), track("solo", "fav")];
        let ranked = Taste::new(&history, NOW, 9).rank(radio, "seed");
        assert_eq!(ids(&ranked), ["duet", "solo", "new"]);
    }

    #[test]
    fn spreads_one_artist_out() {
        let songs = [("1", "a"), ("2", "a"), ("3", "a"), ("4", "b")];
        let spread = spread_artists(songs.iter().map(|(i, a)| track(i, a)).collect());
        assert_eq!(ids(&spread), ["1", "2", "4", "3"]);
    }

    #[test]
    fn keeps_the_newest_plays_and_survives_json() {
        let mut history = History::default();
        for i in 0..KEEP + 3 {
            play(&mut history, &i.to_string(), "a", 0, 200, 9);
        }
        assert_eq!(history.plays.len(), KEEP);
        assert!(history.track("0").is_none());
        let json = serde_json::to_string(&history).unwrap();
        assert_eq!(serde_json::from_str::<History>(&json).unwrap(), history);
    }
}

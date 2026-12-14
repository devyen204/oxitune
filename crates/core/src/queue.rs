use serde::{Deserialize, Serialize};

use crate::{CoreError, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    /// Cycle off -> all -> one -> off, as the UI button does.
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Repeat off",
            Self::All => "Repeat all",
            Self::One => "Repeat one",
        }
    }
}

/// Ordered list of tracks with a cursor on the one playing.
#[derive(Debug, Default, Clone)]
pub struct Queue {
    tracks: Vec<Track>,
    current: Option<usize>,
    repeat: RepeatMode,
    /// Original position of each entry, moved with it even for duplicate IDs.
    /// New entries share the last rank and retain their relative order.
    original_order: Option<Vec<usize>>,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn current(&self) -> Option<&Track> {
        self.current.and_then(|i| self.tracks.get(i))
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn set_repeat(&mut self, repeat: RepeatMode) {
        self.repeat = repeat;
    }

    /// Append a track, returning its position.
    pub fn enqueue(&mut self, track: Track) -> usize {
        if let Some(order) = &mut self.original_order {
            order.push(usize::MAX);
        }
        self.tracks.push(track);
        self.tracks.len() - 1
    }

    pub fn enqueue_many(&mut self, tracks: impl IntoIterator<Item = Track>) {
        self.tracks.extend(tracks);
        if let Some(order) = &mut self.original_order {
            order.resize(self.tracks.len(), usize::MAX);
        }
    }

    /// Replace the whole queue and clear the cursor.
    pub fn set_tracks(&mut self, tracks: Vec<Track>) {
        self.tracks = tracks;
        self.current = None;
        self.original_order = None;
    }

    /// Shuffle the tracks after the current one (the playing track stays put).
    ///
    /// The previous order is remembered so [`Self::unshuffle`] can restore it.
    /// Uses a small xorshift PRNG so no extra dependency is needed.
    pub fn shuffle_upcoming(&mut self) {
        let len = self.tracks.len();
        let start = self.current.map_or(0, |i| i + 1);
        if len.saturating_sub(start) < 2 {
            return;
        }
        let order = self
            .original_order
            .get_or_insert_with(|| (0..len).collect());
        let mut seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9E37_79B9_7F4A_7C15, |d| d.as_nanos() as u64)
            | 1;
        for i in (start..len).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let j = start + (seed as usize) % (i + 1 - start);
            self.tracks.swap(i, j);
            order.swap(i, j);
        }
    }

    /// Restore the order saved by [`Self::shuffle_upcoming`]. Tracks added
    /// while shuffle was on (e.g. autoplay) keep their relative order at the
    /// end. The current song stays selected.
    pub fn unshuffle(&mut self) {
        let Some(order) = self.original_order.take() else {
            return;
        };
        let mut indices: Vec<_> = (0..order.len()).collect();
        indices.sort_unstable_by_key(|&i| (order[i], i));
        // Map current positions to destinations, then apply the permutation in place.
        let mut destinations = order;
        for (to, from) in indices.into_iter().enumerate() {
            destinations[from] = to;
        }
        self.current = self.current.map(|i| destinations[i]);
        for i in 0..destinations.len() {
            while destinations[i] != i {
                let j = destinations[i];
                self.tracks.swap(i, j);
                destinations.swap(i, j);
            }
        }
    }

    /// The track that will play next, without moving the cursor.
    pub fn peek_next(&self) -> Option<&Track> {
        if self.tracks.is_empty() {
            return None;
        }
        match self.current {
            None => self.tracks.first(),
            Some(index) => self
                .tracks
                .get(index + 1)
                .or_else(|| (self.repeat == RepeatMode::All).then(|| &self.tracks[0])),
        }
    }

    /// Select and return the track at `index`.
    pub fn play_at(&mut self, index: usize) -> Result<&Track, CoreError> {
        if index >= self.tracks.len() {
            return Err(CoreError::IndexOutOfBounds {
                index,
                len: self.tracks.len(),
            });
        }
        self.current = Some(index);
        Ok(&self.tracks[index])
    }

    /// Advance to the next track, honouring repeat modes.
    ///
    /// With repeat `One` the same track is returned; at the end with repeat
    /// `Off` this returns `None` and the cursor stays on the last track.
    pub fn next_track(&mut self) -> Option<&Track> {
        if self.tracks.is_empty() {
            return None;
        }
        let next = match self.current {
            None => 0,
            Some(i) if self.repeat == RepeatMode::One => i,
            Some(i) if i + 1 < self.tracks.len() => i + 1,
            Some(_) if self.repeat == RepeatMode::All => 0,
            Some(_) => return None,
        };
        self.current = Some(next);
        self.tracks.get(next)
    }

    /// Go to the previous track (wraps with repeat `All`).
    pub fn prev_track(&mut self) -> Option<&Track> {
        if self.tracks.is_empty() {
            return None;
        }
        let prev = match self.current {
            None => 0,
            Some(0) if self.repeat == RepeatMode::All => self.tracks.len() - 1,
            Some(0) => return None,
            Some(i) => i - 1,
        };
        self.current = Some(prev);
        self.tracks.get(prev)
    }

    /// Remove a track, keeping the cursor on the same song when possible.
    pub fn remove(&mut self, index: usize) -> Option<Track> {
        if index >= self.tracks.len() {
            return None;
        }
        let removed = self.tracks.remove(index);
        if let Some(order) = &mut self.original_order {
            order.remove(index);
        }
        self.current = match self.current {
            Some(cur) if index < cur => Some(cur - 1),
            Some(cur) if index == cur => {
                if self.tracks.is_empty() {
                    None
                } else {
                    Some(cur.min(self.tracks.len() - 1))
                }
            }
            other => other,
        };
        Some(removed)
    }

    /// Move a track within the queue, keeping the cursor on the same song.
    /// Returns `false` when either index is out of bounds or they are equal.
    pub fn move_track(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tracks.len() || to >= self.tracks.len() || from == to {
            return false;
        }
        let track = self.tracks.remove(from);
        self.tracks.insert(to, track);
        if let Some(order) = &mut self.original_order {
            let rank = order.remove(from);
            order.insert(to, rank);
        }
        self.current = self.current.map(|cur| {
            if cur == from {
                return to;
            }
            let mut cur = if from < cur { cur - 1 } else { cur };
            if to <= cur {
                cur += 1;
            }
            cur
        });
        true
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
        self.current = None;
        self.original_order = None;
    }

    /// Restore a saved queue, dropping the cursor when it is out of bounds.
    pub fn restore(&mut self, tracks: Vec<Track>, current: Option<usize>) {
        self.tracks = tracks;
        self.current = current.filter(|index| *index < self.tracks.len());
        self.original_order = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track::new(id, format!("Title {id}"), "Artist")
    }

    #[test]
    fn next_walks_the_queue() {
        let mut queue = Queue::new();
        queue.enqueue_many([track("a"), track("b"), track("c")]);

        assert_eq!(queue.next_track().map(|t| t.id.as_str()), Some("a"));
        assert_eq!(queue.next_track().map(|t| t.id.as_str()), Some("b"));
        assert_eq!(queue.next_track().map(|t| t.id.as_str()), Some("c"));
        // End of queue, repeat off: cursor stays on the last track.
        assert_eq!(queue.next_track().map(|t| t.id.as_str()), None);
        assert_eq!(queue.current_index(), Some(2));
    }

    #[test]
    fn repeat_all_wraps_and_repeat_one_sticks() {
        let mut queue = Queue::new();
        queue.enqueue_many([track("a"), track("b")]);

        queue.set_repeat(RepeatMode::All);
        queue.next_track();
        queue.next_track();
        assert_eq!(queue.next_track().map(|t| t.id.as_str()), Some("a"));

        queue.set_repeat(RepeatMode::One);
        assert_eq!(queue.next_track().map(|t| t.id.as_str()), Some("a"));
        assert_eq!(queue.next_track().map(|t| t.id.as_str()), Some("a"));
    }

    #[test]
    fn prev_from_first_track() {
        let mut queue = Queue::new();
        queue.enqueue_many([track("a"), track("b")]);
        queue.play_at(0).unwrap();
        assert!(queue.prev_track().is_none());

        queue.set_repeat(RepeatMode::All);
        assert_eq!(queue.prev_track().map(|t| t.id.as_str()), Some("b"));
    }

    #[test]
    fn play_at_rejects_out_of_bounds() {
        let mut queue = Queue::new();
        assert!(matches!(
            queue.play_at(0),
            Err(CoreError::IndexOutOfBounds { index: 0, len: 0 })
        ));
    }

    #[test]
    fn remove_keeps_cursor_on_same_song() {
        let mut queue = Queue::new();
        queue.enqueue_many([track("a"), track("b"), track("c")]);
        queue.play_at(1).unwrap();

        // Removing an earlier track shifts the cursor.
        queue.remove(0);
        assert_eq!(queue.current().map(|t| t.id.as_str()), Some("b"));

        // Removing the current track selects the one that took its place.
        queue.remove(0);
        assert_eq!(queue.current().map(|t| t.id.as_str()), Some("c"));

        // Removing everything clears the cursor.
        queue.remove(0);
        assert_eq!(queue.current_index(), None);
        assert!(queue.is_empty());
    }

    #[test]
    fn shuffle_keeps_current_and_all_tracks() {
        let mut queue = Queue::new();
        queue.enqueue_many((0..30).map(|i| track(&format!("t{i}"))));
        queue.play_at(4).unwrap();

        queue.shuffle_upcoming();

        // The playing track did not move and no track was lost.
        assert_eq!(queue.current().map(|t| t.id.as_str()), Some("t4"));
        assert_eq!(queue.len(), 30);
        let mut ids: Vec<&str> = queue.tracks().iter().map(|t| t.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 30);

        // Everything before the cursor is untouched.
        assert_eq!(queue.tracks()[0].id, "t0");
        assert_eq!(queue.tracks()[1].id, "t1");
    }

    #[test]
    fn move_track_keeps_cursor_on_same_song() {
        let mut queue = Queue::new();
        queue.enqueue_many([track("a"), track("b"), track("c"), track("d")]);
        queue.play_at(1).unwrap();

        // Moving a later track before the cursor keeps the cursor on "b".
        assert!(queue.move_track(2, 0));
        let ids: Vec<&str> = queue.tracks().iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["c", "a", "b", "d"]);
        assert_eq!(queue.current().map(|t| t.id.as_str()), Some("b"));

        // Moving the current track follows it.
        assert!(queue.move_track(2, 3));
        let ids: Vec<&str> = queue.tracks().iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["c", "a", "d", "b"]);
        assert_eq!(queue.current().map(|t| t.id.as_str()), Some("b"));

        // Out of bounds and no-ops are rejected.
        assert!(!queue.move_track(0, 0));
        assert!(!queue.move_track(9, 1));
        assert!(!queue.move_track(1, 9));
    }

    #[test]
    fn restore_validates_cursor() {
        let mut queue = Queue::new();
        queue.restore(vec![track("a"), track("b")], Some(1));
        assert_eq!(queue.current().map(|t| t.id.as_str()), Some("b"));

        queue.restore(vec![track("a")], Some(5));
        assert_eq!(queue.current_index(), None);
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn unshuffle_restores_original_order_and_keeps_current() {
        let mut queue = Queue::new();
        queue.enqueue_many([track("a"), track("b"), track("c"), track("d"), track("e")]);
        queue.play_at(1).unwrap();
        let current = queue.current().unwrap().id.clone();

        queue.shuffle_upcoming();
        // The playing track stays in place.
        assert_eq!(
            queue.current().map(|t| t.id.as_str()),
            Some(current.as_str())
        );

        // Tracks added while shuffled stay at the end.
        queue.enqueue_many([track("new")]);
        queue.unshuffle();

        let ids: Vec<&str> = queue.tracks().iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d", "e", "new"]);
        assert_eq!(
            queue.current().map(|t| t.id.as_str()),
            Some(current.as_str())
        );
    }

    #[test]
    fn unshuffle_keeps_the_selected_occurrence_of_a_repeated_song() {
        let mut queue = Queue::new();
        queue.enqueue_many([track("a"), track("a"), track("b"), track("c")]);
        queue.play_at(1).unwrap();
        queue.shuffle_upcoming();
        queue.unshuffle();
        assert_eq!(queue.current_index(), Some(1));
        assert_eq!(queue.next_track().unwrap().id, "b");
    }

    #[test]
    fn unshuffle_does_not_replace_a_removed_entry_with_a_new_copy() {
        let mut queue = Queue::new();
        queue.enqueue_many([track("a"), track("b"), track("c"), track("d")]);
        queue.play_at(1).unwrap();
        queue.shuffle_upcoming();
        queue.remove(0);
        queue.enqueue_many([track("e"), track("a")]);
        queue.move_track(4, 1);
        queue.unshuffle();
        let ids: Vec<_> = queue.tracks().iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "d", "a", "e"]);
        assert_eq!(queue.current_index(), Some(0));
    }

    #[test]
    fn peek_next_follows_repeat_mode() {
        let mut queue = Queue::new();
        assert!(queue.peek_next().is_none());

        queue.enqueue_many([track("a"), track("b")]);
        assert_eq!(queue.peek_next().map(|t| t.id.as_str()), Some("a"));

        queue.play_at(0).unwrap();
        assert_eq!(queue.peek_next().map(|t| t.id.as_str()), Some("b"));

        queue.play_at(1).unwrap();
        assert!(queue.peek_next().is_none());
        queue.set_repeat(RepeatMode::All);
        assert_eq!(queue.peek_next().map(|t| t.id.as_str()), Some("a"));
    }
}

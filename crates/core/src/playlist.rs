//! Named playlists that persist across runs.

use serde::{Deserialize, Serialize};

use crate::Track;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub tracks: Vec<Track>,
}

impl Playlist {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            tracks: Vec::new(),
        }
    }

    pub fn with_tracks(name: impl Into<String>, tracks: Vec<Track>) -> Self {
        Self {
            name: name.into(),
            tracks,
        }
    }
}

/// Collection of playlists, saved as one JSON document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Library {
    playlists: Vec<Playlist>,
}

impl Library {
    pub fn playlists(&self) -> &[Playlist] {
        &self.playlists
    }

    pub fn is_empty(&self) -> bool {
        self.playlists.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|playlist| playlist.name == name)
    }

    /// Insert a playlist, replacing any playlist with the same name.
    pub fn save(&mut self, playlist: Playlist) {
        match self
            .playlists
            .iter_mut()
            .find(|existing| existing.name == playlist.name)
        {
            Some(existing) => *existing = playlist,
            None => self.playlists.push(playlist),
        }
        self.playlists.sort_by(|a, b| a.name.cmp(&b.name));
    }

    pub fn remove(&mut self, name: &str) -> Option<Playlist> {
        let index = self
            .playlists
            .iter()
            .position(|playlist| playlist.name == name)?;
        Some(self.playlists.remove(index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track::new(id, format!("Title {id}"), "Artist")
    }

    #[test]
    fn saves_replaces_and_removes() {
        let mut library = Library::default();
        library.save(Playlist::with_tracks("Chill", vec![track("a")]));
        library.save(Playlist::with_tracks("Chill", vec![track("b")]));
        assert_eq!(library.playlists().len(), 1);
        assert_eq!(library.get("Chill").unwrap().tracks[0].id, "b");

        library.remove("Chill");
        assert!(library.is_empty());
    }

    #[test]
    fn keeps_playlists_sorted_by_name() {
        let mut library = Library::default();
        library.save(Playlist::new("Zed"));
        library.save(Playlist::new("Alpha"));
        let names: Vec<_> = library
            .playlists()
            .iter()
            .map(|playlist| playlist.name.as_str())
            .collect();
        assert_eq!(names, ["Alpha", "Zed"]);
    }

    #[test]
    fn json_round_trip() {
        let mut library = Library::default();
        library.save(Playlist::with_tracks("Mix", vec![track("x")]));
        let json = serde_json::to_string(&library).unwrap();
        let back: Library = serde_json::from_str(&json).unwrap();
        assert_eq!(back, library);
    }
}

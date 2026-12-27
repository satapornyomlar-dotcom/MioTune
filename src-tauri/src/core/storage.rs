use crate::core::{CoreError, Track};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_HISTORY_ITEMS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub track: Track,
    pub play_count: u32,
    pub last_played_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPlaylist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<Track>,
}

/// Platform-agnostic local JSON store for listening history (used to power
/// login-free recommendations) and user/imported playlists.
pub struct LocalStore {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl LocalStore {
    pub fn new(dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&dir);
        Self {
            dir,
            lock: Mutex::new(()),
        }
    }

    fn history_path(&self) -> PathBuf {
        self.dir.join("history.json")
    }

    fn playlists_path(&self) -> PathBuf {
        self.dir.join("playlists.json")
    }

    fn liked_path(&self) -> PathBuf {
        self.dir.join("liked.json")
    }

    pub fn record_play(&self, track: Track) -> Result<(), CoreError> {
        let _guard = self.lock.lock().map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut entries = self.read_history_unlocked();
        let now = now_ms();

        if let Some(existing) = entries.iter_mut().find(|e| e.track.id == track.id) {
            existing.play_count = existing.play_count.saturating_add(1);
            existing.last_played_ms = now;
            existing.track = track;
        } else {
            entries.push(HistoryEntry {
                track,
                play_count: 1,
                last_played_ms: now,
            });
        }

        // Keep most recently played entries if over cap
        entries.sort_by(|a, b| b.last_played_ms.cmp(&a.last_played_ms));
        entries.truncate(MAX_HISTORY_ITEMS);

        self.write_json_unlocked(&self.history_path(), &entries)
    }

    pub fn get_top_tracks(&self, limit: usize) -> Vec<Track> {
        let Ok(_guard) = self.lock.lock() else {
            return Vec::new();
        };
        let mut entries = self.read_history_unlocked();
        entries.sort_by(|a, b| {
            b.play_count
                .cmp(&a.play_count)
                .then_with(|| b.last_played_ms.cmp(&a.last_played_ms))
        });
        entries
            .into_iter()
            .take(limit)
            .map(|e| e.track)
            .collect()
    }

    pub fn get_recent_tracks(&self, limit: usize) -> Vec<Track> {
        let Ok(_guard) = self.lock.lock() else {
            return Vec::new();
        };
        let mut entries = self.read_history_unlocked();
        entries.sort_by(|a, b| b.last_played_ms.cmp(&a.last_played_ms));
        entries
            .into_iter()
            .take(limit)
            .map(|e| e.track)
            .collect()
    }

    pub fn list_playlists(&self) -> Vec<SavedPlaylist> {
        let Ok(_guard) = self.lock.lock() else {
            return Vec::new();
        };
        self.read_playlists_unlocked()
    }

    pub fn save_playlist(&self, playlist: SavedPlaylist) -> Result<Vec<SavedPlaylist>, CoreError> {
        let _guard = self.lock.lock().map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut list = self.read_playlists_unlocked();

        if let Some(existing) = list.iter_mut().find(|p| p.id == playlist.id) {
            *existing = playlist;
        } else {
            list.insert(0, playlist);
        }

        self.write_json_unlocked(&self.playlists_path(), &list)?;
        Ok(list)
    }

    pub fn delete_playlist(&self, playlist_id: &str) -> Result<Vec<SavedPlaylist>, CoreError> {
        let _guard = self.lock.lock().map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut list = self.read_playlists_unlocked();
        list.retain(|p| p.id != playlist_id);
        self.write_json_unlocked(&self.playlists_path(), &list)?;
        Ok(list)
    }

    pub fn create_playlist(
        &self,
        name: &str,
        initial_track: Option<Track>,
    ) -> Result<(SavedPlaylist, Vec<SavedPlaylist>), CoreError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidInput(
                "Playlist name cannot be empty".into(),
            ));
        }

        let _guard = self.lock.lock().map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut list = self.read_playlists_unlocked();
        let id = format!("pl_{}", now_ms());
        let tracks = match initial_track {
            Some(t) => vec![t],
            None => Vec::new(),
        };
        let created = SavedPlaylist {
            id,
            name: trimmed.to_string(),
            tracks,
        };
        list.insert(0, created.clone());
        self.write_json_unlocked(&self.playlists_path(), &list)?;
        Ok((created, list))
    }

    pub fn toggle_track_in_playlist(
        &self,
        playlist_id: &str,
        track: Track,
    ) -> Result<(bool, Vec<SavedPlaylist>), CoreError> {
        let _guard = self.lock.lock().map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut list = self.read_playlists_unlocked();
        let Some(pl) = list.iter_mut().find(|p| p.id == playlist_id) else {
            return Err(CoreError::InvalidInput("Playlist not found".into()));
        };

        let added = if let Some(pos) = pl.tracks.iter().position(|t| t.id == track.id) {
            pl.tracks.remove(pos);
            false
        } else {
            pl.tracks.push(track);
            true
        };

        self.write_json_unlocked(&self.playlists_path(), &list)?;
        Ok((added, list))
    }

    pub fn remove_track_from_playlist(
        &self,
        playlist_id: &str,
        track_id: &str,
    ) -> Result<Vec<SavedPlaylist>, CoreError> {
        let _guard = self.lock.lock().map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut list = self.read_playlists_unlocked();
        if let Some(pl) = list.iter_mut().find(|p| p.id == playlist_id) {
            pl.tracks.retain(|t| t.id != track_id);
            self.write_json_unlocked(&self.playlists_path(), &list)?;
        }
        Ok(list)
    }

    pub fn list_liked(&self) -> Vec<Track> {
        let Ok(_guard) = self.lock.lock() else {
            return Vec::new();
        };
        self.read_liked_unlocked()
    }

    pub fn toggle_like(&self, track: Track) -> Result<(bool, Vec<Track>), CoreError> {
        let _guard = self.lock.lock().map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut list = self.read_liked_unlocked();
        let liked = if let Some(pos) = list.iter().position(|t| t.id == track.id) {
            list.remove(pos);
            false
        } else {
            list.insert(0, track);
            true
        };
        self.write_json_unlocked(&self.liked_path(), &list)?;
        Ok((liked, list))
    }

    pub fn find_playlist_by_id_or_name(
        &self,
        id: Option<&str>,
        name: &str,
    ) -> Option<SavedPlaylist> {
        let Ok(_guard) = self.lock.lock() else {
            return None;
        };
        let list = self.read_playlists_unlocked();
        if let Some(target_id) = id.filter(|s| !s.trim().is_empty()) {
            if let Some(found) = list.iter().find(|p| p.id == target_id) {
                return Some(found.clone());
            }
        }
        let norm_name = name.trim().to_lowercase();
        if !norm_name.is_empty() {
            if let Some(found) = list
                .iter()
                .find(|p| p.name.trim().to_lowercase() == norm_name)
            {
                return Some(found.clone());
            }
        }
        None
    }

    /// Merges tracks into an existing playlist (by ID or case-insensitive name) or creates a new one,
    /// deduplicating by track ID while preserving existing track order.
    pub fn merge_playlist_tracks(
        &self,
        playlist_id: &str,
        name: &str,
        new_tracks: &[Track],
    ) -> Result<(SavedPlaylist, Vec<SavedPlaylist>), CoreError> {
        let trimmed_name = name.trim();
        let display_name = if trimmed_name.is_empty() {
            "Imported Playlist"
        } else {
            trimmed_name
        };

        let _guard = self
            .lock
            .lock()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut list = self.read_playlists_unlocked();

        let by_id = if !playlist_id.trim().is_empty() {
            list.iter().position(|p| p.id == playlist_id)
        } else {
            None
        };
        let existing_idx = by_id.or_else(|| {
            let norm = display_name.to_lowercase();
            list.iter().position(|p| p.name.trim().to_lowercase() == norm)
        });

        let updated = if let Some(idx) = existing_idx {
            let pl = &mut list[idx];
            for track in new_tracks {
                if !pl.tracks.iter().any(|t| t.id == track.id) {
                    pl.tracks.push(track.clone());
                }
            }
            pl.clone()
        } else {
            let resolved_id = if playlist_id.trim().is_empty() {
                format!("pl_{}", now_ms())
            } else {
                playlist_id.trim().to_string()
            };
            let mut deduped = Vec::with_capacity(new_tracks.len());
            for track in new_tracks {
                if !deduped.iter().any(|t: &Track| t.id == track.id) {
                    deduped.push(track.clone());
                }
            }
            let created = SavedPlaylist {
                id: resolved_id,
                name: display_name.to_string(),
                tracks: deduped,
            };
            list.insert(0, created.clone());
            created
        };

        self.write_json_unlocked(&self.playlists_path(), &list)?;
        Ok((updated, list))
    }

    /// Appends tracks into Liked Songs while skipping any track IDs already present.
    pub fn add_liked_bulk(&self, new_tracks: &[Track]) -> Result<(usize, Vec<Track>), CoreError> {
        let _guard = self
            .lock
            .lock()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut list = self.read_liked_unlocked();
        let mut added = 0usize;

        for track in new_tracks {
            if !list.iter().any(|t| t.id == track.id) {
                list.push(track.clone());
                added += 1;
            }
        }

        if added > 0 {
            self.write_json_unlocked(&self.liked_path(), &list)?;
        }
        Ok((added, list))
    }

    fn read_liked_unlocked(&self) -> Vec<Track> {
        fs::read_to_string(self.liked_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn read_history_unlocked(&self) -> Vec<HistoryEntry> {
        fs::read_to_string(self.history_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn read_playlists_unlocked(&self) -> Vec<SavedPlaylist> {
        fs::read_to_string(self.playlists_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn write_json_unlocked<T: Serialize>(&self, path: &PathBuf, data: &T) -> Result<(), CoreError> {
        let _ = fs::create_dir_all(&self.dir);
        let json =
            serde_json::to_string_pretty(data).map_err(|e| CoreError::Storage(e.to_string()))?;
        fs::write(path, json).map_err(|e| CoreError::Storage(e.to_string()))
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

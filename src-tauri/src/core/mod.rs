pub mod piped;

use serde::{Deserialize, Serialize};
use std::future::Future;
use thiserror::Error;

/// Platform-agnostic error type for core music operations.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("No API instances configured")]
    NoInstances,
    #[error("All API instances failed: {0}")]
    AllInstancesFailed(String),
    #[error("No compatible audio stream found")]
    NoAudioStream,
    #[error("Invalid input: {0}")]
    InvalidInput(String),
}

/// User-selectable audio bitrate preset for low-bandwidth or normal listening.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BitrateQuality {
    /// ~48-64 kbps for unstable connections or minimal bandwidth usage.
    Low,
    /// ~128 kbps for balanced quality and low bandwidth.
    Normal,
}

impl Default for BitrateQuality {
    fn default() -> Self {
        Self::Normal
    }
}

/// Normalized track metadata shared across Desktop, Android, and iOS.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub thumbnail: String,
    pub duration_secs: i64,
}

/// Selected audio-only stream metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioStreamInfo {
    pub url: String,
    pub mime_type: String,
    pub codec: String,
    pub bitrate: u64,
    pub quality_label: String,
}

/// Full stream resolution response including related tracks for autoplay.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamSelection {
    pub track: Track,
    pub stream: AudioStreamInfo,
    pub related: Vec<Track>,
    pub instance_used: String,
}

/// Provider abstraction so Piped can be swapped or complemented with
/// InnerTube / Invidious later without rewriting UI or Tauri commands.
pub trait MusicProvider: Send + Sync {
    fn search(&self, query: &str) -> impl Future<Output = Result<Vec<Track>, CoreError>> + Send;

    fn get_audio_stream(
        &self,
        video_id: &str,
        quality: BitrateQuality,
    ) -> impl Future<Output = Result<StreamSelection, CoreError>> + Send;
}

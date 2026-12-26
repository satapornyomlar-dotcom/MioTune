pub mod cache;
pub mod innertube;
pub mod piped;
pub mod storage;
pub mod updater;

use crate::core::innertube::InnerTubeClient;
use crate::core::piped::PipedClient;
use serde::{Deserialize, Serialize};
use std::future::Future;
use thiserror::Error;

/// Platform-agnostic error type for core music operations.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("No API instances configured")]
    NoInstances,
    #[error("All API providers failed: {0}")]
    AllInstancesFailed(String),
    #[error("No compatible audio stream found")]
    NoAudioStream,
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Storage error: {0}")]
    Storage(String),
    #[error("Network error: {0}")]
    Network(String),
}

/// User-selectable audio bitrate preset for low-bandwidth or normal listening.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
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

impl BitrateQuality {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
        }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plays: Option<String>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_length: Option<u64>,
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

/// Imported playlist payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedPlaylist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<Track>,
}

/// Provider abstraction so InnerTube and Piped share one clean interface.
pub trait MusicProvider: Send + Sync {
    fn search(&self, query: &str) -> impl Future<Output = Result<Vec<Track>, CoreError>> + Send;

    fn get_audio_stream(
        &self,
        video_id: &str,
        quality: BitrateQuality,
    ) -> impl Future<Output = Result<StreamSelection, CoreError>> + Send;

    fn get_playlist(
        &self,
        playlist_id: &str,
    ) -> impl Future<Output = Result<ImportedPlaylist, CoreError>> + Send;
}

/// Composite provider: tries direct YouTube InnerTube first (fast, no third-party
/// server downtime) and automatically falls back to Piped instances if needed.
pub struct CompositeProvider {
    pub innertube: InnerTubeClient,
    pub piped: PipedClient,
}

impl Default for CompositeProvider {
    fn default() -> Self {
        Self {
            innertube: InnerTubeClient::default(),
            piped: PipedClient::default(),
        }
    }
}

impl MusicProvider for CompositeProvider {
    async fn search(&self, query: &str) -> Result<Vec<Track>, CoreError> {
        match self.innertube.search(query).await {
            Ok(tracks) if !tracks.is_empty() => Ok(tracks),
            Ok(_) => self.piped.search(query).await,
            Err(it_err) => self.piped.search(query).await.map_err(|piped_err| {
                CoreError::AllInstancesFailed(format!("InnerTube: {it_err} | Piped: {piped_err}"))
            }),
        }
    }

    async fn get_audio_stream(
        &self,
        video_id: &str,
        quality: BitrateQuality,
    ) -> Result<StreamSelection, CoreError> {
        match self.innertube.get_audio_stream(video_id, quality).await {
            Ok(selection) => Ok(selection),
            // Don't waste time trying Piped on age-restricted tracks or bad input
            Err(err @ CoreError::InvalidInput(_)) => Err(err),
            Err(it_err) => self
                .piped
                .get_audio_stream(video_id, quality)
                .await
                .map_err(|piped_err| {
                    CoreError::AllInstancesFailed(format!(
                        "InnerTube: {it_err} | Piped: {piped_err}"
                    ))
                }),
        }
    }

    async fn get_playlist(&self, playlist_id: &str) -> Result<ImportedPlaylist, CoreError> {
        let cleaned = extract_playlist_id(playlist_id)
            .ok_or_else(|| CoreError::InvalidInput("Invalid YouTube playlist URL or ID".into()))?;

        match self.innertube.get_playlist(&cleaned).await {
            Ok(pl) if !pl.tracks.is_empty() => Ok(pl),
            Ok(_) => self.piped.get_playlist(&cleaned).await,
            Err(it_err) => self.piped.get_playlist(&cleaned).await.map_err(|piped_err| {
                CoreError::AllInstancesFailed(format!("InnerTube: {it_err} | Piped: {piped_err}"))
            }),
        }
    }
}

/// Extracts a YouTube playlist ID from a full URL or raw ID string.
pub fn extract_playlist_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(pos) = trimmed.find("list=") {
        let rest = &trimmed[pos + 5..];
        let id = rest.split('&').next().unwrap_or("").trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }

    if !trimmed.contains('/') && !trimmed.contains('?') && !trimmed.contains(' ') {
        return Some(trimmed.to_string());
    }

    None
}

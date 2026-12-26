use crate::core::{
    AudioStreamInfo, BitrateQuality, CoreError, ImportedPlaylist, MusicProvider, StreamSelection,
    Track,
};
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Duration;

const YOUTUBE_API_BASE: &str = "https://www.youtube.com/youtubei/v1";
const REQUEST_TIMEOUT_SECS: u64 = 10;

/// Direct YouTube InnerTube API client (no third-party public server needed).
pub struct InnerTubeClient {
    http: Client,
}

impl Default for InnerTubeClient {
    fn default() -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| Client::new());

        Self { http }
    }
}

impl InnerTubeClient {
    fn web_context() -> Value {
        json!({
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250201.00.00",
                "hl": "en",
                "gl": "US"
            }
        })
    }

    fn android_vr_context() -> Value {
        json!({
            "client": {
                "clientName": "ANDROID_VR",
                "clientVersion": "1.60.19",
                "deviceMake": "Oculus",
                "deviceModel": "Quest 3",
                "osName": "Android",
                "osVersion": "12L",
                "androidSdkVersion": 32,
                "hl": "en",
                "gl": "US"
            }
        })
    }

    fn ios_context() -> Value {
        json!({
            "client": {
                "clientName": "IOS",
                "clientVersion": "20.03.02",
                "deviceMake": "Apple",
                "deviceModel": "iPhone16,2",
                "osName": "iPhone",
                "osVersion": "18.2.1.22C161",
                "hl": "en",
                "gl": "US"
            }
        })
    }

    async fn post_json(&self, endpoint: &str, body: Value, user_agent: &str) -> Result<Value, CoreError> {
        let url = format!("{YOUTUBE_API_BASE}/{endpoint}?prettyPrint=false");
        let resp = self
            .http
            .post(&url)
            .header("User-Agent", user_agent)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|e| CoreError::Network(e.to_string()))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(CoreError::Network(format!("InnerTube HTTP {status}")));
        }

        resp.json::<Value>()
            .await
            .map_err(|e| CoreError::Network(format!("InnerTube JSON error: {e}")))
    }

    async fn fetch_player_with_client(
        &self,
        video_id: &str,
        context: Value,
        user_agent: &str,
    ) -> Result<Value, CoreError> {
        let body = json!({
            "context": context,
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true
        });
        self.post_json("player", body, user_agent).await
    }

    pub async fn fetch_related(&self, video_id: &str) -> Vec<Track> {
        let body = json!({
            "context": Self::web_context(),
            "videoId": video_id
        });
        let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        let Ok(val) = self.post_json("next", body, ua).await else {
            return Vec::new();
        };

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(video_id.to_string());
        collect_tracks_from_value(&val, &mut tracks, &mut seen, 15);
        tracks
    }
}

impl MusicProvider for InnerTubeClient {
    async fn search(&self, query: &str) -> Result<Vec<Track>, CoreError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let body = json!({
            "context": Self::web_context(),
            "query": trimmed,
            // Restrict to videos only
            "params": "EgIQAQ%3D%3D"
        });
        let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        let val = self.post_json("search", body, ua).await?;

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        collect_tracks_from_value(&val, &mut tracks, &mut seen, 25);
        Ok(tracks)
    }

    async fn get_audio_stream(
        &self,
        video_id: &str,
        quality: BitrateQuality,
    ) -> Result<StreamSelection, CoreError> {
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidInput("Video ID cannot be empty".into()));
        }

        // Try ANDROID_VR first, then IOS (both return direct audio URLs without JS deciphering)
        let attempts = [
            (
                "InnerTube (Android VR)",
                Self::android_vr_context(),
                "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
            ),
            (
                "InnerTube (iOS)",
                Self::ios_context(),
                "com.google.ios.youtube/20.03.02 (iPhone16,2; U; CPU iOS 18_2_1 like Mac OS X;)",
            ),
        ];

        let mut last_err = String::new();
        let mut resolved: Option<(Value, &str, &str)> = None;

        for (label, ctx, ua) in attempts {
            match self.fetch_player_with_client(trimmed, ctx, ua).await {
                Ok(val) => {
                    if extract_best_audio_stream(&val, quality, ua).is_some() {
                        resolved = Some((val, label, ua));
                        break;
                    }
                    last_err = format!("{label}: no direct audio stream");
                }
                Err(err) => {
                    last_err = format!("{label}: {err}");
                }
            }
        }

        let (player_val, label, ua) =
            resolved.ok_or_else(|| CoreError::AllInstancesFailed(last_err))?;
        let stream =
            extract_best_audio_stream(&player_val, quality, ua).ok_or(CoreError::NoAudioStream)?;

        let details = player_val.get("videoDetails");
        let title = details
            .and_then(|d| d.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("Unknown Title")
            .to_string();
        let artist = details
            .and_then(|d| d.get("author"))
            .and_then(Value::as_str)
            .unwrap_or("Unknown Artist")
            .to_string();
        let duration_secs = details
            .and_then(|d| d.get("lengthSeconds"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let thumbnail = details
            .and_then(|d| d.get("thumbnail"))
            .and_then(|t| t.get("thumbnails"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|t| t.get("url"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{trimmed}/hqdefault.jpg"));

        let track = Track {
            id: trimmed.to_string(),
            title,
            artist,
            thumbnail,
            duration_secs,
        };

        // Related tracks are fetched asynchronously via a separate command
        // so playback starts immediately without waiting for /next.
        Ok(StreamSelection {
            track,
            stream,
            related: Vec::new(),
            instance_used: label.to_string(),
        })
    }

    async fn get_playlist(&self, playlist_id: &str) -> Result<ImportedPlaylist, CoreError> {
        let browse_id = if playlist_id.starts_with("VL") {
            playlist_id.to_string()
        } else {
            format!("VL{playlist_id}")
        };

        let body = json!({
            "context": Self::web_context(),
            "browseId": browse_id
        });
        let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        let val = self.post_json("browse", body, ua).await?;

        let name = val
            .pointer("/metadata/playlistMetadataRenderer/title")
            .and_then(Value::as_str)
            .unwrap_or("Imported Playlist")
            .to_string();

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        collect_tracks_from_value(&val, &mut tracks, &mut seen, 100);

        Ok(ImportedPlaylist {
            id: playlist_id.to_string(),
            name,
            tracks,
        })
    }
}

fn extract_best_audio_stream(
    player_val: &Value,
    quality: BitrateQuality,
    user_agent: &str,
) -> Option<AudioStreamInfo> {
    let formats = player_val
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)?;

    let audio_candidates: Vec<&Value> = formats
        .iter()
        .filter(|f| {
            let mime = f.get("mimeType").and_then(Value::as_str).unwrap_or("");
            let url = f.get("url").and_then(Value::as_str).unwrap_or("");
            mime.starts_with("audio/") && !url.is_empty()
        })
        .collect();

    if audio_candidates.is_empty() {
        return None;
    }

    let target_bps: u64 = match quality {
        BitrateQuality::Low => 56_000,
        BitrateQuality::Normal => 128_000,
    };

    let chosen = audio_candidates.into_iter().min_by_key(|f| {
        let bps = f
            .get("averageBitrate")
            .or_else(|| f.get("bitrate"))
            .and_then(Value::as_u64)
            .unwrap_or(128_000);
        let mime = f
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let codec_bonus: u64 = if mime.contains("opus") { 0 } else { 2_000 };
        bps.abs_diff(target_bps).saturating_add(codec_bonus)
    })?;

    let url = chosen.get("url").and_then(Value::as_str)?.to_string();
    let mime_type = chosen
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("audio/mp4")
        .to_string();
    let bitrate = chosen
        .get("averageBitrate")
        .or_else(|| chosen.get("bitrate"))
        .and_then(Value::as_u64)
        .unwrap_or(128_000);

    let codec = if mime_type.to_ascii_lowercase().contains("opus") {
        "opus".to_string()
    } else if mime_type.to_ascii_lowercase().contains("mp4a") {
        "m4a".to_string()
    } else {
        "audio".to_string()
    };

    Some(AudioStreamInfo {
        url,
        mime_type,
        codec,
        bitrate,
        quality_label: format!("{} kbps", (bitrate / 1000).max(1)),
        user_agent: Some(user_agent.to_string()),
    })
}

fn collect_tracks_from_value(
    val: &Value,
    out: &mut Vec<Track>,
    seen: &mut HashSet<String>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }

    match val {
        Value::Object(map) => {
            for key in ["videoRenderer", "compactVideoRenderer", "playlistVideoRenderer"] {
                if let Some(renderer) = map.get(key) {
                    if let Some(track) = parse_video_renderer(renderer) {
                        if seen.insert(track.id.clone()) {
                            out.push(track);
                            if out.len() >= limit {
                                return;
                            }
                        }
                    }
                }
            }

            for child in map.values() {
                if out.len() >= limit {
                    break;
                }
                collect_tracks_from_value(child, out, seen, limit);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                if out.len() >= limit {
                    break;
                }
                collect_tracks_from_value(child, out, seen, limit);
            }
        }
        _ => {}
    }
}

fn parse_video_renderer(v: &Value) -> Option<Track> {
    let id = v.get("videoId").and_then(Value::as_str)?.trim().to_string();
    if id.is_empty() {
        return None;
    }

    let title = extract_text(v.get("title"))?;
    if title.is_empty() {
        return None;
    }

    let artist = extract_text(v.get("ownerText"))
        .or_else(|| extract_text(v.get("longBylineText")))
        .or_else(|| extract_text(v.get("shortBylineText")))
        .unwrap_or_else(|| "Unknown Artist".to_string());

    let duration_secs = v
        .get("lengthSeconds")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
        .or_else(|| {
            extract_text(v.get("lengthText")).and_then(|t| parse_duration_str(&t))
        })
        .unwrap_or(0);

    let thumbnail = v
        .pointer("/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"));

    Some(Track {
        id,
        title,
        artist,
        thumbnail,
        duration_secs,
    })
}

fn extract_text(val: Option<&Value>) -> Option<String> {
    let v = val?;
    if let Some(simple) = v.get("simpleText").and_then(Value::as_str) {
        return Some(simple.trim().to_string());
    }
    if let Some(runs) = v.get("runs").and_then(Value::as_array) {
        let joined: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect();
        let trimmed = joined.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}

fn parse_duration_str(s: &str) -> Option<i64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    match parts.len() {
        2 => {
            let m = parts[0].parse::<i64>().ok()?;
            let sec = parts[1].parse::<i64>().ok()?;
            Some(m * 60 + sec)
        }
        3 => {
            let h = parts[0].parse::<i64>().ok()?;
            let m = parts[1].parse::<i64>().ok()?;
            let sec = parts[2].parse::<i64>().ok()?;
            Some(h * 3600 + m * 60 + sec)
        }
        _ => None,
    }
}

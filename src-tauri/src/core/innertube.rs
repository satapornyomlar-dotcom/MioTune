use crate::core::{
    AudioStreamInfo, BitrateQuality, CoreError, ImportedPlaylist, MusicProvider, StreamSelection,
    Track,
};
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Duration;
use tokio::sync::RwLock;

const YOUTUBE_API_BASE: &str = "https://www.youtube.com/youtubei/v1";
const YTM_API_BASE: &str = "https://music.youtube.com/youtubei/v1";
const WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const VISIONOS_UA: &str = "com.google.ios.youtube/1.02 (RealityDevice17,1; U; CPU OS 26_5 like Mac OS X;)";
const REQUEST_TIMEOUT_SECS: u64 = 10;

/// Direct YouTube / YouTube Music InnerTube API client.
/// Uses WEB_REMIX for pure music search & autocomplete suggestions,
/// and VISIONOS for direct, non-403 audio-only streams.
pub struct InnerTubeClient {
    http: Client,
    visitor_data: RwLock<Option<String>>,
}

impl Default for InnerTubeClient {
    fn default() -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| Client::new());

        Self {
            http,
            visitor_data: RwLock::new(None),
        }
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

    fn ytm_context() -> Value {
        json!({
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20250201.01.00",
                "hl": "en",
                "gl": "US"
            }
        })
    }

    fn visionos_context(visitor_data: Option<&str>) -> Value {
        let mut client = json!({
            "clientName": "VISIONOS",
            "clientVersion": "1.02",
            "deviceMake": "Apple",
            "deviceModel": "RealityDevice17,1",
            "osName": "visionOS",
            "osVersion": "26.5",
            "hl": "en",
            "gl": "US"
        });
        if let Some(vd) = visitor_data {
            client["visitorData"] = Value::String(vd.to_string());
        }
        json!({ "client": client })
    }

    async fn fetch_fresh_visitor_data(&self) -> Option<String> {
        let resp = self
            .http
            .get("https://www.youtube.com/sw.js_data")
            .header("User-Agent", WEB_UA)
            .send()
            .await
            .ok()?;

        let text = resp.text().await.ok()?;
        let found = extract_visitor_data(&text)?;
        *self.visitor_data.write().await = Some(found.clone());
        Some(found)
    }

    async fn get_visitor_data(&self) -> Option<String> {
        if let Some(cached) = self.visitor_data.read().await.clone() {
            return Some(cached);
        }
        self.fetch_fresh_visitor_data().await
    }

    async fn refresh_visitor_data(&self) -> Option<String> {
        *self.visitor_data.write().await = None;
        self.fetch_fresh_visitor_data().await
    }

    async fn post_json(
        &self,
        base: &str,
        endpoint: &str,
        body: Value,
        user_agent: &str,
        visitor_data: Option<&str>,
        ytm_headers: bool,
    ) -> Result<Value, CoreError> {
        let url = format!("{base}/{endpoint}?prettyPrint=false");
        let mut req = self
            .http
            .post(&url)
            .header("User-Agent", user_agent)
            .header("Content-Type", "application/json");

        if let Some(vd) = visitor_data {
            req = req.header("X-Goog-Visitor-Id", vd);
        }
        if ytm_headers {
            req = req
                .header("Origin", "https://music.youtube.com")
                .header("Referer", "https://music.youtube.com/");
        }

        let resp = req
            .json(&body)
            .send()
            .await
            .map_err(|e| CoreError::Network(e.to_string()))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(CoreError::Network(format!("InnerTube HTTP {status}")));
        }

        let parsed: Value = resp
            .json()
            .await
            .map_err(|e| CoreError::Network(format!("InnerTube JSON error: {e}")))?;

        // Automatically capture fresh visitorData from any InnerTube response
        if let Some(vd) = parsed
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
        {
            if !vd.is_empty() && self.visitor_data.read().await.is_none() {
                *self.visitor_data.write().await = Some(vd.to_string());
            }
        }

        Ok(parsed)
    }

    /// Pre-warms visitorData in the background on app startup.
    pub async fn warm_up(&self) {
        let _ = self.get_visitor_data().await;
    }

    /// Real-time YouTube Music search autocomplete suggestions (1-2+ chars).
    pub async fn suggest(&self, input: &str) -> Vec<String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }

        let body = json!({
            "context": Self::ytm_context(),
            "input": trimmed
        });

        let Ok(val) = self
            .post_json(
                YTM_API_BASE,
                "music/get_search_suggestions",
                body,
                WEB_UA,
                None,
                true,
            )
            .await
        else {
            return Vec::new();
        };

        let mut suggestions = Vec::new();
        let mut seen = HashSet::new();
        collect_suggestions(&val, &mut suggestions, &mut seen, 8);
        suggestions
    }

    /// Fetches YouTube Music Radio tracks (same artist & genre/vibe) for endless autoplay.
    pub async fn fetch_related(&self, video_id: &str) -> Vec<Track> {
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }

        let body = json!({
            "context": Self::ytm_context(),
            "videoId": trimmed,
            "playlistId": format!("RDAMVM{trimmed}"),
            "isAudioOnly": true
        });

        if let Ok(val) = self
            .post_json(YTM_API_BASE, "next", body, WEB_UA, None, true)
            .await
        {
            let mut tracks = Vec::new();
            let mut seen = HashSet::new();
            seen.insert(trimmed.to_string());
            collect_ytm_radio_tracks(&val, &mut tracks, &mut seen, 35);
            if !tracks.is_empty() {
                return tracks;
            }
        }

        // Fallback to standard YouTube /next if YTM Radio returned empty
        let fallback_body = json!({
            "context": Self::web_context(),
            "videoId": trimmed
        });
        let Ok(val) = self
            .post_json(YOUTUBE_API_BASE, "next", fallback_body, WEB_UA, None, false)
            .await
        else {
            return Vec::new();
        };

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(trimmed.to_string());
        collect_tracks_from_value(&val, &mut tracks, &mut seen, 20);
        tracks
    }

    async fn search_ytm_songs(&self, query: &str) -> Result<Vec<Track>, CoreError> {
        let body = json!({
            "context": Self::ytm_context(),
            "query": query,
            // YouTube Music "Songs" filter (ranked by real music popularity/relevance)
            "params": "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"
        });
        let val = self
            .post_json(YTM_API_BASE, "search", body, WEB_UA, None, true)
            .await?;

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        collect_ytm_songs(&val, &mut tracks, &mut seen, 25);
        Ok(tracks)
    }

    async fn search_youtube_fallback(&self, query: &str) -> Result<Vec<Track>, CoreError> {
        let body = json!({
            "context": Self::web_context(),
            "query": query,
            "params": "EgIQAQ%3D%3D"
        });
        let val = self
            .post_json(YOUTUBE_API_BASE, "search", body, WEB_UA, None, false)
            .await?;

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        collect_tracks_from_value(&val, &mut tracks, &mut seen, 25);
        Ok(tracks)
    }
}

impl MusicProvider for InnerTubeClient {
    async fn search(&self, query: &str) -> Result<Vec<Track>, CoreError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        match self.search_ytm_songs(trimmed).await {
            Ok(tracks) if !tracks.is_empty() => Ok(tracks),
            _ => self.search_youtube_fallback(trimmed).await,
        }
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

        // Attempt 1 with cached visitorData, then auto-refresh visitorData & retry once
        // if YouTube rejected the stale session.
        let mut vd = self.get_visitor_data().await;
        let mut last_reason = String::new();
        let mut resolved_val: Option<Value> = None;

        for attempt in 0..2 {
            let body = json!({
                "context": Self::visionos_context(vd.as_deref()),
                "videoId": trimmed,
                "contentCheckOk": true,
                "racyCheckOk": true
            });

            match self
                .post_json(
                    YOUTUBE_API_BASE,
                    "player",
                    body,
                    VISIONOS_UA,
                    vd.as_deref(),
                    false,
                )
                .await
            {
                Ok(val) => {
                    if extract_best_audio_stream(&val, quality, VISIONOS_UA).is_some() {
                        resolved_val = Some(val);
                        break;
                    }

                    let status = val
                        .pointer("/playabilityStatus/status")
                        .and_then(Value::as_str)
                        .unwrap_or("UNKNOWN");
                    let reason = val
                        .pointer("/playabilityStatus/reason")
                        .and_then(Value::as_str)
                        .unwrap_or("No audio stream returned");
                    last_reason = format!("{status}: {reason}");

                    // Age-restricted videos require a signed-in account; don't waste time retrying.
                    if reason.to_ascii_lowercase().contains("confirm your age")
                        || reason.to_ascii_lowercase().contains("age-restricted")
                    {
                        return Err(CoreError::InvalidInput(format!(
                            "Age-restricted track ({reason})"
                        )));
                    }

                    if attempt == 0 {
                        vd = self.refresh_visitor_data().await;
                    }
                }
                Err(err) => {
                    last_reason = err.to_string();
                    if attempt == 0 {
                        vd = self.refresh_visitor_data().await;
                    }
                }
            }
        }

        let player_val = resolved_val.ok_or_else(|| {
            if last_reason.is_empty() {
                CoreError::NoAudioStream
            } else {
                CoreError::Network(last_reason)
            }
        })?;

        let stream = extract_best_audio_stream(&player_val, quality, VISIONOS_UA)
            .ok_or(CoreError::NoAudioStream)?;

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
            plays: None,
        };

        Ok(StreamSelection {
            track,
            stream,
            related: Vec::new(),
            instance_used: "InnerTube (visionOS)".to_string(),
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
        let val = self
            .post_json(YOUTUBE_API_BASE, "browse", body, WEB_UA, None, false)
            .await?;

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

fn extract_visitor_data(raw: &str) -> Option<String> {
    let mut rest = raw;
    while let Some(pos) = rest.find("\"Cg") {
        let after = &rest[pos + 1..];
        if let Some(end) = after.find('"') {
            let candidate = &after[..end];
            if candidate.len() >= 16
                && candidate.len() <= 1024
                && !candidate.contains(' ')
                && !candidate.contains('\n')
            {
                return Some(candidate.to_string());
            }
        }
        rest = &rest[pos + 3..];
    }
    None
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
    let content_length = chosen
        .get("contentLength")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<u64>().ok());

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
        content_length,
    })
}

fn collect_suggestions(
    val: &Value,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match val {
        Value::Object(map) => {
            if let Some(renderer) = map.get("searchSuggestionRenderer") {
                if let Some(text) = extract_text(renderer.get("suggestion")) {
                    let key = text.to_ascii_lowercase();
                    if !text.is_empty() && seen.insert(key) {
                        out.push(text);
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for child in map.values() {
                if out.len() >= limit {
                    break;
                }
                collect_suggestions(child, out, seen, limit);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                if out.len() >= limit {
                    break;
                }
                collect_suggestions(child, out, seen, limit);
            }
        }
        _ => {}
    }
}

fn collect_ytm_songs(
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
            if let Some(renderer) = map.get("musicResponsiveListItemRenderer") {
                if let Some(track) = parse_ytm_song_renderer(renderer) {
                    if seen.insert(track.id.clone()) {
                        out.push(track);
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for child in map.values() {
                if out.len() >= limit {
                    break;
                }
                collect_ytm_songs(child, out, seen, limit);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                if out.len() >= limit {
                    break;
                }
                collect_ytm_songs(child, out, seen, limit);
            }
        }
        _ => {}
    }
}

fn parse_ytm_song_renderer(r: &Value) -> Option<Track> {
    let id = r
        .pointer("/playlistItemData/videoId")
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    if id.is_empty() {
        return None;
    }

    let cols = r.get("flexColumns").and_then(Value::as_array)?;
    let col_text = |idx: usize| -> Option<String> {
        let col = cols.get(idx)?;
        let renderer = col.get("musicResponsiveListItemFlexColumnRenderer")?;
        extract_text(renderer.get("text"))
    };

    let title = col_text(0)?;
    if title.is_empty() {
        return None;
    }

    let mut artist = "Unknown Artist".to_string();
    let mut duration_secs: i64 = 0;
    let mut plays: Option<String> = None;

    if let Some(meta) = col_text(1) {
        let parts: Vec<&str> = meta.split(" • ").map(str::trim).filter(|s| !s.is_empty()).collect();
        for (i, part) in parts.iter().enumerate() {
            if let Some(d) = parse_duration_str(part) {
                duration_secs = d;
            } else if part.to_ascii_lowercase().contains("play") {
                plays = Some((*part).to_string());
            } else if i == 0 {
                artist = (*part).to_string();
            }
        }
    }

    if let Some(col2) = col_text(2) {
        if col2.to_ascii_lowercase().contains("play") {
            plays = Some(col2);
        }
    }

    let thumbnail = r
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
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
        plays,
    })
}

fn collect_ytm_radio_tracks(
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
            if let Some(renderer) = map.get("playlistPanelVideoRenderer") {
                if let Some(track) = parse_ytm_radio_renderer(renderer) {
                    if seen.insert(track.id.clone()) {
                        out.push(track);
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for child in map.values() {
                if out.len() >= limit {
                    break;
                }
                collect_ytm_radio_tracks(child, out, seen, limit);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                if out.len() >= limit {
                    break;
                }
                collect_ytm_radio_tracks(child, out, seen, limit);
            }
        }
        _ => {}
    }
}

fn parse_ytm_radio_renderer(r: &Value) -> Option<Track> {
    let id = r.get("videoId").and_then(Value::as_str)?.trim().to_string();
    if id.is_empty() {
        return None;
    }

    let title = extract_text(r.get("title"))?;
    if title.is_empty() {
        return None;
    }

    let artist = r
        .pointer("/longBylineText/runs/0/text")
        .or_else(|| r.pointer("/shortBylineText/runs/0/text"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown Artist".to_string());

    let duration_secs = extract_text(r.get("lengthText"))
        .and_then(|t| parse_duration_str(&t))
        .unwrap_or(0);

    let thumbnail = r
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
        plays: None,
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
        .or_else(|| extract_text(v.get("lengthText")).and_then(|t| parse_duration_str(&t)))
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
        plays: None,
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

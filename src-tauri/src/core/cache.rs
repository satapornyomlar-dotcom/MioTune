use crate::core::{BitrateQuality, CoreError};
use reqwest::Client;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::{Duration, SystemTime};
use tokio::io::AsyncWriteExt;

/// Default rolling cache budget: 200 MB.
pub const DEFAULT_CACHE_LIMIT_BYTES: u64 = 200 * 1024 * 1024;
const MAX_RANGE_CHUNK_BYTES: u64 = 1024 * 1024; // 1 MB per HTTP 206 slice

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheResult {
    pub key: String,
    pub size_bytes: u64,
    pub was_cached: bool,
    pub total_cache_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStats {
    pub file_count: usize,
    pub total_bytes: u64,
    pub max_bytes: u64,
}

pub struct RangeSlice {
    pub data: Vec<u8>,
    pub start: u64,
    pub end: u64,
    pub total: u64,
    pub mime_type: String,
    pub is_partial: bool,
}

/// Rolling disk cache that downloads the full audio-only track once so network
/// usage drops to zero during gameplay, and auto-evicts oldest files over budget.
pub struct RollingCache {
    dir: PathBuf,
    max_bytes: u64,
    http: Client,
    mime_types: RwLock<HashMap<String, String>>,
}

impl RollingCache {
    pub fn new(dir: PathBuf, max_bytes: u64) -> Self {
        let _ = fs::create_dir_all(&dir);
        let http = Client::builder()
            .timeout(Duration::from_secs(45))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
            .build()
            .unwrap_or_else(|_| Client::new());

        Self {
            dir,
            max_bytes,
            http,
            mime_types: RwLock::new(HashMap::new()),
        }
    }

    pub fn make_key(video_id: &str, quality: BitrateQuality) -> String {
        let safe_id: String = video_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        format!("{}_{}", safe_id, quality.as_str())
    }

    fn audio_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.audio"))
    }

    fn part_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.part"))
    }

    fn remember_mime(&self, key: &str, mime_type: &str) {
        let clean = mime_type
            .split(';')
            .next()
            .unwrap_or("audio/mp4")
            .trim()
            .to_string();
        if let Ok(mut guard) = self.mime_types.write() {
            guard.insert(key.to_string(), clean);
        }
    }

    fn lookup_mime(&self, key: &str) -> String {
        if let Ok(guard) = self.mime_types.read() {
            if let Some(m) = guard.get(key) {
                return m.clone();
            }
        }
        "audio/mp4".to_string()
    }

    pub async fn ensure_cached(
        &self,
        video_id: &str,
        quality: BitrateQuality,
        stream_url: &str,
        mime_type: &str,
        user_agent: Option<&str>,
    ) -> Result<CacheResult, CoreError> {
        let key = Self::make_key(video_id, quality);
        self.remember_mime(&key, mime_type);

        let final_path = self.audio_path(&key);
        if let Ok(meta) = fs::metadata(&final_path) {
            if meta.len() > 0 {
                let total = self.stats().total_bytes;
                return Ok(CacheResult {
                    key,
                    size_bytes: meta.len(),
                    was_cached: true,
                    total_cache_bytes: total,
                });
            }
        }

        let _ = fs::create_dir_all(&self.dir);
        let part_path = self.part_path(&key);

        let mut req = self.http.get(stream_url);
        if let Some(ua) = user_agent {
            req = req.header("User-Agent", ua);
        }

        let mut resp = req
            .send()
            .await
            .map_err(|e| CoreError::Network(format!("Cache download failed: {e}")))?;

        if !resp.status().is_success() {
            return Err(CoreError::Network(format!(
                "Cache download HTTP {}",
                resp.status()
            )));
        }

        let mut file = tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut written: u64 = 0;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| CoreError::Network(format!("Stream read error: {e}")))?
        {
            file.write_all(&chunk)
                .await
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            written += chunk.len() as u64;
        }

        file.flush()
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        drop(file);

        if written == 0 {
            let _ = fs::remove_file(&part_path);
            return Err(CoreError::Network("Downloaded empty audio stream".into()));
        }

        fs::rename(&part_path, &final_path).map_err(|e| CoreError::Storage(e.to_string()))?;

        let total = self.evict_if_needed(&key);

        Ok(CacheResult {
            key,
            size_bytes: written,
            was_cached: false,
            total_cache_bytes: total,
        })
    }

    /// Reads an HTTP byte range from a cached audio file for smooth seeking.
    pub fn read_range(&self, raw_key: &str, range_header: Option<&str>) -> Option<RangeSlice> {
        let safe_key: String = raw_key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if safe_key.is_empty() {
            return None;
        }

        let path = self.audio_path(&safe_key);
        let mut file = File::open(&path).ok()?;
        let total = file.metadata().ok()?.len();
        if total == 0 {
            return None;
        }

        let (start, end, is_partial) = match range_header.and_then(|h| parse_range(h, total)) {
            Some((s, e)) => (s, e, true),
            None => {
                let e = (total - 1).min(MAX_RANGE_CHUNK_BYTES - 1);
                (0, e, total > MAX_RANGE_CHUNK_BYTES)
            }
        };

        let len = (end - start + 1) as usize;
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut buf = vec![0u8; len];
        file.read_exact(&mut buf).ok()?;

        Some(RangeSlice {
            data: buf,
            start,
            end,
            total,
            mime_type: self.lookup_mime(&safe_key),
            is_partial,
        })
    }

    pub fn stats(&self) -> CacheStats {
        let entries = self.list_audio_files();
        let total_bytes: u64 = entries.iter().map(|(_, size, _)| *size).sum();
        CacheStats {
            file_count: entries.len(),
            total_bytes,
            max_bytes: self.max_bytes,
        }
    }

    pub fn clear(&self) -> CacheStats {
        if let Ok(read_dir) = fs::read_dir(&self.dir) {
            for entry in read_dir.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        }
        self.stats()
    }

    fn list_audio_files(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let mut items = Vec::new();
        let Ok(read_dir) = fs::read_dir(&self.dir) else {
            return items;
        };

        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("audio") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                items.push((path, meta.len(), modified));
            }
        }
        items
    }

    fn evict_if_needed(&self, protect_key: &str) -> u64 {
        let mut items = self.list_audio_files();
        let mut total: u64 = items.iter().map(|(_, size, _)| *size).sum();
        if total <= self.max_bytes {
            return total;
        }

        // Oldest files first
        items.sort_by_key(|(_, _, modified)| *modified);
        let protect_name = format!("{protect_key}.audio");

        for (path, size, _) in items {
            if total <= self.max_bytes {
                break;
            }
            if path.file_name().and_then(|n| n.to_str()) == Some(protect_name.as_str()) {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(size);
            }
        }
        total
    }
}

fn parse_range(header: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_str, end_str) = first.split_once('-')?;

    let start = start_str.trim().parse::<u64>().ok()?;
    if start >= total {
        return None;
    }

    let requested_end = if end_str.trim().is_empty() {
        (start + MAX_RANGE_CHUNK_BYTES - 1).min(total - 1)
    } else {
        end_str.trim().parse::<u64>().ok()?.min(total - 1)
    };

    if requested_end < start {
        return None;
    }

    Some((start, requested_end))
}

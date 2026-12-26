use crate::core::{BitrateQuality, CoreError};
use reqwest::Client;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;

/// Default rolling cache budget: 200 MB.
pub const DEFAULT_CACHE_LIMIT_BYTES: u64 = 200 * 1024 * 1024;
const INITIAL_PREBUFFER_BYTES: u64 = 256 * 1024; // 256 KB -> starts playback in ~0.3-0.5s
const DOWNLOAD_CHUNK_BYTES: u64 = 1024 * 1024; // 1 MB Range chunks bypass YouTube throttling
const MAX_RANGE_SLICE_BYTES: u64 = 512 * 1024; // 512 KB per HTTP 206 response on Desktop WebView2
const STREAM_CHUNK_BYTES: u64 = 64 * 1024; // 64 KB TCP socket write chunks for Android streaming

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

struct ActiveDownload {
    total_size: u64,
    mime_type: String,
    stream_url: String,
    user_agent: Option<String>,
    written_bytes: AtomicU64,
    finished: AtomicBool,
    failed: AtomicBool,
    notify: Notify,
}

/// Progressive rolling disk cache:
/// - Downloads only the first 256 KB so playback starts almost instantly like YouTube.
/// - Continues caching the rest of the track in 1 MB chunks in the background so network
///   usage drops to 0% during gameplay.
/// - Supports instant forward seeking even while background caching is in progress.
/// - Auto-evicts oldest files once total cache exceeds the configured limit (default 200 MB).
pub struct RollingCache {
    dir: PathBuf,
    max_bytes: u64,
    http: Client,
    mime_types: RwLock<HashMap<String, String>>,
    active: RwLock<HashMap<String, Arc<ActiveDownload>>>,
}

impl RollingCache {
    pub fn new(dir: PathBuf, max_bytes: u64) -> Self {
        let _ = fs::create_dir_all(&dir);
        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
            .build()
            .unwrap_or_else(|_| Client::new());

        Self {
            dir,
            max_bytes,
            http,
            mime_types: RwLock::new(HashMap::new()),
            active: RwLock::new(HashMap::new()),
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

    fn remember_mime(&self, key: &str, mime_type: &str) -> String {
        let clean = mime_type
            .split(';')
            .next()
            .unwrap_or("audio/mp4")
            .trim()
            .to_string();
        if let Ok(mut guard) = self.mime_types.write() {
            guard.insert(key.to_string(), clean.clone());
        }
        clean
    }

    fn lookup_mime(&self, key: &str) -> String {
        if let Ok(guard) = self.mime_types.read() {
            if let Some(m) = guard.get(key) {
                return m.clone();
            }
        }
        "audio/mp4".to_string()
    }

    /// Starts progressive caching: waits only for the first 256 KB so audio starts
    /// immediately, then finishes caching the full song in the background.
    pub async fn start_progressive(
        self: &Arc<Self>,
        video_id: &str,
        quality: BitrateQuality,
        stream_url: &str,
        mime_type: &str,
        user_agent: Option<&str>,
        content_length: Option<u64>,
    ) -> Result<CacheResult, CoreError> {
        let key = Self::make_key(video_id, quality);
        let clean_mime = self.remember_mime(&key, mime_type);

        // 1. Already completely cached on disk -> 0ms start!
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

        // 2. Already downloading in background -> return immediately!
        if let Ok(guard) = self.active.read() {
            if let Some(existing) = guard.get(&key) {
                if !existing.failed.load(Ordering::Acquire) {
                    let total = self.stats().total_bytes;
                    return Ok(CacheResult {
                        key,
                        size_bytes: existing.total_size,
                        was_cached: false,
                        total_cache_bytes: total,
                    });
                }
            }
        }

        let _ = fs::create_dir_all(&self.dir);
        let part_path = self.part_path(&key);

        // 3. Fetch only the initial 256 KB prebuffer chunk for instant playback
        let first_end = match content_length {
            Some(total) if total > 0 => (INITIAL_PREBUFFER_BYTES - 1).min(total - 1),
            _ => INITIAL_PREBUFFER_BYTES - 1,
        };

        let mut req = self
            .http
            .get(stream_url)
            .header("Range", format!("bytes=0-{first_end}"));
        if let Some(ua) = user_agent {
            req = req.header("User-Agent", ua);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| CoreError::Network(format!("Initial buffer failed: {e}")))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(CoreError::Network(format!("Stream HTTP {status}")));
        }

        let detected_total = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range_total)
            .or(content_length);

        let first_bytes = resp
            .bytes()
            .await
            .map_err(|e| CoreError::Network(format!("Initial buffer read error: {e}")))?;

        if first_bytes.is_empty() {
            return Err(CoreError::Network("Received empty audio stream".into()));
        }

        let first_len = first_bytes.len() as u64;
        let total_size = detected_total.unwrap_or(first_len);

        // Write initial chunk to .part file
        let mut file = tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        file.write_all(&first_bytes)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        file.flush()
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        // If the entire file fit in the first response (e.g. 200 OK or tiny track)
        if status.as_u16() == 200 || first_len >= total_size {
            drop(file);
            fs::rename(&part_path, &final_path).map_err(|e| CoreError::Storage(e.to_string()))?;
            let total_cache = self.evict_if_needed(&key);
            return Ok(CacheResult {
                key,
                size_bytes: first_len,
                was_cached: true,
                total_cache_bytes: total_cache,
            });
        }

        // Register active progressive download and continue in background on BOTH Windows & Android.
        // Playback starts immediately from the initial 256 KB buffer while 1 MB chunks finish caching.
        let active = Arc::new(ActiveDownload {
            total_size,
            mime_type: clean_mime,
            stream_url: stream_url.to_string(),
            user_agent: user_agent.map(ToString::to_string),
            written_bytes: AtomicU64::new(first_len),
            finished: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            notify: Notify::new(),
        });

        if let Ok(mut guard) = self.active.write() {
            guard.insert(key.clone(), active.clone());
        }

        let cache_ref = Arc::clone(self);
        let bg_key = key.clone();
        let bg_part = part_path;
        let bg_final = final_path;

        tokio::spawn(async move {
            let mut offset = first_len;
            let mut ok = true;

            while offset < total_size {
                let end = (offset + DOWNLOAD_CHUNK_BYTES - 1).min(total_size - 1);
                let mut chunk_ok = false;
                let mut eof = false;

                // Retry each 1MB chunk up to 3 times so brief Wi-Fi/mobile hiccups never stall playback
                for attempt in 0..3 {
                    let mut req = cache_ref
                        .http
                        .get(&active.stream_url)
                        .header("Range", format!("bytes={offset}-{end}"));
                    if let Some(ua) = active.user_agent.as_deref() {
                        req = req.header("User-Agent", ua);
                    }

                    let resp = match req.send().await {
                        Ok(r) if r.status().is_success() => r,
                        Ok(r) if r.status().as_u16() == 416 => {
                            eof = true;
                            chunk_ok = true;
                            break;
                        }
                        _ => {
                            if attempt < 2 {
                                tokio::time::sleep(Duration::from_millis(300)).await;
                            }
                            continue;
                        }
                    };

                    match resp.bytes().await {
                        Ok(bytes) if !bytes.is_empty() => {
                            if file.write_all(&bytes).await.is_err() {
                                break;
                            }
                            let _ = file.flush().await;
                            offset += bytes.len() as u64;
                            active.written_bytes.store(offset, Ordering::Release);
                            active.notify.notify_waiters();
                            chunk_ok = true;
                            break;
                        }
                        _ => {
                            if attempt < 2 {
                                tokio::time::sleep(Duration::from_millis(300)).await;
                            }
                        }
                    }
                }

                if eof {
                    break;
                }
                if !chunk_ok {
                    ok = false;
                    break;
                }
            }

            drop(file);

            if ok && offset > 0 {
                let mut renamed = false;
                for _ in 0..8 {
                    if fs::rename(&bg_part, &bg_final).is_ok() {
                        renamed = true;
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                if !renamed {
                    if fs::copy(&bg_part, &bg_final).is_ok() {
                        let _ = fs::remove_file(&bg_part);
                        renamed = true;
                    }
                }
                if renamed {
                    let _ = cache_ref.evict_if_needed(&bg_key);
                }
                active.finished.store(true, Ordering::Release);
            } else {
                let _ = fs::remove_file(&bg_part);
                active.failed.store(true, Ordering::Release);
            }

            active.notify.notify_waiters();

            if let Ok(mut guard) = cache_ref.active.write() {
                guard.remove(&bg_key);
            }
        });

        let total_cache = self.stats().total_bytes;
        Ok(CacheResult {
            key,
            size_bytes: total_size,
            was_cached: false,
            total_cache_bytes: total_cache,
        })
    }

    /// Returns `(total_size, mime_type)` for the local HTTP streaming server (Android).
    pub fn get_stream_meta(&self, raw_key: &str) -> Option<(u64, String)> {
        let safe_key: String = raw_key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if safe_key.is_empty() {
            return None;
        }

        if let Ok(meta) = fs::metadata(&self.audio_path(&safe_key)) {
            if meta.len() > 0 {
                return Some((meta.len(), self.lookup_mime(&safe_key)));
            }
        }

        if let Ok(guard) = self.active.read() {
            if let Some(active) = guard.get(&safe_key) {
                if active.total_size > 0 && !active.failed.load(Ordering::Acquire) {
                    return Some((active.total_size, active.mime_type.clone()));
                }
            }
        }

        if let Ok(meta) = fs::metadata(&self.audio_path(&safe_key)) {
            if meta.len() > 0 {
                return Some((meta.len(), self.lookup_mime(&safe_key)));
            }
        }

        None
    }

    /// Streams the next chunk (`<= 64 KB`) at `cursor..=end` for the local HTTP
    /// streaming server, waiting cleanly for background chunks if still downloading.
    pub async fn read_stream_chunk(&self, raw_key: &str, cursor: u64, end: u64) -> Option<Vec<u8>> {
        let safe_key: String = raw_key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if safe_key.is_empty() || cursor > end {
            return None;
        }

        let chunk_end = end.min(cursor.saturating_add(STREAM_CHUNK_BYTES - 1));

        // Fast path: fully cached on disk
        if let Some(bytes) = read_raw_bytes(&self.audio_path(&safe_key), cursor, chunk_end) {
            return Some(bytes);
        }

        // Progressive path: currently downloading in background
        let active = self.active.read().ok()?.get(&safe_key).cloned();
        let Some(active) = active else {
            return read_raw_bytes(&self.audio_path(&safe_key), cursor, chunk_end);
        };

        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let notified = active.notify.notified();
            let written = active.written_bytes.load(Ordering::Acquire);

            if written > cursor {
                let avail_end = chunk_end.min(written - 1);
                if let Some(bytes) = read_raw_bytes(&self.part_path(&safe_key), cursor, avail_end) {
                    return Some(bytes);
                }
                if let Some(bytes) = read_raw_bytes(&self.audio_path(&safe_key), cursor, chunk_end) {
                    return Some(bytes);
                }
            }

            if active.finished.load(Ordering::Acquire) {
                return read_raw_bytes(&self.audio_path(&safe_key), cursor, chunk_end);
            }

            if active.failed.load(Ordering::Acquire) {
                return None;
            }

            if Instant::now() >= deadline {
                return None;
            }

            let _ = tokio::time::timeout(Duration::from_millis(250), notified).await;
        }
    }

    /// Serves an HTTP byte range from either the completed cache file, the live
    /// progressive `.part` file, or direct upstream range fetch if seeking ahead.
    pub async fn read_range_async(
        &self,
        raw_key: &str,
        range_header: Option<&str>,
    ) -> Option<RangeSlice> {
        let safe_key: String = raw_key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if safe_key.is_empty() {
            return None;
        }

        // Fast path: fully cached on disk
        if let Some(slice) = self.read_from_file(&self.audio_path(&safe_key), &safe_key, range_header, None) {
            return Some(slice);
        }

        // Progressive path: currently downloading in background
        let active = self.active.read().ok()?.get(&safe_key).cloned();
        let Some(active) = active else {
            // Re-check final file in case background task finished right before lookup
            return self.read_from_file(&self.audio_path(&safe_key), &safe_key, range_header, None);
        };

        let total = active.total_size;
        if total == 0 {
            return None;
        }

        let (start, end, is_partial) = compute_range(range_header, total)?;

        // Wait cleanly for the sequential 1MB chunk downloader (finishes in ~1.2s total)
        // instead of issuing non-sequential upstream Range jumps that YouTube 403s.
        loop {
            let notified = active.notify.notified();
            let written = active.written_bytes.load(Ordering::Acquire);

            if written > start {
                let avail_end = end.min(written - 1);
                if let Some(slice) = read_exact_window(
                    &self.part_path(&safe_key),
                    start,
                    avail_end,
                    total,
                    &active.mime_type,
                    true,
                ) {
                    return Some(slice);
                }
                if let Some(slice) = read_exact_window(
                    &self.audio_path(&safe_key),
                    start,
                    end,
                    total,
                    &active.mime_type,
                    is_partial,
                ) {
                    return Some(slice);
                }
            }

            if active.finished.load(Ordering::Acquire) {
                return self.read_from_file(
                    &self.audio_path(&safe_key),
                    &safe_key,
                    range_header,
                    Some(&active.mime_type),
                );
            }

            if active.failed.load(Ordering::Acquire) {
                return None;
            }

            if tokio::time::timeout(Duration::from_secs(15), notified)
                .await
                .is_err()
            {
                return None;
            }
        }
    }

    fn read_from_file(
        &self,
        path: &PathBuf,
        safe_key: &str,
        range_header: Option<&str>,
        mime_override: Option<&str>,
    ) -> Option<RangeSlice> {
        let meta = fs::metadata(path).ok()?;
        let total = meta.len();
        if total == 0 {
            return None;
        }
        let (start, end, is_partial) = compute_range(range_header, total)?;
        let mime = mime_override
            .map(ToString::to_string)
            .unwrap_or_else(|| self.lookup_mime(safe_key));
        read_exact_window(path, start, end, total, &mime, is_partial)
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

    pub fn evict_key(&self, video_id: &str, quality: BitrateQuality) {
        let key = Self::make_key(video_id, quality);
        if let Ok(mut guard) = self.active.write() {
            guard.remove(&key);
        }
        let _ = fs::remove_file(self.audio_path(&key));
        let _ = fs::remove_file(self.part_path(&key));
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

fn read_raw_bytes(path: &PathBuf, start: u64, max_end: u64) -> Option<Vec<u8>> {
    if max_end < start {
        return None;
    }
    let meta = fs::metadata(path).ok()?;
    let file_len = meta.len();
    if start >= file_len {
        return None;
    }
    let actual_end = max_end.min(file_len - 1);
    let len = (actual_end - start + 1) as usize;
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn read_exact_window(
    path: &PathBuf,
    start: u64,
    end: u64,
    total: u64,
    mime_type: &str,
    is_partial: bool,
) -> Option<RangeSlice> {
    if end < start {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let len = (end - start + 1) as usize;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf).ok()?;

    Some(RangeSlice {
        data: buf,
        start,
        end,
        total,
        mime_type: mime_type.to_string(),
        is_partial,
    })
}

fn compute_range(range_header: Option<&str>, total: u64) -> Option<(u64, u64, bool)> {
    match range_header.and_then(|h| parse_range(h, total)) {
        Some((s, e)) => Some((s, e, true)),
        None => Some((0, total - 1, false)),
    }
}

fn parse_content_range_total(header: &str) -> Option<u64> {
    let (_, total_str) = header.trim().rsplit_once('/')?;
    total_str.trim().parse::<u64>().ok()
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
        (start + MAX_RANGE_SLICE_BYTES - 1).min(total - 1)
    } else {
        end_str.trim().parse::<u64>().ok()?.min(total - 1)
    };

    if requested_end < start {
        return None;
    }

    Some((start, requested_end))
}

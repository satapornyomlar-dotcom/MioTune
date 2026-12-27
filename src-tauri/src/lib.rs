pub mod core;
pub mod overlay;

use crate::core::cache::{CacheStats, RollingCache, DEFAULT_CACHE_LIMIT_BYTES};
use crate::core::spotify::{
    fetch_spotify_embed, is_rate_limit_error, is_spotify_input, match_single_seed,
    parse_csv_tracks, seed_dedup_key, ExternalTrackSeed, ImportProgressEvent, UnmatchedTrack,
};
use crate::core::storage::{LocalStore, SavedPlaylist};
use crate::core::updater::{
    check_github_release, download_apk_with_progress, ReleaseUpdateInfo,
};
use crate::core::{
    AlbumPage, ArtistPage, BitrateQuality, CompositeProvider, ImportedPlaylist, MusicProvider,
    RadioResponse, SearchMode, SearchResponse, StreamSelection, Track,
};
use crate::overlay::{
    normalize_and_validate_shortcut, OverlayConfig, OverlayController, OverlaySyncPayload,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(desktop)]
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, State};
use tokio::sync::RwLock;

const SEARCH_CACHE_TTL_SECS: u64 = 300;

struct AppState {
    provider: Arc<CompositeProvider>,
    cache: Arc<RollingCache>,
    store: LocalStore,
    search_cache: RwLock<HashMap<String, (Instant, SearchResponse)>>,
    stream_port: u16,
    overlay: Arc<OverlayController>,
    is_updating: AtomicBool,
    is_importing: AtomicBool,
    import_cancel: AtomicBool,
    #[cfg(desktop)]
    active_overlay_shortcut: Mutex<Option<tauri_plugin_global_shortcut::Shortcut>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistImportResult {
    target: String,
    source: String,
    playlist: Option<SavedPlaylist>,
    playlists: Vec<SavedPlaylist>,
    liked_tracks: Option<Vec<Track>>,
    total_requested: usize,
    matched_count: usize,
    skipped_count: usize,
    unmatched: Vec<UnmatchedTrack>,
    may_be_truncated: bool,
    cancelled: bool,
    rate_limited: bool,
    notice: Option<String>,
}

struct ImportGuard<'a> {
    is_importing: &'a AtomicBool,
    import_cancel: &'a AtomicBool,
}

impl<'a> Drop for ImportGuard<'a> {
    fn drop(&mut self) {
        self.import_cancel.store(false, Ordering::SeqCst);
        self.is_importing.store(false, Ordering::SeqCst);
    }
}

async fn sleep_interruptible(total_ms: u64, cancel: &AtomicBool) -> bool {
    let mut elapsed = 0u64;
    while elapsed < total_ms {
        if cancel.load(Ordering::SeqCst) {
            return true;
        }
        let step = (total_ms - elapsed).min(150);
        tokio::time::sleep(Duration::from_millis(step)).await;
        elapsed += step;
    }
    cancel.load(Ordering::SeqCst)
}

fn emit_import_progress(app: &tauri::AppHandle, ev: ImportProgressEvent) {
    let _ = app.emit("playlist-import-progress", ev);
}

#[allow(clippy::too_many_arguments)]
async fn run_external_seed_import(
    app: &tauri::AppHandle,
    state: &AppState,
    source: &str,
    target: &str,
    playlist_id: Option<String>,
    playlist_name: String,
    seeds: Vec<ExternalTrackSeed>,
    may_be_truncated: bool,
) -> Result<PlaylistImportResult, String> {
    const CHECKPOINT_EVERY: usize = 20;
    const CHUNK_PACE_MS: u64 = 180;
    const CIRCUIT_BREAKER_LIMIT: usize = 3;

    let is_liked_target = target == "liked";
    let display_name = if is_liked_target {
        "Liked Songs".to_string()
    } else if playlist_name.trim().is_empty() {
        "Imported Playlist".to_string()
    } else {
        playlist_name.trim().to_string()
    };

    let existing_tracks: Vec<Track>;
    let resolved_playlist_id: String;

    if is_liked_target {
        existing_tracks = state.store.list_liked();
        resolved_playlist_id = String::new();
    } else if let Some(existing_pl) = state
        .store
        .find_playlist_by_id_or_name(playlist_id.as_deref(), &display_name)
    {
        resolved_playlist_id = existing_pl.id;
        existing_tracks = existing_pl.tracks;
    } else {
        resolved_playlist_id = playlist_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                format!("pl_{ts}")
            });
        existing_tracks = Vec::new();
    }

    let mut existing_ids: HashSet<String> = existing_tracks.iter().map(|t| t.id.clone()).collect();
    let mut existing_seed_keys: HashSet<String> = existing_tracks
        .iter()
        .map(|t| seed_dedup_key(&t.title, &t.artist))
        .collect();

    let total = seeds.len();
    let mut processed = 0usize;
    let mut matched_count = 0usize;
    let mut skipped_count = 0usize;
    let mut unmatched: Vec<UnmatchedTrack> = Vec::new();
    let mut pending_flush: Vec<Track> = Vec::new();
    let mut consecutive_rate_limits = 0usize;
    let mut cancelled = false;
    let mut rate_limited = false;
    let mut latest_playlist: Option<SavedPlaylist> = None;

    emit_import_progress(
        app,
        ImportProgressEvent {
            phase: "matching".into(),
            playlist_name: display_name.clone(),
            processed: 0,
            total,
            matched: 0,
            skipped: 0,
            failed: 0,
            current_track: String::new(),
            detail: "Matching tracks on YouTube Music...".into(),
        },
    );

    let mut idx = 0usize;
    while idx < total {
        if state.import_cancel.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }

        // Collect up to 2 non-duplicate seeds for controlled concurrency
        let mut batch: Vec<ExternalTrackSeed> = Vec::with_capacity(2);
        while idx < total && batch.len() < 2 {
            let seed = &seeds[idx];
            idx += 1;
            let key = seed_dedup_key(&seed.title, &seed.artist);
            if !key.is_empty() && existing_seed_keys.contains(&key) {
                skipped_count += 1;
                processed += 1;
                continue;
            }
            batch.push(seed.clone());
        }

        if batch.is_empty() {
            emit_import_progress(
                app,
                ImportProgressEvent {
                    phase: "matching".into(),
                    playlist_name: display_name.clone(),
                    processed,
                    total,
                    matched: matched_count,
                    skipped: skipped_count,
                    failed: unmatched.len(),
                    current_track: String::new(),
                    detail: "Skipping already imported tracks...".into(),
                },
            );
            continue;
        }

        let current_label = if batch[0].artist.is_empty() {
            batch[0].title.clone()
        } else {
            format!("{} — {}", batch[0].artist, batch[0].title)
        };
        emit_import_progress(
            app,
            ImportProgressEvent {
                phase: "matching".into(),
                playlist_name: display_name.clone(),
                processed,
                total,
                matched: matched_count,
                skipped: skipped_count,
                failed: unmatched.len(),
                current_track: current_label,
                detail: "Matching tracks on YouTube Music...".into(),
            },
        );

        let results: Vec<(ExternalTrackSeed, Result<Option<Track>, crate::core::CoreError>)> =
            if batch.len() == 2 {
                let s0 = batch[0].clone();
                let s1 = batch[1].clone();
                let (r0, r1) = tokio::join!(
                    match_single_seed(&state.provider, &s0),
                    match_single_seed(&state.provider, &s1)
                );
                vec![(s0, r0), (s1, r1)]
            } else {
                let s0 = batch[0].clone();
                let r0 = match_single_seed(&state.provider, &s0).await;
                vec![(s0, r0)]
            };

        for (seed, mut res) in results {
            if state.import_cancel.load(Ordering::SeqCst) {
                cancelled = true;
                break;
            }

            // Exponential backoff retry on HTTP 429 + Circuit Breaker protection
            if matches!(&res, Err(err) if is_rate_limit_error(err)) {
                consecutive_rate_limits += 1;
                if consecutive_rate_limits >= CIRCUIT_BREAKER_LIMIT {
                    rate_limited = true;
                    break;
                }

                let backoff_ms = match consecutive_rate_limits {
                    1 => 2_000,
                    _ => 5_000,
                };
                emit_import_progress(
                    app,
                    ImportProgressEvent {
                        phase: "rate_limited".into(),
                        playlist_name: display_name.clone(),
                        processed,
                        total,
                        matched: matched_count,
                        skipped: skipped_count,
                        failed: unmatched.len(),
                        current_track: seed.title.clone(),
                        detail: format!(
                            "YouTube Music rate-limited requests — pausing {}s before retrying...",
                            backoff_ms / 1000
                        ),
                    },
                );
                if sleep_interruptible(backoff_ms, &state.import_cancel).await {
                    cancelled = true;
                    break;
                }

                res = match_single_seed(&state.provider, &seed).await;
                if matches!(&res, Err(retry_err) if is_rate_limit_error(retry_err)) {
                    consecutive_rate_limits += 1;
                    if consecutive_rate_limits >= CIRCUIT_BREAKER_LIMIT {
                        rate_limited = true;
                        break;
                    }
                }
            }

            processed += 1;
            match res {
                Ok(Some(track)) => {
                    consecutive_rate_limits = 0;
                    if existing_ids.insert(track.id.clone()) {
                        existing_seed_keys.insert(seed_dedup_key(&seed.title, &seed.artist));
                        existing_seed_keys.insert(seed_dedup_key(&track.title, &track.artist));
                        pending_flush.push(track);
                        matched_count += 1;
                    } else {
                        skipped_count += 1;
                    }
                }
                Ok(None) => {
                    consecutive_rate_limits = 0;
                    unmatched.push(UnmatchedTrack {
                        title: seed.title,
                        artist: seed.artist,
                    });
                }
                Err(_) => {
                    unmatched.push(UnmatchedTrack {
                        title: seed.title,
                        artist: seed.artist,
                    });
                }
            }
        }

        // Checkpoint flush every 20 newly matched tracks so background kills or cancellations keep progress
        if pending_flush.len() >= CHECKPOINT_EVERY {
            if is_liked_target {
                let _ = state.store.add_liked_bulk(&pending_flush);
            } else if let Ok((pl, _)) =
                state
                    .store
                    .merge_playlist_tracks(&resolved_playlist_id, &display_name, &pending_flush)
            {
                latest_playlist = Some(pl);
            }
            pending_flush.clear();
        }

        if cancelled || rate_limited {
            break;
        }

        if idx < total && sleep_interruptible(CHUNK_PACE_MS, &state.import_cancel).await {
            cancelled = true;
            break;
        }
    }

    emit_import_progress(
        app,
        ImportProgressEvent {
            phase: "saving".into(),
            playlist_name: display_name.clone(),
            processed,
            total,
            matched: matched_count,
            skipped: skipped_count,
            failed: unmatched.len(),
            current_track: String::new(),
            detail: "Saving imported tracks...".into(),
        },
    );

    // Final flush
    let liked_tracks = if is_liked_target {
        if !pending_flush.is_empty() {
            let (_, updated) = state
                .store
                .add_liked_bulk(&pending_flush)
                .map_err(|e| e.to_string())?;
            Some(updated)
        } else {
            Some(state.store.list_liked())
        }
    } else {
        if !pending_flush.is_empty() {
            let (pl, _) = state
                .store
                .merge_playlist_tracks(&resolved_playlist_id, &display_name, &pending_flush)
                .map_err(|e| e.to_string())?;
            latest_playlist = Some(pl);
        } else if latest_playlist.is_none() && (matched_count > 0 || skipped_count > 0) {
            latest_playlist = state
                .store
                .find_playlist_by_id_or_name(Some(&resolved_playlist_id), &display_name);
        }
        None
    };

    let playlists = state.store.list_playlists();

    let notice = if rate_limited {
        Some(format!(
            "Paused early due to YouTube Music rate limits. Saved {} matched track(s) — wait a minute and import again to resume remaining tracks automatically.",
            matched_count
        ))
    } else if cancelled {
        Some(format!(
            "Import cancelled. Saved {} matched track(s) so far.",
            matched_count
        ))
    } else if may_be_truncated {
        Some("Spotify link embeds provide up to the first 100 tracks. If this playlist has more than 100 tracks, export it as a .CSV (e.g. via Exportify) and use Import CSV to get everything.".into())
    } else {
        None
    };

    emit_import_progress(
        app,
        ImportProgressEvent {
            phase: "done".into(),
            playlist_name: display_name,
            processed,
            total,
            matched: matched_count,
            skipped: skipped_count,
            failed: unmatched.len(),
            current_track: String::new(),
            detail: "Done".into(),
        },
    );

    Ok(PlaylistImportResult {
        target: if is_liked_target {
            "liked".into()
        } else {
            "playlist".into()
        },
        source: source.to_string(),
        playlist: latest_playlist,
        playlists,
        liked_tracks,
        total_requested: total,
        matched_count,
        skipped_count,
        unmatched,
        may_be_truncated,
        cancelled,
        rate_limited,
        notice,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaybackPayload {
    selection: StreamSelection,
    playback_url: String,
    cached: bool,
    on_demand: bool,
    effective_quality: BitrateQuality,
    cache_bytes: u64,
    total_cache_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeFeed {
    recent: Vec<Track>,
    top: Vec<Track>,
    recommended: Vec<Track>,
    trending: Vec<Track>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToggleLikeResult {
    liked: bool,
    tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CreatePlaylistResult {
    created: SavedPlaylist,
    playlists: Vec<SavedPlaylist>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TogglePlaylistTrackResult {
    added: bool,
    playlists: Vec<SavedPlaylist>,
}

fn protocol_url_for_key(key: &str, stream_port: u16) -> String {
    #[cfg(any(target_os = "android", target_os = "windows"))]
    {
        if stream_port > 0 {
            return format!("http://127.0.0.1:{stream_port}/track/{key}");
        }
        format!("http://miotune.localhost/track/{key}")
    }
    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        let _ = stream_port;
        format!("miotune://localhost/track/{key}")
    }
}

#[tauri::command]
async fn search_music(
    query: String,
    mode: Option<SearchMode>,
    state: State<'_, AppState>,
) -> Result<SearchResponse, String> {
    let search_mode = mode.unwrap_or_default();
    let norm = query.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return Ok(SearchResponse {
            top_artist: None,
            artists: Vec::new(),
            songs: Vec::new(),
        });
    }

    let cache_key = format!("{}:{}", search_mode.as_str(), norm);

    {
        let guard = state.search_cache.read().await;
        if let Some((ts, cached)) = guard.get(&cache_key) {
            if ts.elapsed() < Duration::from_secs(SEARCH_CACHE_TTL_SECS) {
                return Ok(cached.clone());
            }
        }
    }

    let results = match search_mode {
        SearchMode::Songs => state
            .provider
            .innertube
            .search_rich(&query)
            .await
            .map_err(|err| err.to_string())?,
        SearchMode::Live => state
            .provider
            .innertube
            .search_live(&query)
            .await
            .map_err(|err| err.to_string())?,
        SearchMode::Podcast => state
            .provider
            .innertube
            .search_podcasts(&query)
            .await
            .map_err(|err| err.to_string())?,
    };

    {
        let mut guard = state.search_cache.write().await;
        if guard.len() > 64 {
            guard.clear();
        }
        guard.insert(cache_key, (Instant::now(), results.clone()));
    }

    Ok(results)
}

#[tauri::command]
async fn search_songs(query: String, state: State<'_, AppState>) -> Result<Vec<Track>, String> {
    let resp = search_music(query, Some(SearchMode::Songs), state).await?;
    Ok(resp.songs)
}

#[tauri::command]
async fn get_search_suggestions(
    input: String,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    Ok(state.provider.innertube.suggest(&input).await)
}

#[tauri::command]
async fn get_artist_page(
    artist_id: String,
    state: State<'_, AppState>,
) -> Result<ArtistPage, String> {
    state
        .provider
        .innertube
        .get_artist_page(&artist_id)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn get_album_page(
    album_id: String,
    state: State<'_, AppState>,
) -> Result<AlbumPage, String> {
    state
        .provider
        .innertube
        .get_album_page(&album_id)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn get_playlist_tracks(
    playlist_id: String,
    state: State<'_, AppState>,
) -> Result<ImportedPlaylist, String> {
    state
        .provider
        .get_playlist(&playlist_id)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn get_radio_queue(
    video_id: Option<String>,
    playlist_id: Option<String>,
    chip_params: Option<String>,
    state: State<'_, AppState>,
) -> Result<RadioResponse, String> {
    Ok(state
        .provider
        .innertube
        .get_radio(
            video_id.as_deref(),
            playlist_id.as_deref(),
            chip_params.as_deref(),
        )
        .await)
}

#[tauri::command]
async fn get_mode_up_next(
    video_id: String,
    title: String,
    artist: String,
    mode: SearchMode,
    state: State<'_, AppState>,
) -> Result<Vec<Track>, String> {
    match mode {
        SearchMode::Live => Ok(state
            .provider
            .innertube
            .get_live_up_next(&video_id, &title, &artist)
            .await),
        SearchMode::Podcast => Ok(state
            .provider
            .innertube
            .get_podcast_up_next(&video_id, &title, &artist)
            .await),
        SearchMode::Songs => Ok(state.provider.innertube.fetch_related(&video_id).await),
    }
}

#[tauri::command]
async fn get_live_feed(state: State<'_, AppState>) -> Result<Vec<Track>, String> {
    let top_artists: Vec<String> = state
        .store
        .get_top_tracks(6)
        .into_iter()
        .map(|t| t.artist)
        .collect();
    Ok(state.provider.innertube.get_live_feed(&top_artists).await)
}

#[tauri::command]
async fn get_podcast_feed(state: State<'_, AppState>) -> Result<Vec<Track>, String> {
    Ok(state.provider.innertube.get_podcast_feed().await)
}

#[tauri::command]
async fn get_audio_stream(
    video_id: String,
    quality: BitrateQuality,
    media_type: Option<String>,
    state: State<'_, AppState>,
) -> Result<PlaybackPayload, String> {
    // Podcasts automatically use Low (~48-64k) bitrate to cut mobile data usage in half
    let is_podcast = media_type.as_deref() == Some("podcast");
    let effective_quality = if is_podcast {
        BitrateQuality::Low
    } else {
        quality
    };

    let mut selection = state
        .provider
        .get_audio_stream(&video_id, effective_quality)
        .await
        .map_err(|err| err.to_string())?;

    if selection.track.media_type.is_none() {
        selection.track.media_type = media_type;
    }

    // Record normal songs & live tracks in play history (keep Home "Listen Again" music-focused)
    if !is_podcast {
        let _ = state.store.record_play(selection.track.clone());
    }

    let res = state
        .cache
        .start_progressive(
            &selection.track.id,
            effective_quality,
            &selection.stream.url,
            &selection.stream.mime_type,
            selection.stream.user_agent.as_deref(),
            selection.stream.content_length,
            selection.track.duration_secs,
            true, // Cancel previous track's background download immediately to save mobile GB
        )
        .await
        .map_err(|err| err.to_string())?;

    Ok(PlaybackPayload {
        playback_url: protocol_url_for_key(&res.key, state.stream_port),
        cached: res.was_cached,
        on_demand: res.on_demand,
        effective_quality,
        cache_bytes: res.size_bytes,
        total_cache_bytes: res.total_cache_bytes,
        selection,
    })
}

#[tauri::command]
async fn get_related_tracks(
    video_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<Track>, String> {
    Ok(state.provider.innertube.fetch_related(&video_id).await)
}

#[tauri::command]
async fn prefetch_track(
    video_id: String,
    quality: BitrateQuality,
    media_type: Option<String>,
    duration_secs: Option<i64>,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    // Never prefetch podcasts or long tracks (> 15 min) to protect mobile data allowance
    if media_type.as_deref() == Some("podcast")
        || duration_secs.unwrap_or(0) > crate::core::cache::LONG_TRACK_DURATION_SECS
    {
        return Ok(false);
    }

    let Ok(selection) = state.provider.get_audio_stream(&video_id, quality).await else {
        return Ok(false);
    };

    if RollingCache::is_long_track(selection.track.duration_secs, selection.stream.content_length) {
        return Ok(false);
    }

    let ok = state
        .cache
        .start_progressive(
            &selection.track.id,
            quality,
            &selection.stream.url,
            &selection.stream.mime_type,
            selection.stream.user_agent.as_deref(),
            selection.stream.content_length,
            selection.track.duration_secs,
            false,
        )
        .await
        .is_ok();
    Ok(ok)
}

#[tauri::command]
async fn get_home_feed(state: State<'_, AppState>) -> Result<HomeFeed, String> {
    let is_regular_song = |t: &Track| {
        !matches!(t.media_type.as_deref(), Some("live") | Some("podcast"))
    };
    let recent: Vec<Track> = state
        .store
        .get_recent_tracks(16)
        .into_iter()
        .filter(is_regular_song)
        .take(8)
        .collect();
    let top: Vec<Track> = state
        .store
        .get_top_tracks(16)
        .into_iter()
        .filter(is_regular_song)
        .take(8)
        .collect();

    let trending_fut = state.provider.innertube.get_home_trending();
    let rec_fut = async {
        let mut recommended = Vec::new();
        let mut seen: HashSet<String> = recent.iter().map(|t| t.id.clone()).collect();
        for t in &top {
            seen.insert(t.id.clone());
        }

        for seed in top.iter().take(2) {
            let rel = state.provider.innertube.fetch_related(&seed.id).await;
            for track in rel {
                if seen.insert(track.id.clone()) {
                    recommended.push(track);
                    if recommended.len() >= 15 {
                        break;
                    }
                }
            }
            if recommended.len() >= 15 {
                break;
            }
        }
        recommended
    };

    let (trending, recommended) = tokio::join!(trending_fut, rec_fut);

    Ok(HomeFeed {
        recent,
        top,
        recommended,
        trending,
    })
}

#[tauri::command]
async fn list_liked_tracks(state: State<'_, AppState>) -> Result<Vec<Track>, String> {
    Ok(state.store.list_liked())
}

#[tauri::command]
async fn toggle_like_track(
    track: Track,
    state: State<'_, AppState>,
) -> Result<ToggleLikeResult, String> {
    let (liked, tracks) = state
        .store
        .toggle_like(track)
        .map_err(|err| err.to_string())?;
    Ok(ToggleLikeResult { liked, tracks })
}

#[tauri::command]
async fn import_playlist(
    url_or_id: String,
    state: State<'_, AppState>,
) -> Result<SavedPlaylist, String> {
    let imported = state
        .provider
        .get_playlist(&url_or_id)
        .await
        .map_err(|err| err.to_string())?;

    let saved = SavedPlaylist {
        id: imported.id,
        name: imported.name,
        tracks: imported.tracks,
    };

    state
        .store
        .save_playlist(saved.clone())
        .map_err(|err| err.to_string())?;

    Ok(saved)
}

#[tauri::command]
async fn import_external_link(
    url_or_id: String,
    target: Option<String>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<PlaylistImportResult, String> {
    let trimmed = url_or_id.trim();
    if trimmed.is_empty() {
        return Err("Please paste a Spotify or YouTube playlist link.".into());
    }

    if state
        .is_importing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Another import is already in progress. Cancel it or wait for it to finish.".into());
    }
    state.import_cancel.store(false, Ordering::SeqCst);
    let _guard = ImportGuard {
        is_importing: &state.is_importing,
        import_cancel: &state.import_cancel,
    };

    let resolved_target = if target.as_deref() == Some("liked") {
        "liked"
    } else {
        "playlist"
    };

    if is_spotify_input(trimmed) {
        emit_import_progress(
            &app,
            ImportProgressEvent {
                phase: "fetching".into(),
                playlist_name: "Spotify".into(),
                processed: 0,
                total: 0,
                matched: 0,
                skipped: 0,
                failed: 0,
                current_track: String::new(),
                detail: "Fetching track list from Spotify...".into(),
            },
        );

        let external = fetch_spotify_embed(trimmed)
            .await
            .map_err(|err| err.to_string())?;

        if state.import_cancel.load(Ordering::SeqCst) {
            return Ok(PlaylistImportResult {
                target: resolved_target.into(),
                source: "spotify_link".into(),
                playlist: None,
                playlists: state.store.list_playlists(),
                liked_tracks: None,
                total_requested: external.tracks.len(),
                matched_count: 0,
                skipped_count: 0,
                unmatched: Vec::new(),
                may_be_truncated: false,
                cancelled: true,
                rate_limited: false,
                notice: Some("Import cancelled.".into()),
            });
        }

        run_external_seed_import(
            &app,
            &state,
            "spotify_link",
            resolved_target,
            Some(external.id),
            external.name,
            external.tracks,
            external.may_be_truncated,
        )
        .await
    } else {
        emit_import_progress(
            &app,
            ImportProgressEvent {
                phase: "fetching".into(),
                playlist_name: "YouTube Playlist".into(),
                processed: 0,
                total: 0,
                matched: 0,
                skipped: 0,
                failed: 0,
                current_track: String::new(),
                detail: "Fetching YouTube playlist tracks...".into(),
            },
        );

        let imported = state
            .provider
            .get_playlist(trimmed)
            .await
            .map_err(|err| err.to_string())?;

        let total = imported.tracks.len();
        let (playlist, playlists, liked_tracks, matched_count, skipped_count) =
            if resolved_target == "liked" {
                let (added, updated_liked) = state
                    .store
                    .add_liked_bulk(&imported.tracks)
                    .map_err(|err| err.to_string())?;
                (
                    None,
                    state.store.list_playlists(),
                    Some(updated_liked),
                    added,
                    total.saturating_sub(added),
                )
            } else {
                let before_count = state
                    .store
                    .find_playlist_by_id_or_name(Some(&imported.id), &imported.name)
                    .map(|p| p.tracks.len())
                    .unwrap_or(0);
                let (pl, all_pls) = state
                    .store
                    .merge_playlist_tracks(&imported.id, &imported.name, &imported.tracks)
                    .map_err(|err| err.to_string())?;
                let added = pl.tracks.len().saturating_sub(before_count);
                (
                    Some(pl),
                    all_pls,
                    None,
                    added,
                    total.saturating_sub(added),
                )
            };

        emit_import_progress(
            &app,
            ImportProgressEvent {
                phase: "done".into(),
                playlist_name: imported.name,
                processed: total,
                total,
                matched: matched_count,
                skipped: skipped_count,
                failed: 0,
                current_track: String::new(),
                detail: "Done".into(),
            },
        );

        Ok(PlaylistImportResult {
            target: resolved_target.into(),
            source: "youtube_link".into(),
            playlist,
            playlists,
            liked_tracks,
            total_requested: total,
            matched_count,
            skipped_count,
            unmatched: Vec::new(),
            may_be_truncated: false,
            cancelled: false,
            rate_limited: false,
            notice: None,
        })
    }
}

#[tauri::command]
async fn import_csv_tracks(
    csv_content: String,
    playlist_name: String,
    target: Option<String>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<PlaylistImportResult, String> {
    let seeds = parse_csv_tracks(&csv_content).map_err(|err| err.to_string())?;

    if state
        .is_importing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Another import is already in progress. Cancel it or wait for it to finish.".into());
    }
    state.import_cancel.store(false, Ordering::SeqCst);
    let _guard = ImportGuard {
        is_importing: &state.is_importing,
        import_cancel: &state.import_cancel,
    };

    let resolved_target = if target.as_deref() == Some("liked") {
        "liked"
    } else {
        "playlist"
    };

    run_external_seed_import(
        &app,
        &state,
        "csv",
        resolved_target,
        None,
        playlist_name,
        seeds,
        false,
    )
    .await
}

#[tauri::command]
fn cancel_playlist_import(state: State<'_, AppState>) -> bool {
    state.import_cancel.store(true, Ordering::SeqCst);
    state.is_importing.load(Ordering::SeqCst)
}

#[tauri::command]
async fn list_playlists(state: State<'_, AppState>) -> Result<Vec<SavedPlaylist>, String> {
    Ok(state.store.list_playlists())
}

#[tauri::command]
async fn delete_playlist(
    playlist_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<SavedPlaylist>, String> {
    state
        .store
        .delete_playlist(&playlist_id)
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn create_playlist(
    name: String,
    initial_track: Option<Track>,
    state: State<'_, AppState>,
) -> Result<CreatePlaylistResult, String> {
    let (created, playlists) = state
        .store
        .create_playlist(&name, initial_track)
        .map_err(|err| err.to_string())?;
    Ok(CreatePlaylistResult { created, playlists })
}

#[tauri::command]
async fn toggle_track_in_playlist(
    playlist_id: String,
    track: Track,
    state: State<'_, AppState>,
) -> Result<TogglePlaylistTrackResult, String> {
    let (added, playlists) = state
        .store
        .toggle_track_in_playlist(&playlist_id, track)
        .map_err(|err| err.to_string())?;
    Ok(TogglePlaylistTrackResult { added, playlists })
}

#[tauri::command]
async fn remove_track_from_playlist(
    playlist_id: String,
    track_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<SavedPlaylist>, String> {
    state
        .store
        .remove_track_from_playlist(&playlist_id, &track_id)
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn get_cache_stats(state: State<'_, AppState>) -> Result<CacheStats, String> {
    Ok(state.cache.stats())
}

#[tauri::command]
async fn clear_cache(state: State<'_, AppState>) -> Result<CacheStats, String> {
    Ok(state.cache.clear())
}

#[tauri::command]
async fn invalidate_cached_track(
    video_id: String,
    quality: BitrateQuality,
    state: State<'_, AppState>,
) -> Result<(), String> {
    state.cache.evict_key(&video_id, quality);
    Ok(())
}

#[tauri::command]
async fn check_release_update() -> Result<ReleaseUpdateInfo, String> {
    check_github_release(env!("CARGO_PKG_VERSION"))
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn download_android_apk(url: String, app: tauri::AppHandle) -> Result<String, String> {
    let updates_dir = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("miotune-cache"))
        .join("updates");

    let app_clone = app.clone();
    let saved_path = download_apk_with_progress(&url, &updates_dir, move |progress| {
        let _ = app_clone.emit("android-apk-progress", progress);
    })
    .await
    .map_err(|err| err.to_string())?;

    Ok(saved_path.to_string_lossy().to_string())
}

#[tauri::command]
async fn get_instances(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    Ok(state.provider.piped.get_instances().await)
}

#[tauri::command]
async fn set_instances(
    instances: Vec<String>,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    state
        .provider
        .piped
        .set_instances(instances)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn get_overlay_config(state: State<'_, AppState>) -> OverlayConfig {
    state.overlay.get_config()
}

#[cfg(target_os = "windows")]
fn parse_windows_overlay_shortcut(
    normalized: &str,
) -> Result<tauri_plugin_global_shortcut::Shortcut, String> {
    use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

    let mut mods = Modifiers::empty();
    let mut key_code: Option<Code> = None;

    for part in normalized.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part {
            "Ctrl" => mods |= Modifiers::CONTROL,
            "Alt" => mods |= Modifiers::ALT,
            "Shift" => mods |= Modifiers::SHIFT,
            "Super" => mods |= Modifiers::SUPER,
            k => {
                let code = match k {
                    "A" => Code::KeyA,
                    "B" => Code::KeyB,
                    "C" => Code::KeyC,
                    "D" => Code::KeyD,
                    "E" => Code::KeyE,
                    "F" => Code::KeyF,
                    "G" => Code::KeyG,
                    "H" => Code::KeyH,
                    "I" => Code::KeyI,
                    "J" => Code::KeyJ,
                    "K" => Code::KeyK,
                    "L" => Code::KeyL,
                    "M" => Code::KeyM,
                    "N" => Code::KeyN,
                    "O" => Code::KeyO,
                    "P" => Code::KeyP,
                    "Q" => Code::KeyQ,
                    "R" => Code::KeyR,
                    "S" => Code::KeyS,
                    "T" => Code::KeyT,
                    "U" => Code::KeyU,
                    "V" => Code::KeyV,
                    "W" => Code::KeyW,
                    "X" => Code::KeyX,
                    "Y" => Code::KeyY,
                    "Z" => Code::KeyZ,
                    "0" => Code::Digit0,
                    "1" => Code::Digit1,
                    "2" => Code::Digit2,
                    "3" => Code::Digit3,
                    "4" => Code::Digit4,
                    "5" => Code::Digit5,
                    "6" => Code::Digit6,
                    "7" => Code::Digit7,
                    "8" => Code::Digit8,
                    "9" => Code::Digit9,
                    "F1" => Code::F1,
                    "F2" => Code::F2,
                    "F3" => Code::F3,
                    "F4" => Code::F4,
                    "F5" => Code::F5,
                    "F6" => Code::F6,
                    "F7" => Code::F7,
                    "F8" => Code::F8,
                    "F9" => Code::F9,
                    "F10" => Code::F10,
                    "F11" => Code::F11,
                    "F12" => Code::F12,
                    "F13" => Code::F13,
                    "F14" => Code::F14,
                    "F15" => Code::F15,
                    "F16" => Code::F16,
                    "F17" => Code::F17,
                    "F18" => Code::F18,
                    "F19" => Code::F19,
                    "F20" => Code::F20,
                    "F21" => Code::F21,
                    "F22" => Code::F22,
                    "F23" => Code::F23,
                    "F24" => Code::F24,
                    "Space" => Code::Space,
                    "Tab" => Code::Tab,
                    "Insert" => Code::Insert,
                    "Delete" => Code::Delete,
                    "Home" => Code::Home,
                    "End" => Code::End,
                    "PageUp" => Code::PageUp,
                    "PageDown" => Code::PageDown,
                    "Up" => Code::ArrowUp,
                    "Down" => Code::ArrowDown,
                    "Left" => Code::ArrowLeft,
                    "Right" => Code::ArrowRight,
                    "Backquote" => Code::Backquote,
                    "Minus" => Code::Minus,
                    "Equal" => Code::Equal,
                    "BracketLeft" => Code::BracketLeft,
                    "BracketRight" => Code::BracketRight,
                    "Semicolon" => Code::Semicolon,
                    "Quote" => Code::Quote,
                    "Comma" => Code::Comma,
                    "Period" => Code::Period,
                    "Slash" => Code::Slash,
                    "Backslash" => Code::Backslash,
                    _ => return Err(format!("Unsupported shortcut key '{k}'")),
                };
                key_code = Some(code);
            }
        }
    }

    if mods.is_empty() {
        return Err("Shortcut must include Alt, Ctrl, or Shift".into());
    }
    let code = key_code.ok_or_else(|| "Shortcut must include a main key".to_string())?;
    Ok(Shortcut::new(Some(mods), code))
}

#[tauri::command]
fn set_overlay_config(
    enabled: bool,
    shortcut: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<OverlayConfig, String> {
    let normalized = normalize_and_validate_shortcut(&shortcut)?;

    #[cfg(target_os = "windows")]
    {
        use tauri_plugin_global_shortcut::GlobalShortcutExt;

        let parsed = parse_windows_overlay_shortcut(&normalized)?;

        let prev_sc = state
            .active_overlay_shortcut
            .lock()
            .ok()
            .and_then(|g| *g);

        if let Some(old) = prev_sc {
            let _ = app.global_shortcut().unregister(old);
        }

        if enabled {
            if let Err(err) = app.global_shortcut().register(parsed) {
                // Roll back to previous shortcut if the new one is taken by another app
                if let Some(old) = prev_sc {
                    let _ = app.global_shortcut().register(old);
                }
                return Err(format!(
                    "Could not register {normalized} (may be used by another app): {err}"
                ));
            }
            if let Ok(mut guard) = state.active_overlay_shortcut.lock() {
                *guard = Some(parsed);
            }
        } else if let Ok(mut guard) = state.active_overlay_shortcut.lock() {
            *guard = None;
        }
    }

    #[cfg(not(target_os = "windows"))]
    let _ = app;

    Ok(state.overlay.update_config_settings(enabled, normalized))
}

#[tauri::command]
fn set_overlay_opacity(opacity: u8, state: State<'_, AppState>) -> OverlayConfig {
    state.overlay.set_opacity(opacity)
}

#[tauri::command]
fn sync_overlay_state(payload: OverlaySyncPayload, state: State<'_, AppState>) {
    state.overlay.sync_playback(payload);
}

#[tauri::command]
fn overlay_main_set_typing(
    typing: bool,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) {
    state.overlay.set_main_typing(&app, typing);
}

#[tauri::command]
fn overlay_back_to_mini(app: tauri::AppHandle, state: State<'_, AppState>) {
    state.overlay.toggle_from_hotkey(&app);
}

#[tauri::command]
fn overlay_return_to_previous_app(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> bool {
    if state.overlay.return_to_previous_app(&app) {
        return true;
    }
    #[cfg(desktop)]
    {
        let app_inner = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(win) = app_inner.get_webview_window("main") {
                let _ = win.set_always_on_top(false);
                let _ = win.hide();
            }
            let _ = app_inner.emit("miotune-overlay-main", "closed");
        });
    }
    #[cfg(not(desktop))]
    let _ = app;
    false
}

#[tauri::command]
fn prepare_for_update(updating: bool, state: State<'_, AppState>) {
    state.is_updating.store(updating, Ordering::SeqCst);
    if updating {
        state.import_cancel.store(true, Ordering::SeqCst);
        state.cache.cancel_other_downloads("");
        state.overlay.destroy();
    }
}

#[cfg(desktop)]
fn setup_desktop_features(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

    #[cfg(target_os = "windows")]
    {
        let state = app.state::<AppState>();
        state.overlay.attach_main_window(app.handle());
        state.overlay.start(app.handle().clone());
    }

    let show_i = MenuItem::with_id(app, "show", "Show / Hide MioTune", true, None::<&str>)?;
    #[cfg(target_os = "windows")]
    let overlay_i = MenuItem::with_id(app, "toggle-overlay", "Toggle Overlay", true, None::<&str>)?;
    let play_i = MenuItem::with_id(app, "toggle-play", "Play / Pause", true, None::<&str>)?;
    let next_i = MenuItem::with_id(app, "next", "Next Track", true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

    #[cfg(target_os = "windows")]
    let menu = Menu::with_items(app, &[&show_i, &overlay_i, &play_i, &next_i, &quit_i])?;
    #[cfg(not(target_os = "windows"))]
    let menu = Menu::with_items(app, &[&show_i, &play_i, &next_i, &quit_i])?;

    let mut tray_builder = TrayIconBuilder::new()
        .tooltip("MioTune")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                let state = app.state::<AppState>();
                if let Some(win) = app.get_webview_window("main") {
                    if win.is_visible().unwrap_or(false) {
                        let _ = win.set_always_on_top(false);
                        let _ = win.hide();
                    } else {
                        state.overlay.on_main_shown_externally(app);
                        let _ = win.set_always_on_top(false);
                        let _ = win.unminimize();
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                }
            }
            "toggle-overlay" => {
                let state = app.state::<AppState>();
                state.overlay.toggle_from_hotkey(app);
            }
            "toggle-play" => {
                let _ = app.emit("miotune-hotkey", "toggle-play");
            }
            "next" => {
                let _ = app.emit("miotune-hotkey", "next");
            }
            "quit" => {
                let state = app.state::<AppState>();
                state.overlay.destroy();
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                let state = app.state::<AppState>();
                state.overlay.on_main_shown_externally(app);
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.set_always_on_top(false);
                    let _ = win.unminimize();
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
        });

    if let Some(icon) = app.default_window_icon() {
        tray_builder = tray_builder.icon(icon.clone());
    }
    tray_builder.build(app)?;

    app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
    app.handle().plugin(tauri_plugin_process::init())?;

    app.handle().plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(|app, shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    #[cfg(target_os = "windows")]
                    {
                        let state = app.state::<AppState>();
                        let is_overlay = state
                            .active_overlay_shortcut
                            .lock()
                            .ok()
                            .and_then(|g| *g)
                            .is_some_and(|sc| sc == *shortcut);
                        if is_overlay {
                            state.overlay.toggle_from_hotkey(app);
                            return;
                        }
                    }

                    let action = match shortcut.key {
                        Code::MediaPlayPause | Code::KeyP => Some("toggle-play"),
                        Code::MediaTrackNext | Code::ArrowRight => Some("next"),
                        Code::MediaTrackPrevious | Code::ArrowLeft => Some("prev"),
                        Code::ArrowUp => Some("vol-up"),
                        Code::ArrowDown => Some("vol-down"),
                        _ => None,
                    };
                    if let Some(act) = action {
                        let _ = app.emit("miotune-hotkey", act);
                    }
                }
            })
            .build(),
    )?;

    let shortcuts = [
        Shortcut::new(None, Code::MediaPlayPause),
        Shortcut::new(None, Code::MediaTrackNext),
        Shortcut::new(None, Code::MediaTrackPrevious),
        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyP),
        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::ArrowRight),
        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::ArrowLeft),
        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::ArrowUp),
        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::ArrowDown),
    ];

    for sc in shortcuts {
        let _ = app.global_shortcut().register(sc);
    }

    #[cfg(target_os = "windows")]
    {
        let state = app.state::<AppState>();
        let cfg = state.overlay.get_config();
        if cfg.enabled {
            let norm = normalize_and_validate_shortcut(&cfg.shortcut)
                .unwrap_or_else(|_| crate::overlay::DEFAULT_OVERLAY_SHORTCUT.to_string());
            if let Ok(sc) = parse_windows_overlay_shortcut(&norm) {
                if app.global_shortcut().register(sc).is_ok() {
                    if let Ok(mut guard) = state.active_overlay_shortcut.lock() {
                        *guard = Some(sc);
                    }
                }
            }
        }
    }

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(desktop)]
    let builder = tauri::Builder::default().plugin(tauri_plugin_single_instance::init(
        |app, _args, _cwd| {
            let state = app.state::<AppState>();
            state.overlay.on_main_shown_externally(app);
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_always_on_top(false);
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
        },
    ));
    #[cfg(not(desktop))]
    let builder = tauri::Builder::default();

    let builder = builder
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("miotune", |ctx, request, responder| {
            if request.method() == tauri::http::Method::OPTIONS {
                let preflight = tauri::http::Response::builder()
                    .status(204)
                    .header("Access-Control-Allow-Origin", "*")
                    .header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
                    .header("Access-Control-Allow-Headers", "Range")
                    .header(
                        "Access-Control-Expose-Headers",
                        "Content-Range, Accept-Ranges, Content-Length",
                    )
                    .body(Vec::new())
                    .unwrap();
                responder.respond(preflight);
                return;
            }

            let app_handle = ctx.app_handle().clone();
            let key = request
                .uri()
                .path()
                .strip_prefix("/track/")
                .unwrap_or("")
                .to_string();
            let range_header = request
                .headers()
                .get(tauri::http::header::RANGE)
                .and_then(|v| v.to_str().ok())
                .map(ToString::to_string);

            tauri::async_runtime::spawn(async move {
                let state = app_handle.state::<AppState>();
                let response = if let Some(slice) =
                    state.cache.read_range_async(&key, range_header.as_deref()).await
                {
                    let status = if slice.is_partial { 206 } else { 200 };
                    let mut resp = tauri::http::Response::builder()
                        .status(status)
                        .header("Content-Type", slice.mime_type)
                        .header("Accept-Ranges", "bytes")
                        .header("Content-Length", slice.data.len().to_string())
                        .header("Cache-Control", "no-store")
                        .header("Access-Control-Allow-Origin", "*")
                        .header(
                            "Access-Control-Expose-Headers",
                            "Content-Range, Accept-Ranges, Content-Length",
                        );

                    if slice.is_partial {
                        resp = resp.header(
                            "Content-Range",
                            format!("bytes {}-{}/{}", slice.start, slice.end, slice.total),
                        );
                    }

                    resp.body(slice.data).unwrap_or_else(|_| {
                        tauri::http::Response::builder()
                            .status(500)
                            .body(Vec::new())
                            .unwrap()
                    })
                } else {
                    tauri::http::Response::builder()
                        .status(404)
                        .header("Access-Control-Allow-Origin", "*")
                        .body(b"Track not available".to_vec())
                        .unwrap()
                };

                responder.respond(response);
            });
        })
        .setup(|app| {
            let cache_dir = app
                .path()
                .app_cache_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("miotune-cache"))
                .join("tracks");
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("miotune-data"));

            let provider = Arc::new(CompositeProvider::default());
            let cache = Arc::new(RollingCache::with_provider(
                cache_dir,
                DEFAULT_CACHE_LIMIT_BYTES,
                Some(Arc::clone(&provider)),
            ));

            #[cfg(any(target_os = "android", target_os = "windows"))]
            let stream_port = match std::net::TcpListener::bind("127.0.0.1:0") {
                Ok(listener) => {
                    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
                    if port > 0 && listener.set_nonblocking(true).is_ok() {
                        crate::core::stream_server::spawn_from_std(listener, Arc::clone(&cache));
                        port
                    } else {
                        0
                    }
                }
                Err(_) => 0,
            };
            #[cfg(not(any(target_os = "android", target_os = "windows")))]
            let stream_port: u16 = 0;

            let overlay = Arc::new(OverlayController::new(data_dir.clone()));

            app.manage(AppState {
                provider,
                cache,
                store: LocalStore::new(data_dir),
                search_cache: RwLock::new(HashMap::new()),
                stream_port,
                overlay,
                is_updating: AtomicBool::new(false),
                is_importing: AtomicBool::new(false),
                import_cancel: AtomicBool::new(false),
                #[cfg(desktop)]
                active_overlay_shortcut: Mutex::new(None),
            });

            let warm_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = warm_handle.state::<AppState>();
                state.provider.innertube.warm_up().await;
            });

            #[cfg(desktop)]
            {
                let _ = setup_desktop_features(app);
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(desktop)]
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    let state = window.app_handle().state::<AppState>();
                    // Allow clean process exit (including tray icon) when auto-updater installer is replacing binaries
                    if state.is_updating.load(Ordering::SeqCst) {
                        state.cache.cancel_other_downloads("");
                        state.overlay.destroy();
                        window.app_handle().exit(0);
                        return;
                    }
                    if !state.overlay.return_to_previous_app(window.app_handle()) {
                        let _ = window.set_always_on_top(false);
                        let _ = window.hide();
                    }
                    api.prevent_close();
                }
                tauri::WindowEvent::Focused(true) => {
                    let state = window.app_handle().state::<AppState>();
                    state.overlay.on_main_focused(window.app_handle());
                }
                tauri::WindowEvent::Focused(false) => {
                    let state = window.app_handle().state::<AppState>();
                    state.overlay.on_main_blur(window.app_handle());
                }
                _ => {}
            }
            #[cfg(not(desktop))]
            {
                let _ = (window, event);
            }
        })
        .invoke_handler(tauri::generate_handler![
            search_music,
            search_songs,
            get_search_suggestions,
            get_artist_page,
            get_album_page,
            get_playlist_tracks,
            get_radio_queue,
            get_mode_up_next,
            get_live_feed,
            get_podcast_feed,
            get_audio_stream,
            get_related_tracks,
            prefetch_track,
            get_home_feed,
            list_liked_tracks,
            toggle_like_track,
            import_playlist,
            import_external_link,
            import_csv_tracks,
            cancel_playlist_import,
            list_playlists,
            delete_playlist,
            create_playlist,
            toggle_track_in_playlist,
            remove_track_from_playlist,
            get_cache_stats,
            clear_cache,
            invalidate_cached_track,
            check_release_update,
            download_android_apk,
            get_instances,
            set_instances,
            get_overlay_config,
            set_overlay_config,
            set_overlay_opacity,
            sync_overlay_state,
            overlay_main_set_typing,
            overlay_back_to_mini,
            overlay_return_to_previous_app,
            prepare_for_update
        ]);

    builder
        .run(tauri::generate_context!())
        .expect("error while running MioTune");
}

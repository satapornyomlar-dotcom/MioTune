pub mod core;

use crate::core::cache::{CacheStats, RollingCache, DEFAULT_CACHE_LIMIT_BYTES};
use crate::core::storage::{LocalStore, SavedPlaylist};
use crate::core::updater::{check_github_release, ReleaseUpdateInfo};
use crate::core::{
    BitrateQuality, CompositeProvider, MusicProvider, StreamSelection, Track,
};
use serde::Serialize;
use std::collections::HashSet;
use tauri::{Emitter, Manager, State};

struct AppState {
    provider: CompositeProvider,
    cache: RollingCache,
    store: LocalStore,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaybackPayload {
    selection: StreamSelection,
    playback_url: String,
    cached: bool,
    cache_bytes: u64,
    total_cache_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeFeed {
    recent: Vec<Track>,
    top: Vec<Track>,
    recommended: Vec<Track>,
}

fn protocol_url_for_key(key: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("http://miotune.localhost/track/{key}")
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("miotune://localhost/track/{key}")
    }
}

#[tauri::command]
async fn search_songs(query: String, state: State<'_, AppState>) -> Result<Vec<Track>, String> {
    state
        .provider
        .search(&query)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn get_audio_stream(
    video_id: String,
    quality: BitrateQuality,
    state: State<'_, AppState>,
) -> Result<PlaybackPayload, String> {
    let selection = state
        .provider
        .get_audio_stream(&video_id, quality)
        .await
        .map_err(|err| err.to_string())?;

    let _ = state.store.record_play(selection.track.clone());

    match state
        .cache
        .ensure_cached(
            &selection.track.id,
            quality,
            &selection.stream.url,
            &selection.stream.mime_type,
            selection.stream.user_agent.as_deref(),
        )
        .await
    {
        Ok(res) => Ok(PlaybackPayload {
            playback_url: protocol_url_for_key(&res.key),
            cached: true,
            cache_bytes: res.size_bytes,
            total_cache_bytes: res.total_cache_bytes,
            selection,
        }),
        Err(_) => {
            let fallback_url = selection.stream.url.clone();
            let stats = state.cache.stats();
            Ok(PlaybackPayload {
                playback_url: fallback_url,
                cached: false,
                cache_bytes: 0,
                total_cache_bytes: stats.total_bytes,
                selection,
            })
        }
    }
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
    state: State<'_, AppState>,
) -> Result<bool, String> {
    let Ok(selection) = state.provider.get_audio_stream(&video_id, quality).await else {
        return Ok(false);
    };
    let ok = state
        .cache
        .ensure_cached(
            &selection.track.id,
            quality,
            &selection.stream.url,
            &selection.stream.mime_type,
            selection.stream.user_agent.as_deref(),
        )
        .await
        .is_ok();
    Ok(ok)
}

#[tauri::command]
async fn get_home_feed(state: State<'_, AppState>) -> Result<HomeFeed, String> {
    let recent = state.store.get_recent_tracks(8);
    let top = state.store.get_top_tracks(8);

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

    Ok(HomeFeed {
        recent,
        top,
        recommended,
    })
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
async fn get_cache_stats(state: State<'_, AppState>) -> Result<CacheStats, String> {
    Ok(state.cache.stats())
}

#[tauri::command]
async fn clear_cache(state: State<'_, AppState>) -> Result<CacheStats, String> {
    Ok(state.cache.clear())
}

#[tauri::command]
async fn check_release_update() -> Result<ReleaseUpdateInfo, String> {
    check_github_release(env!("CARGO_PKG_VERSION"))
        .await
        .map_err(|err| err.to_string())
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

#[cfg(desktop)]
fn setup_desktop_features(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

    let show_i = MenuItem::with_id(app, "show", "Show / Hide MioTune", true, None::<&str>)?;
    let play_i = MenuItem::with_id(app, "toggle-play", "Play / Pause", true, None::<&str>)?;
    let next_i = MenuItem::with_id(app, "next", "Next Track", true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_i, &play_i, &next_i, &quit_i])?;

    let mut tray_builder = TrayIconBuilder::new()
        .tooltip("MioTune")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(win) = app.get_webview_window("main") {
                    if win.is_visible().unwrap_or(false) {
                        let _ = win.hide();
                    } else {
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                }
            }
            "toggle-play" => {
                let _ = app.emit("miotune-hotkey", "toggle-play");
            }
            "next" => {
                let _ = app.emit("miotune-hotkey", "next");
            }
            "quit" => {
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
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
        });

    if let Some(icon) = app.default_window_icon() {
        tray_builder = tray_builder.icon(icon.clone());
    }
    tray_builder.build(app)?;

    // Register desktop auto-updater & process relaunch plugins
    app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
    app.handle().plugin(tauri_plugin_process::init())?;

    // Global Hotkeys (Media keys + Ctrl+Alt shortcuts for gaming without Alt+Tab)
    app.handle().plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(|app, shortcut, event| {
                if event.state() == ShortcutState::Pressed {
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
        // Ignore individual registration failure if another app already owns a key
        let _ = app.global_shortcut().register(sc);
    }

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .register_uri_scheme_protocol("miotune", |ctx, request| {
            let path = request.uri().path();
            let key = path.strip_prefix("/track/").unwrap_or("");
            let range_header = request
                .headers()
                .get(tauri::http::header::RANGE)
                .and_then(|v| v.to_str().ok());

            let state = ctx.app_handle().state::<AppState>();
            if let Some(slice) = state.cache.read_range(key, range_header) {
                let status = if slice.is_partial { 206 } else { 200 };
                let mut resp = tauri::http::Response::builder()
                    .status(status)
                    .header("Content-Type", slice.mime_type)
                    .header("Accept-Ranges", "bytes")
                    .header("Content-Length", slice.data.len().to_string())
                    .header("Access-Control-Allow-Origin", "*");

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
                    .body(b"Track not cached".to_vec())
                    .unwrap()
            }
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

            app.manage(AppState {
                provider: CompositeProvider::default(),
                cache: RollingCache::new(cache_dir, DEFAULT_CACHE_LIMIT_BYTES),
                store: LocalStore::new(data_dir),
            });

            #[cfg(desktop)]
            {
                let _ = setup_desktop_features(app);
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(desktop)]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let _ = window.hide();
                api.prevent_close();
            }
            #[cfg(not(desktop))]
            {
                let _ = (window, event);
            }
        })
        .invoke_handler(tauri::generate_handler![
            search_songs,
            get_audio_stream,
            get_related_tracks,
            prefetch_track,
            get_home_feed,
            import_playlist,
            list_playlists,
            delete_playlist,
            get_cache_stats,
            clear_cache,
            check_release_update,
            get_instances,
            set_instances
        ]);

    builder
        .run(tauri::generate_context!())
        .expect("error while running MioTune");
}

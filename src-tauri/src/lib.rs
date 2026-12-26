pub mod core;

use crate::core::piped::PipedClient;
use crate::core::{BitrateQuality, MusicProvider, StreamSelection, Track};
use tauri::State;

struct AppState {
    provider: PipedClient,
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
) -> Result<StreamSelection, String> {
    state
        .provider
        .get_audio_stream(&video_id, quality)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn get_instances(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    Ok(state.provider.get_instances().await)
}

#[tauri::command]
async fn set_instances(
    instances: Vec<String>,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    state
        .provider
        .set_instances(instances)
        .await
        .map_err(|err| err.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState {
            provider: PipedClient::default(),
        })
        .invoke_handler(tauri::generate_handler![
            search_songs,
            get_audio_stream,
            get_instances,
            set_instances
        ])
        .run(tauri::generate_context!())
        .expect("error while running MioTune");
}

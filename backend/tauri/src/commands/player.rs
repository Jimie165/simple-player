use crate::DbState;
use crate::modules::database::SongRepo;
use crate::modules::library::LyricsData;
use crate::modules::library::SongMetadata;
use crate::modules::player::automix_analyzer::AutoMixAnalyzerState;
use crate::modules::player::mix_clock::MixPlanInput;
use crate::modules::player::{AudioOutputInfo, AudioOutputState, AudioState, PlaybackSnapshot};
use crate::utils::path::normalize_db_path;
use std::path::Path;
use tauri::State;

#[tauri::command]
pub fn play_audio(
    state: State<'_, AudioState>,
    path: String,
    metadata: Option<SongMetadata>,
) -> Result<PlaybackSnapshot, String> {
    state.play_file(path, metadata)
}

#[tauri::command]
pub fn begin_audio_load(state: State<'_, AudioState>) -> u64 {
    state.begin_load_request()
}

#[tauri::command]
pub fn load_audio(
    state: State<'_, AudioState>,
    path: String,
    metadata: Option<SongMetadata>,
    request_id: Option<u64>,
) -> Result<PlaybackSnapshot, String> {
    state.load_file(path, metadata, request_id)
}

#[tauri::command]
pub fn pause_audio(state: State<'_, AudioState>) -> Result<PlaybackSnapshot, String> {
    state.pause()
}

#[tauri::command]
pub fn resume_audio(state: State<'_, AudioState>) -> Result<PlaybackSnapshot, String> {
    state.resume()
}

#[tauri::command]
pub fn seek_audio(state: State<'_, AudioState>, position: f32) -> Result<f32, String> {
    state.seek(position).map(|snapshot| snapshot.position)
}

#[tauri::command]
pub fn set_volume(state: State<'_, AudioState>, volume: f32) {
    state.set_volume(volume);
}

#[tauri::command]
pub fn set_reactive_background_enabled(state: State<'_, AudioState>, enabled: bool) {
    state.set_reactive_background_enabled(enabled);
}

#[tauri::command]
pub fn get_audio_position(state: State<'_, AudioState>) -> Result<f32, String> {
    state.get_position()
}

#[tauri::command]
pub fn get_playback_snapshot(state: State<'_, AudioState>) -> PlaybackSnapshot {
    state.get_snapshot()
}

#[tauri::command]
pub fn get_lyrics(db: State<'_, DbState>, path: String) -> Result<LyricsData, String> {
    let mut offset_ms = 0;
    if let Ok(conn) = db.0.lock() {
        let normalized_path = normalize_db_path(Path::new(&path));
        let db_song = match SongRepo::get_by_path(&conn, &path) {
            Ok(Some(song)) => Ok(Some(song)),
            Ok(None) => SongRepo::get_by_path(&conn, &normalized_path),
            Err(error) => Err(error),
        };
        if let Ok(Some(song)) = db_song {
            offset_ms = song.lyrics_offset_ms;
            if let Some(lyrics_text) = song.lyrics_text.as_deref()
                && !lyrics_text.trim().is_empty()
            {
                let mut lyrics = crate::modules::library::lyrics_from_text(lyrics_text);
                lyrics.offset_ms = offset_ms;
                return Ok(lyrics);
            }
        }
    }

    let mut lyrics = crate::modules::library::get_lyrics(&path)?;
    lyrics.offset_ms = offset_ms;
    Ok(lyrics)
}

#[tauri::command]
pub fn get_raw_lyrics(db: State<'_, DbState>, path: String) -> Result<Option<String>, String> {
    if let Ok(conn) = db.0.lock() {
        let normalized_path = normalize_db_path(Path::new(&path));
        let db_song = match SongRepo::get_by_path(&conn, &path) {
            Ok(Some(song)) => Ok(Some(song)),
            Ok(None) => SongRepo::get_by_path(&conn, &normalized_path),
            Err(error) => Err(error),
        };
        if let Ok(Some(song)) = db_song
            && let Some(lyrics_text) = song.lyrics_text.as_deref()
            && !lyrics_text.trim().is_empty()
        {
            return Ok(Some(lyrics_text.to_string()));
        }
    }

    crate::modules::library::get_raw_lyrics(&path)
}

#[tauri::command]
pub fn list_audio_outputs(state: State<'_, AudioState>) -> Result<Vec<AudioOutputInfo>, String> {
    state.list_outputs()
}

#[tauri::command]
pub fn get_audio_output(state: State<'_, AudioState>) -> AudioOutputState {
    state.get_output_state()
}

#[tauri::command]
pub fn set_audio_output(
    state: State<'_, AudioState>,
    device: Option<String>,
) -> Result<(), String> {
    state.set_output_preference(device)
}

#[tauri::command]
pub fn set_automix_enabled(state: State<'_, AudioState>, enabled: bool) {
    state.set_automix_enabled(enabled);
}

#[tauri::command]
pub fn queue_next_audio(
    state: State<'_, AudioState>,
    session_id: u64,
    token: String,
    path: Option<String>,
    metadata: Option<SongMetadata>,
) -> Result<bool, String> {
    state.queue_next(session_id, token, path, metadata)
}

#[tauri::command]
pub async fn set_automix_plan(
    app: tauri::AppHandle,
    session_id: u64,
    token: String,
    plan: MixPlanInput,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        app.state::<AudioState>()
            .set_automix_plan(session_id, token, plan)
    })
    .await
    .map_err(|e| format!("混音准备任务失败: {e}"))?
}

#[tauri::command]
pub fn confirm_audio_advance(state: State<'_, AudioState>, session_id: u64, token: String) -> bool {
    state.confirm_advance(session_id, token)
}

#[tauri::command]
pub async fn analyze_automix_track(
    app: tauri::AppHandle,
    _state: State<'_, AutoMixAnalyzerState>,
    path: String,
    duration: f64,
    role: String,
    request_id: u64,
    cache_only: bool,
) -> Result<Option<serde_json::Value>, String> {
    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let state = app_handle.state::<AutoMixAnalyzerState>();
        state.analyze_track(&app_handle, path, duration, role, request_id, cache_only)
    })
    .await
    .map_err(|e| format!("音频分析任务失败: {e}"))?
}

#[tauri::command]
pub async fn cancel_automix_analysis(
    state: State<'_, AutoMixAnalyzerState>,
    request_id: u64,
) -> Result<(), String> {
    state.cancel_analysis(request_id);
    Ok(())
}

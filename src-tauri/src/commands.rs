use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

use crate::cache::{CacheStats, shared_cache};
use crate::camera::manager::CameraCore;
use crate::camera::types::{CoreSnapshot, LogRecord};
use crate::db::{PersistedActivityEvent, PersistedNotificationItem};
use crate::media::{
    self, CapturePathStatus, CaptureSettings, DEFAULT_PAGE_LIMIT, ExportPhotosResult,
    MAX_PAGE_LIMIT, MovePhotosResult, SavedPhotoPage, SharedCaptureSettings,
};
use crate::os_compat::{self, SystemCompatibilityReport};
use crate::video::{
    SharedVirtualCameraController, VideoDiscoveryReport, VirtualCameraConfig, VirtualCameraStatus,
};

pub struct AppCameraState(pub Arc<CameraCore>);
pub struct AppCaptureSettingsState(pub SharedCaptureSettings);
pub struct AppVideoState(pub SharedVirtualCameraController);

#[tauri::command]
pub async fn get_camera_snapshot(state: State<'_, AppCameraState>) -> Result<CoreSnapshot, String> {
    Ok(state.0.snapshot())
}

#[tauri::command]
pub async fn discover_devices(state: State<'_, AppCameraState>) -> Result<CoreSnapshot, String> {
    Ok(state.0.discover_devices().await)
}

#[tauri::command]
pub async fn connect_camera(
    state: State<'_, AppCameraState>,
    device_id: Option<String>,
) -> Result<CoreSnapshot, String> {
    Ok(state.0.connect_camera(device_id).await)
}

#[tauri::command]
pub async fn disconnect_camera(state: State<'_, AppCameraState>) -> Result<CoreSnapshot, String> {
    Ok(state.0.disconnect_camera().await)
}

#[tauri::command]
pub async fn cancel_camera_operation(state: State<'_, AppCameraState>) -> Result<bool, String> {
    Ok(state.0.cancel_active_operation())
}

#[tauri::command]
pub async fn read_device_info(state: State<'_, AppCameraState>) -> Result<CoreSnapshot, String> {
    Ok(state.0.read_device_info().await)
}

#[tauri::command]
pub async fn trigger_shutter(state: State<'_, AppCameraState>) -> Result<(), String> {
    state.0.trigger_shutter().await
}

#[tauri::command]
pub async fn switch_backend(
    state: State<'_, AppCameraState>,
    backend_id: String,
) -> Result<CoreSnapshot, String> {
    Ok(state.0.switch_backend(&backend_id).await)
}

#[tauri::command]
pub async fn get_diagnostic_logs(
    state: State<'_, AppCameraState>,
) -> Result<Vec<LogRecord>, String> {
    Ok(state.0.diagnostic_logs())
}

#[tauri::command]
pub async fn clear_diagnostic_logs(
    state: State<'_, AppCameraState>,
) -> Result<Vec<LogRecord>, String> {
    state.0.clear_diagnostic_logs();
    Ok(state.0.diagnostic_logs())
}

#[tauri::command]
pub async fn list_saved_photos(
    settings_state: State<'_, AppCaptureSettingsState>,
    folder: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<SavedPhotoPage, String> {
    let root_dir = match folder.filter(|f| !f.trim().is_empty()) {
        Some(custom) => PathBuf::from(custom),
        None => {
            let guard = settings_state
                .0
                .read()
                .map_err(|_| "Capture settings lock poisoned".to_string())?;
            PathBuf::from(&guard.capture_dir)
        }
    };

    let effective_offset = offset.unwrap_or(0);
    let effective_limit = limit.unwrap_or(DEFAULT_PAGE_LIMIT).clamp(1, MAX_PAGE_LIMIT);

    tokio::task::spawn_blocking(move || {
        media::list_saved_photos_page(&root_dir, effective_offset, effective_limit)
    })
    .await
    .map_err(|e| format!("Media scan task failed: {}", e))?
}

#[tauri::command]
pub async fn save_media_metadata(
    settings_state: State<'_, AppCaptureSettingsState>,
    file_path: String,
    rating: u8,
    flagged: bool,
    rejected: Option<bool>,
    folder: Option<String>,
) -> Result<(), String> {
    let root_dir = {
        let guard = settings_state
            .0
            .read()
            .map_err(|_| "Capture settings lock poisoned".to_string())?;
        PathBuf::from(&guard.capture_dir)
    };
    let target = PathBuf::from(file_path);
    let is_rejected = rejected.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        media::save_media_metadata(&root_dir, &target, rating, flagged, is_rejected, folder)
    })
    .await
    .map_err(|e| format!("Save metadata task failed: {}", e))?
}

#[tauri::command]
pub async fn open_photo_folder(app: AppHandle, file_path: String) -> Result<(), String> {
    let path = PathBuf::from(&file_path);
    if !path.exists() {
        return Err(format!("File no longer exists on disk: {}", file_path));
    }
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|e| format!("Failed to reveal photo in folder: {}", e))
}

#[tauri::command]
pub async fn delete_saved_photo(
    settings_state: State<'_, AppCaptureSettingsState>,
    file_path: String,
    move_to_recycle_bin: Option<bool>,
) -> Result<(), String> {
    let root_dir = {
        let guard = settings_state
            .0
            .read()
            .map_err(|_| "Capture settings lock poisoned".to_string())?;
        PathBuf::from(&guard.capture_dir)
    };
    let target = PathBuf::from(file_path);
    let use_recycle_bin = move_to_recycle_bin.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        media::delete_saved_photo(&root_dir, &target, use_recycle_bin)
    })
    .await
    .map_err(|e| format!("Delete photo task failed: {}", e))?
}

#[tauri::command]
pub async fn get_cache_stats() -> Result<CacheStats, String> {
    Ok(shared_cache().stats())
}

#[tauri::command]
pub async fn clear_app_cache() -> Result<CacheStats, String> {
    let cache = shared_cache();
    cache.clear_all();
    Ok(cache.stats())
}

#[tauri::command]
pub async fn get_session_notes() -> Result<BTreeMap<String, String>, String> {
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.list_session_notes(),
        None => Ok(BTreeMap::new()),
    })
    .await
    .map_err(|e| format!("Load session notes task failed: {}", e))?
}

#[tauri::command]
pub async fn save_session_note(session_key: String, notes: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.save_session_note(&session_key, &notes),
        None => Ok(()),
    })
    .await
    .map_err(|e| format!("Save session note task failed: {}", e))?
}

#[tauri::command]
pub async fn get_app_preferences() -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        Ok(crate::db::shared_db().and_then(|db| db.get_setting("app_preferences")))
    })
    .await
    .map_err(|e| format!("Get app preferences task failed: {}", e))?
}

#[tauri::command]
pub async fn save_app_preferences(json: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.set_setting("app_preferences", &json),
        None => Ok(()),
    })
    .await
    .map_err(|e| format!("Save app preferences task failed: {}", e))?
}

#[tauri::command]
pub async fn list_activity_events(
    limit: Option<usize>,
) -> Result<Vec<PersistedActivityEvent>, String> {
    let lim = limit.unwrap_or(50);
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.list_activity_events(lim),
        None => Ok(Vec::new()),
    })
    .await
    .map_err(|e| format!("List activity events task failed: {}", e))?
}

#[tauri::command]
pub async fn append_activity_event(event: PersistedActivityEvent) -> Result<(), String> {
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.append_activity_event(&event),
        None => Ok(()),
    })
    .await
    .map_err(|e| format!("Append activity event task failed: {}", e))?
}

#[tauri::command]
pub async fn list_notifications(
    limit: Option<usize>,
) -> Result<Vec<PersistedNotificationItem>, String> {
    let lim = limit.unwrap_or(50);
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.list_notifications(lim),
        None => Ok(Vec::new()),
    })
    .await
    .map_err(|e| format!("List notifications task failed: {}", e))?
}

#[tauri::command]
pub async fn append_notification(item: PersistedNotificationItem) -> Result<(), String> {
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.append_notification(&item),
        None => Ok(()),
    })
    .await
    .map_err(|e| format!("Append notification task failed: {}", e))?
}

#[tauri::command]
pub async fn mark_all_notifications_read() -> Result<(), String> {
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.mark_all_notifications_read(),
        None => Ok(()),
    })
    .await
    .map_err(|e| format!("Mark notifications read task failed: {}", e))?
}

#[tauri::command]
pub async fn clear_notifications() -> Result<(), String> {
    tokio::task::spawn_blocking(move || match crate::db::shared_db() {
        Some(db) => db.clear_notifications(),
        None => Ok(()),
    })
    .await
    .map_err(|e| format!("Clear notifications task failed: {}", e))?
}

#[tauri::command]
pub async fn check_capture_path_status(
    settings_state: State<'_, AppCaptureSettingsState>,
) -> Result<CapturePathStatus, String> {
    let dir = {
        let guard = settings_state
            .0
            .read()
            .map_err(|_| "Capture settings lock poisoned".to_string())?;
        guard.effective_capture_dir()
    };
    tokio::task::spawn_blocking(move || media::check_capture_path_health(&dir))
        .await
        .map_err(|e| format!("Capture path check task failed: {}", e))
}

#[tauri::command]
pub async fn get_capture_settings(
    settings_state: State<'_, AppCaptureSettingsState>,
) -> Result<CaptureSettings, String> {
    let guard = settings_state
        .0
        .read()
        .map_err(|_| "Capture settings lock poisoned".to_string())?;
    Ok(guard.clone())
}

#[tauri::command]
pub async fn update_capture_settings(
    settings_state: State<'_, AppCaptureSettingsState>,
    settings: CaptureSettings,
) -> Result<CaptureSettings, String> {
    let saved = tokio::task::spawn_blocking(move || media::save_capture_settings(&settings))
        .await
        .map_err(|e| format!("Save capture settings task failed: {}", e))??;

    if let Ok(mut guard) = settings_state.0.write() {
        *guard = saved.clone();
    }
    Ok(saved)
}

#[tauri::command]
pub async fn open_capture_folder(
    app: AppHandle,
    settings_state: State<'_, AppCaptureSettingsState>,
) -> Result<(), String> {
    let dir = {
        let guard = settings_state
            .0
            .read()
            .map_err(|_| "Capture settings lock poisoned".to_string())?;
        guard.effective_capture_dir()
    };
    media::check_storage_ready(&dir, 0)?;
    app.opener()
        .open_path(dir.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| format!("Failed to open capture folder: {}", e))
}

#[tauri::command]
pub async fn pick_folder(
    title: Option<String>,
    initial_dir: Option<String>,
) -> Result<Option<String>, String> {
    let init_path = initial_dir
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    tokio::task::spawn_blocking(move || {
        media::pick_folder_dialog(title.as_deref(), init_path.as_deref())
    })
    .await
    .map_err(|e| format!("Folder picker task failed: {}", e))?
}

#[tauri::command]
pub async fn move_photos_to_folder(
    settings_state: State<'_, AppCaptureSettingsState>,
    file_paths: Vec<String>,
    folder_name: String,
) -> Result<MovePhotosResult, String> {
    let root_dir = {
        let guard = settings_state
            .0
            .read()
            .map_err(|_| "Capture settings lock poisoned".to_string())?;
        PathBuf::from(&guard.capture_dir)
    };
    tokio::task::spawn_blocking(move || {
        media::move_photos_to_folder(&root_dir, &file_paths, &folder_name)
    })
    .await
    .map_err(|e| format!("Move photos task failed: {}", e))?
}

#[tauri::command]
pub async fn export_selected_photos(
    app: AppHandle,
    settings_state: State<'_, AppCaptureSettingsState>,
    file_paths: Vec<String>,
    destination_dir: Option<String>,
    open_after_export: Option<bool>,
    criteria: Option<String>,
) -> Result<ExportPhotosResult, String> {
    let root_dir = {
        let guard = settings_state
            .0
            .read()
            .map_err(|_| "Capture settings lock poisoned".to_string())?;
        PathBuf::from(&guard.capture_dir)
    };
    let dest_opt = destination_dir
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let criteria_opt = criteria
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let result = tokio::task::spawn_blocking(move || {
        let effective_paths = if let Some(ref crit) = criteria_opt {
            let disk_paths = media::resolve_export_paths_for_criteria(&root_dir, crit)?;
            if disk_paths.is_empty() {
                file_paths
            } else {
                disk_paths
            }
        } else {
            file_paths
        };
        media::export_selected_photos(&root_dir, &effective_paths, dest_opt.as_deref())
    })
    .await
    .map_err(|e| format!("Export photos task failed: {}", e))??;

    if open_after_export.unwrap_or(true) && result.exported_count > 0 {
        let _ = app
            .opener()
            .open_path(&result.destination_dir, None::<&str>);
    }

    Ok(result)
}

#[tauri::command]
pub async fn list_video_capture_devices(
    video_state: State<'_, AppVideoState>,
) -> Result<VideoDiscoveryReport, String> {
    let controller = Arc::clone(&video_state.0);
    tokio::task::spawn_blocking(move || controller.discover())
        .await
        .map_err(|e| format!("Video device discovery task failed: {}", e))?
}

#[tauri::command]
pub async fn start_virtual_camera(
    video_state: State<'_, AppVideoState>,
    config: VirtualCameraConfig,
) -> Result<VirtualCameraStatus, String> {
    let controller = Arc::clone(&video_state.0);
    tokio::task::spawn_blocking(move || controller.start(config))
        .await
        .map_err(|e| format!("Start virtual camera task failed: {}", e))?
}

#[tauri::command]
pub async fn stop_virtual_camera(
    video_state: State<'_, AppVideoState>,
) -> Result<VirtualCameraStatus, String> {
    let controller = Arc::clone(&video_state.0);
    tokio::task::spawn_blocking(move || controller.stop())
        .await
        .map_err(|e| format!("Stop virtual camera task failed: {}", e))?
}

fn encode_query_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", byte));
            }
        }
    }
    out
}

/// Open (or focus) a dedicated borderless 16:9 Clean-Feed pop-out window for
/// instantaneous OBS Window Capture or Zoom/Discord Screen Share.
#[tauri::command]
pub async fn open_clean_feed_window(
    app: AppHandle,
    device_id: Option<String>,
    device_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    mirror: Option<bool>,
) -> Result<bool, String> {
    const LABEL: &str = "clean-feed";

    if let Some(existing) = app.get_webview_window(LABEL) {
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        return Ok(true);
    }

    let w = width.unwrap_or(1920);
    let h = height.unwrap_or(1080);
    let f = fps.unwrap_or(30);
    let m = if mirror.unwrap_or(false) { "1" } else { "0" };

    let mut query = format!("mode=cleanfeed&w={}&h={}&fps={}&mirror={}", w, h, f, m);
    if let Some(id) = device_id.filter(|s| !s.trim().is_empty()) {
        query.push_str("&deviceId=");
        query.push_str(&encode_query_component(&id));
    }
    if let Some(name) = device_name.filter(|s| !s.trim().is_empty()) {
        query.push_str("&name=");
        query.push_str(&encode_query_component(&name));
    }

    let url = format!("index.html?{}", query);
    let mut builder = WebviewWindowBuilder::new(&app, LABEL, WebviewUrl::App(url.into()))
        .title("TetherDesk Clean Feed")
        .inner_size(960.0, 540.0)
        .min_inner_size(480.0, 270.0)
        .decorations(false)
        .resizable(true);

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder
            .icon(icon)
            .map_err(|e| format!("Failed to assign Clean-Feed window icon: {}", e))?;
    }

    builder
        .build()
        .map_err(|e| format!("Failed to open Clean-Feed pop-out window: {}", e))?;

    Ok(true)
}

#[tauri::command]
pub async fn close_clean_feed_window(app: AppHandle) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window("clean-feed") {
        win.close()
            .map_err(|e| format!("Failed to close Clean-Feed window: {}", e))?;
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub async fn get_system_compatibility() -> Result<SystemCompatibilityReport, String> {
    tokio::task::spawn_blocking(os_compat::inspect_system_compatibility)
        .await
        .map_err(|e| format!("System compatibility check failed: {}", e))
}

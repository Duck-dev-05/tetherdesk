pub mod cache;
pub mod camera;
mod commands;
pub mod db;
pub mod media;
pub mod os_compat;
pub mod video;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::Emitter;
use tokio::sync::broadcast::error::RecvError;

use camera::backend::{BackendRegistry, HardwareCameraBackend, SimulatedCameraBackend};
use camera::manager::CameraCore;
use camera::types::{CoreEvent, CoreEventEnvelope, now_epoch_ms};
use commands::{AppCameraState, AppCaptureSettingsState, AppVideoState};
use media::{new_shared_capture_settings, spawn_capture_folder_watcher};
use video::new_shared_virtual_camera_controller;

pub const CORE_EVENT_CHANNEL: &str = "camera://core-event";
pub const MEDIA_LIBRARY_CHANGED_CHANNEL: &str = "media://library-changed";

/// Ensures only a single TetherDesk desktop process runs at a time on Windows so
/// duplicate app launches never contend over exclusive USB/PTP DSLR handles.
#[cfg(windows)]
struct SingleInstanceGuard(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn acquire_single_instance_or_focus_existing() -> Option<SingleInstanceGuard> {
    use std::ptr::null;
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };

    let mutex_name: Vec<u16> = "Local\\com.tetherdesk.app.single_instance\0"
        .encode_utf16()
        .collect();

    unsafe {
        let handle = CreateMutexW(null(), 0, mutex_name.as_ptr());
        if handle.is_null() {
            // Fail open if OS mutex creation unexpectedly fails so startup still succeeds.
            return Some(SingleInstanceGuard(handle));
        }

        if GetLastError() == ERROR_ALREADY_EXISTS {
            let title: Vec<u16> = "TetherDesk\0".encode_utf16().collect();
            let hwnd = FindWindowW(null(), title.as_ptr());
            if !hwnd.is_null() {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
            }
            let _ = windows_sys::Win32::Foundation::CloseHandle(handle);
            return None;
        }

        Some(SingleInstanceGuard(handle))
    }
}

/// Read persisted `app_preferences` from SQLite to determine whether automatic
/// startup USB camera discovery (`autoDiscoverOnStart`) is enabled (defaults to `true`).
fn should_auto_discover_on_start() -> bool {
    let Some(raw) = crate::db::shared_db().and_then(|db| db.get_setting("app_preferences")) else {
        return true;
    };
    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .and_then(|val| val.get("autoDiscoverOnStart").and_then(|v| v.as_bool()))
        .unwrap_or(true)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    let _single_instance_guard = match acquire_single_instance_or_focus_existing() {
        Some(guard) => guard,
        None => return,
    };
    let capture_settings = new_shared_capture_settings();
    let watcher_capture_settings = Arc::clone(&capture_settings);
    let watcher_stop_flag = Arc::new(AtomicBool::new(false));
    let watcher_stop_on_exit = Arc::clone(&watcher_stop_flag);
    let video_controller = new_shared_virtual_camera_controller();

    let mut registry = BackendRegistry::new();
    registry.register(Arc::new(HardwareCameraBackend::with_capture_settings(
        Arc::clone(&capture_settings),
    )));
    registry.register(Arc::new(SimulatedCameraBackend::new()));

    let core = CameraCore::new(registry, Some(HardwareCameraBackend::ID));
    let setup_core = Arc::clone(&core);
    let shutdown_core = Arc::clone(&core);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(AppCameraState(core))
        .manage(AppCaptureSettingsState(capture_settings))
        .manage(AppVideoState(video_controller))
        .setup(move |app| {
            let app_handle = app.handle().clone();
            let event_core = Arc::clone(&setup_core);
            let mut rx = event_core.subscribe();

            // Bridge canonical Core events to the frontend over `camera://core-event`.
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(envelope) => {
                            let _ = app_handle.emit(CORE_EVENT_CHANNEL, &envelope);
                        }
                        Err(RecvError::Lagged(skipped)) => {
                            let current_seq = event_core.snapshot().sequence;
                            let recovery = CoreEventEnvelope {
                                sequence: current_seq,
                                timestamp_ms: now_epoch_ms(),
                                event: CoreEvent::SnapshotRecoveryRequired {
                                    reason: format!(
                                        "Core event bridge lagged by {} event(s); snapshot recovery required.",
                                        skipped
                                    ),
                                },
                            };
                            let _ = app_handle.emit(CORE_EVENT_CHANNEL, &recovery);
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            // Initialize the active camera backend and perform an initial non-blocking scan
            // (when `autoDiscoverOnStart` is enabled in user preferences) so any camera
            // already plugged in at startup is immediately detected.
            let init_core = Arc::clone(&setup_core);
            tauri::async_runtime::spawn(async move {
                init_core.initialize().await;
                let should_scan = tokio::task::spawn_blocking(should_auto_discover_on_start)
                    .await
                    .unwrap_or(true);
                if should_scan {
                    init_core.discover_devices().await;
                }
            });

            // Watch the active capture directory for external Explorer add/rename/delete events
            // so the Media screen stays synchronized without clicking Refresh.
            let watcher_app_handle = app.handle().clone();
            spawn_capture_folder_watcher(
                watcher_capture_settings,
                watcher_stop_flag,
                move |event| {
                    let _ = watcher_app_handle.emit(MEDIA_LIBRARY_CHANGED_CHANNEL, &event);
                },
            );

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_camera_snapshot,
            commands::discover_devices,
            commands::connect_camera,
            commands::disconnect_camera,
            commands::cancel_camera_operation,
            commands::read_device_info,
            commands::trigger_shutter,
            commands::switch_backend,
            commands::get_diagnostic_logs,
            commands::clear_diagnostic_logs,
            commands::list_saved_photos,
            commands::save_media_metadata,
            commands::open_photo_folder,
            commands::delete_saved_photo,
            commands::get_cache_stats,
            commands::clear_app_cache,
            commands::get_session_notes,
            commands::save_session_note,
            commands::get_app_preferences,
            commands::save_app_preferences,
            commands::list_activity_events,
            commands::append_activity_event,
            commands::list_notifications,
            commands::append_notification,
            commands::mark_all_notifications_read,
            commands::clear_notifications,
            commands::get_capture_settings,
            commands::check_capture_path_status,
            commands::update_capture_settings,
            commands::open_capture_folder,
            commands::pick_folder,
            commands::move_photos_to_folder,
            commands::export_selected_photos,
            commands::list_video_capture_devices,
            commands::start_virtual_camera,
            commands::stop_virtual_camera,
            commands::open_clean_feed_window,
            commands::close_clean_feed_window,
            commands::get_system_compatibility,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(move |_app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            watcher_stop_on_exit.store(true, Ordering::Relaxed);
            tauri::async_runtime::block_on(shutdown_core.shutdown());
        }
    });
}

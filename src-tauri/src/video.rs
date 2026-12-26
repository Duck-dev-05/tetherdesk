//! Windows Media Foundation UVC / HDMI capture device discovery
//! and Virtual Camera output sink status/lifecycle management.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::camera::types::now_epoch_ms;

/// A connected Windows UVC / HDMI video capture device discovered via Media Foundation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoCaptureDevice {
    pub id: String,
    pub name: String,
    pub symbolic_link: Option<String>,
    pub is_capture_card: bool,
    pub is_virtual_camera: bool,
    pub backend: String,
}

/// Requested output parameters when starting the Virtual Camera pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualCameraConfig {
    pub source_device_id: Option<String>,
    pub source_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub mirror: bool,
    pub clean_feed: bool,
}

/// Authoritative status of the Windows Virtual Camera output sink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualCameraStatus {
    pub active: bool,
    pub sink_available: bool,
    pub sink_name: Option<String>,
    #[serde(default)]
    pub native_vcam_api_available: bool,
    pub active_source_name: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub started_at_ms: Option<u64>,
    pub detail: String,
}

/// Combined response returned by `list_video_capture_devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoDiscoveryReport {
    pub devices: Vec<VideoCaptureDevice>,
    pub virtual_camera: VirtualCameraStatus,
}

/// Managed runtime state for the Virtual Camera output controller.
pub struct VirtualCameraController {
    state: Mutex<VirtualCameraStatus>,
}

pub type SharedVirtualCameraController = Arc<VirtualCameraController>;

impl VirtualCameraController {
    pub fn new() -> Self {
        let native_api = is_native_mf_virtual_camera_supported();
        Self {
            state: Mutex::new(VirtualCameraStatus {
                active: false,
                sink_available: false,
                sink_name: None,
                native_vcam_api_available: native_api,
                active_source_name: None,
                width: None,
                height: None,
                fps: None,
                started_at_ms: None,
                detail: "Virtual camera output is on standby.".to_string(),
            }),
        }
    }

    pub fn discover(&self) -> Result<VideoDiscoveryReport, String> {
        let all_devices = enumerate_video_capture_devices()?;
        let detected_sink = detect_virtual_camera_sink(&all_devices);
        let native_api = is_native_mf_virtual_camera_supported();

        let input_devices: Vec<VideoCaptureDevice> = all_devices
            .into_iter()
            .filter(|d| !d.is_virtual_camera)
            .collect();

        let status = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| "Virtual camera state lock poisoned".to_string())?;
            guard.sink_available = detected_sink.is_some();
            guard.sink_name = detected_sink.clone();
            guard.native_vcam_api_available = native_api;
            if !guard.active {
                guard.detail = match &detected_sink {
                    Some(name) => format!(
                        "{} detected. Start Virtual Camera or Pop-Out Clean Feed for Zoom, Discord, Meet, and OBS.",
                        name
                    ),
                    None if native_api => "Windows Media Foundation Virtual Camera API detected. Use Pop-Out Clean Feed for instant 16:9 OBS/Zoom capture, or install OBS Virtual Camera for a system-wide virtual webcam.".to_string(),
                    None => "No Windows Virtual Camera driver detected (such as OBS Virtual Camera). Live HDMI preview and Pop-Out Clean Feed work directly.".to_string(),
                };
            }
            guard.clone()
        };

        Ok(VideoDiscoveryReport {
            devices: input_devices,
            virtual_camera: status,
        })
    }

    #[cfg(test)]
    pub fn status(&self) -> Result<VirtualCameraStatus, String> {
        let guard = self
            .state
            .lock()
            .map_err(|_| "Virtual camera state lock poisoned".to_string())?;
        Ok(guard.clone())
    }

    pub fn start(&self, config: VirtualCameraConfig) -> Result<VirtualCameraStatus, String> {
        let all_devices = enumerate_video_capture_devices().unwrap_or_default();
        let detected_sink = detect_virtual_camera_sink(&all_devices);

        let mut guard = self
            .state
            .lock()
            .map_err(|_| "Virtual camera state lock poisoned".to_string())?;

        guard.active = true;
        guard.sink_available = detected_sink.is_some();
        guard.sink_name = detected_sink.clone();
        guard.active_source_name = Some(config.source_name.clone());
        guard.width = Some(config.width);
        guard.height = Some(config.height);
        guard.fps = Some(config.fps);
        guard.started_at_ms = Some(now_epoch_ms());
        guard.detail = match detected_sink {
            Some(name) => format!(
                "Clean feed active ({}×{} @ {} fps) · Select '{}' in Zoom, Discord, Meet, or OBS.",
                config.width, config.height, config.fps, name
            ),
            None => format!(
                "Clean feed active ({}×{} @ {} fps) · Ready for OBS Window Capture or Virtual Camera bridge.",
                config.width, config.height, config.fps
            ),
        };
        Ok(guard.clone())
    }

    pub fn stop(&self) -> Result<VirtualCameraStatus, String> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "Virtual camera state lock poisoned".to_string())?;

        guard.active = false;
        guard.active_source_name = None;
        guard.started_at_ms = None;
        guard.detail = match &guard.sink_name {
            Some(name) => format!("Virtual camera stopped. '{}' is on standby.", name),
            None => "Virtual camera output stopped.".to_string(),
        };
        Ok(guard.clone())
    }
}

impl Default for VirtualCameraController {
    fn default() -> Self {
        Self::new()
    }
}

pub fn new_shared_virtual_camera_controller() -> SharedVirtualCameraController {
    Arc::new(VirtualCameraController::new())
}

/// Probe whether Windows 11 / Windows 10 21H2+ exposes `MFCreateVirtualCamera`
/// in `mfsensorgroup.dll`.
#[cfg(windows)]
pub fn is_native_mf_virtual_camera_supported() -> bool {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    let dll_name: Vec<u16> = "mfsensorgroup.dll\0".encode_utf16().collect();
    let module = unsafe { LoadLibraryW(dll_name.as_ptr()) };
    if module.is_null() {
        return false;
    }
    let symbol = b"MFCreateVirtualCamera\0";
    let proc = unsafe { GetProcAddress(module, symbol.as_ptr()) };
    unsafe {
        FreeLibrary(module);
    }
    proc.is_some()
}

#[cfg(not(windows))]
pub fn is_native_mf_virtual_camera_supported() -> bool {
    false
}

fn classify_device_name(name: &str) -> (bool, bool) {
    let lower = name.to_ascii_lowercase();
    let is_virtual = lower.contains("obs virtual camera")
        || lower.contains("virtual camera")
        || lower.contains("virtual cam")
        || lower.contains("unity video capture")
        || lower.contains("snap camera")
        || lower.contains("manycam")
        || lower.contains("ndi video")
        || lower.contains("droidcam")
        || lower.contains("epoccam");

    let is_capture_card = !is_virtual
        && (lower.contains("cam link")
            || lower.contains("elgato")
            || lower.contains("hdmi")
            || lower.contains("capture")
            || lower.contains("usb video")
            || lower.contains("usb3")
            || lower.contains("avermedia")
            || lower.contains("magewell")
            || lower.contains("blackmagic")
            || lower.contains("atem")
            || lower.contains("ugreen")
            || lower.contains("mirabox")
            || lower.contains("ezcap"));

    (is_capture_card, is_virtual)
}

fn detect_virtual_camera_sink(devices: &[VideoCaptureDevice]) -> Option<String> {
    if let Some(obs) = devices
        .iter()
        .find(|d| d.name.to_ascii_lowercase().contains("obs virtual camera"))
    {
        return Some(obs.name.clone());
    }
    devices
        .iter()
        .find(|d| d.is_virtual_camera)
        .map(|d| d.name.clone())
}

/// Enumerate connected Windows video capture devices using Windows Media Foundation
/// (`MFCreateAttributes` + `MFEnumDeviceSources`).
///
/// Dynamically loads `mfplat.dll` and `mf.dll` at runtime so `tetherdesk.exe` never fails
/// to start on Windows 10/11 "N" or "KN" editions where the Media Feature Pack is absent.
#[cfg(windows)]
pub fn enumerate_video_capture_devices() -> Result<Vec<VideoCaptureDevice>, String> {
    use std::ffi::c_void;
    use windows::Win32::Media::MediaFoundation::{
        IMFActivate, IMFAttributes, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_VERSION, MFSTARTUP_NOSOCKET,
    };
    use windows::Win32::System::Com::{
        COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::core::{HRESULT, Interface};
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    type MfStartupFn = unsafe extern "system" fn(u32, u32) -> HRESULT;
    type MfShutdownFn = unsafe extern "system" fn() -> HRESULT;
    type MfCreateAttributesFn =
        unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
    type MfEnumDeviceSourcesFn = unsafe extern "system" fn(
        *mut c_void,
        *mut *mut Option<IMFActivate>,
        *mut u32,
    ) -> HRESULT;

    struct LoadedLibrary(*mut c_void);
    impl Drop for LoadedLibrary {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    FreeLibrary(self.0);
                }
            }
        }
    }

    let mfplat_name: Vec<u16> = "mfplat.dll\0".encode_utf16().collect();
    let mf_name: Vec<u16> = "mf.dll\0".encode_utf16().collect();
    let mfplat_mod = unsafe { LoadLibraryW(mfplat_name.as_ptr()) };
    let _mfplat_guard = LoadedLibrary(mfplat_mod);
    let mf_mod = unsafe { LoadLibraryW(mf_name.as_ptr()) };
    let _mf_guard_lib = LoadedLibrary(mf_mod);

    if mfplat_mod.is_null() || mf_mod.is_null() {
        return Err(
            "Windows Media Foundation (mfplat.dll / mf.dll) is not installed on this Windows edition. If you are using Windows 10/11 N or KN, install the free 'Media Feature Pack' under Windows Settings → Optional features and restart Windows."
                .to_string(),
        );
    }

    let (Some(raw_startup), Some(raw_shutdown), Some(raw_create_attrs), Some(raw_enum_sources)) = (
        unsafe { GetProcAddress(mfplat_mod, c"MFStartup".as_ptr().cast()) },
        unsafe { GetProcAddress(mfplat_mod, c"MFShutdown".as_ptr().cast()) },
        unsafe { GetProcAddress(mfplat_mod, c"MFCreateAttributes".as_ptr().cast()) },
        unsafe { GetProcAddress(mf_mod, c"MFEnumDeviceSources".as_ptr().cast()) },
    ) else {
        return Err(
            "Windows Media Foundation entry points could not be resolved on this Windows build."
                .to_string(),
        );
    };

    let mf_startup: MfStartupFn = unsafe { std::mem::transmute(raw_startup) };
    let mf_shutdown: MfShutdownFn = unsafe { std::mem::transmute(raw_shutdown) };
    let mf_create_attributes: MfCreateAttributesFn =
        unsafe { std::mem::transmute(raw_create_attrs) };
    let mf_enum_device_sources: MfEnumDeviceSourcesFn =
        unsafe { std::mem::transmute(raw_enum_sources) };

    struct ComCleanup(bool);
    impl Drop for ComCleanup {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct MfCleanup(MfShutdownFn);
    impl Drop for MfCleanup {
        fn drop(&mut self) {
            unsafe {
                let _ = (self.0)();
            }
        }
    }

    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com_guard = ComCleanup(com_hr.is_ok());

    unsafe {
        mf_startup(MF_VERSION, MFSTARTUP_NOSOCKET)
            .ok()
            .map_err(|e| format!("Windows Media Foundation startup failed: {}", e))?;
    }
    let _mf_guard = MfCleanup(mf_shutdown);

    let mut attrs: Option<IMFAttributes> = None;
    unsafe {
        mf_create_attributes(&mut attrs, 1)
            .ok()
            .map_err(|e| format!("MFCreateAttributes failed: {}", e))?;
    }
    let attrs = attrs.ok_or_else(|| "MFCreateAttributes returned null".to_string())?;

    unsafe {
        attrs
            .SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            )
            .map_err(|e| format!("SetGUID(VIDCAP) failed: {}", e))?;
    }

    let mut devices_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count: u32 = 0;

    unsafe {
        mf_enum_device_sources(attrs.as_raw(), &mut devices_ptr, &mut count)
            .ok()
            .map_err(|e| format!("MFEnumDeviceSources failed: {}", e))?;
    }

    let mut result = Vec::new();
    if count > 0 && !devices_ptr.is_null() {
        let slice = unsafe { std::slice::from_raw_parts(devices_ptr, count as usize) };
        for (idx, activate_opt) in slice.iter().enumerate() {
            let Some(activate) = activate_opt else {
                continue;
            };

            let friendly_name = read_mf_allocated_string(activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
                .unwrap_or_else(|| format!("Video Capture Device {}", idx + 1));
            let symbolic_link =
                read_mf_allocated_string(activate, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK);

            let (is_capture_card, is_virtual_camera) = classify_device_name(&friendly_name);
            let id = symbolic_link
                .clone()
                .unwrap_or_else(|| format!("mf:vidcap:{}:{}", idx, friendly_name));

            result.push(VideoCaptureDevice {
                id,
                name: friendly_name,
                symbolic_link,
                is_capture_card,
                is_virtual_camera,
                backend: "Windows Media Foundation".to_string(),
            });
        }

        // Release each IMFActivate COM reference and free the returned array.
        for item in unsafe { std::slice::from_raw_parts_mut(devices_ptr, count as usize) } {
            *item = None;
        }
        unsafe {
            CoTaskMemFree(Some(devices_ptr as *const c_void));
        }
    }

    // Prioritize dedicated HDMI capture cards first in the list.
    result.sort_by(|a, b| {
        b.is_capture_card
            .cmp(&a.is_capture_card)
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(result)
}

#[cfg(windows)]
fn read_mf_allocated_string(
    activate: &windows::Win32::Media::MediaFoundation::IMFActivate,
    key: &windows::core::GUID,
) -> Option<String> {
    use std::ffi::c_void;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::core::PWSTR;

    let mut raw = PWSTR::null();
    let mut len: u32 = 0;
    let res = unsafe { activate.GetAllocatedString(key, &mut raw, &mut len) };
    if res.is_err() || raw.is_null() {
        return None;
    }
    let parsed = unsafe { raw.to_string().ok() };
    unsafe {
        CoTaskMemFree(Some(raw.0 as *const c_void));
    }
    parsed.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

#[cfg(not(windows))]
pub fn enumerate_video_capture_devices() -> Result<Vec<VideoCaptureDevice>, String> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_hdmi_capture_cards_and_virtual_cameras() {
        assert_eq!(classify_device_name("Cam Link 4K"), (true, false));
        assert_eq!(classify_device_name("USB Video"), (true, false));
        assert_eq!(classify_device_name("OBS Virtual Camera"), (false, true));
        assert_eq!(classify_device_name("Integrated Webcam"), (false, false));
    }

    #[test]
    fn virtual_camera_controller_start_stop_lifecycle() {
        let controller = VirtualCameraController::new();
        let initial = controller.status().unwrap();
        assert!(!initial.active);

        let started = controller
            .start(VirtualCameraConfig {
                source_device_id: Some("mf:test".to_string()),
                source_name: "Cam Link 4K".to_string(),
                width: 1920,
                height: 1080,
                fps: 30,
                mirror: false,
                clean_feed: true,
            })
            .unwrap();
        assert!(started.active);
        assert_eq!(started.active_source_name.as_deref(), Some("Cam Link 4K"));
        assert_eq!(started.width, Some(1920));
        assert_eq!(started.height, Some(1080));

        let stopped = controller.stop().unwrap();
        assert!(!stopped.active);
        assert!(stopped.active_source_name.is_none());
    }
}

#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;
use std::time::Duration;

use super::types::{CameraCompatibility, CameraDevice, CameraError, TransportDiagnostics};

/// Nikon Corporation official USB Vendor ID
pub const NIKON_VENDOR_ID: u16 = 0x04B0;
/// Canon Inc. official USB Vendor ID
pub const CANON_VENDOR_ID: u16 = 0x04A9;
/// Sony Corporation official USB Vendor ID
pub const SONY_VENDOR_ID: u16 = 0x054C;

/// Nikon D5000 USB Product ID (PTP / MTP mode)
pub const NIKON_D5000_PRODUCT_ID: u16 = 0x0423;

/// USB Still Image Capture class code (PTP / MTP)
pub const USB_CLASS_STILL_IMAGE: u8 = 0x06;

/// Supported camera model profile matched by exact USB VID/PID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraModelProfile {
    pub vendor_id: u16,
    pub product_id: u16,
    pub manufacturer: &'static str,
    pub model_name: &'static str,
    pub profile_id: &'static str,
    pub hardware_verified: bool,
}

/// Verified & PTP-compatible camera model registry.
pub const SUPPORTED_CAMERA_PROFILES: &[CameraModelProfile] = &[
    // Nikon DSLR profiles
    CameraModelProfile {
        vendor_id: NIKON_VENDOR_ID,
        product_id: NIKON_D5000_PRODUCT_ID,
        manufacturer: "Nikon Corporation",
        model_name: "Nikon D5000",
        profile_id: "nikon-d5000",
        hardware_verified: true,
    },
    CameraModelProfile {
        vendor_id: NIKON_VENDOR_ID,
        product_id: 0x0427,
        manufacturer: "Nikon Corporation",
        model_name: "Nikon D3100",
        profile_id: "nikon-d3100",
        hardware_verified: false,
    },
    CameraModelProfile {
        vendor_id: NIKON_VENDOR_ID,
        product_id: 0x042C,
        manufacturer: "Nikon Corporation",
        model_name: "Nikon D3200",
        profile_id: "nikon-d3200",
        hardware_verified: false,
    },
    CameraModelProfile {
        vendor_id: NIKON_VENDOR_ID,
        product_id: 0x0429,
        manufacturer: "Nikon Corporation",
        model_name: "Nikon D5100",
        profile_id: "nikon-d5100",
        hardware_verified: false,
    },
    CameraModelProfile {
        vendor_id: NIKON_VENDOR_ID,
        product_id: 0x042F,
        manufacturer: "Nikon Corporation",
        model_name: "Nikon D5200",
        profile_id: "nikon-d5200",
        hardware_verified: false,
    },
    CameraModelProfile {
        vendor_id: NIKON_VENDOR_ID,
        product_id: 0x0428,
        manufacturer: "Nikon Corporation",
        model_name: "Nikon D7000",
        profile_id: "nikon-d7000",
        hardware_verified: false,
    },
    CameraModelProfile {
        vendor_id: NIKON_VENDOR_ID,
        product_id: 0x0437,
        manufacturer: "Nikon Corporation",
        model_name: "Nikon D750",
        profile_id: "nikon-d750",
        hardware_verified: false,
    },
    // Canon EOS PTP profiles
    CameraModelProfile {
        vendor_id: CANON_VENDOR_ID,
        product_id: 0x32B4,
        manufacturer: "Canon Inc.",
        model_name: "Canon EOS 80D",
        profile_id: "canon-eos-80d",
        hardware_verified: false,
    },
    CameraModelProfile {
        vendor_id: CANON_VENDOR_ID,
        product_id: 0x32D2,
        manufacturer: "Canon Inc.",
        model_name: "Canon EOS R",
        profile_id: "canon-eos-r",
        hardware_verified: false,
    },
    // Sony Alpha PTP/MTP profiles
    CameraModelProfile {
        vendor_id: SONY_VENDOR_ID,
        product_id: 0x0C38,
        manufacturer: "Sony Corporation",
        model_name: "Sony Alpha a7 III",
        profile_id: "sony-a7iii",
        hardware_verified: false,
    },
    CameraModelProfile {
        vendor_id: SONY_VENDOR_ID,
        product_id: 0x0D6A,
        manufacturer: "Sony Corporation",
        model_name: "Sony Alpha a7 IV",
        profile_id: "sony-a7iv",
        hardware_verified: false,
    },
];

pub fn lookup_camera_profile(vid: u16, pid: u16) -> Option<&'static CameraModelProfile> {
    SUPPORTED_CAMERA_PROFILES
        .iter()
        .find(|p| p.vendor_id == vid && p.product_id == pid)
}

/// Known camera manufacturer USB Vendor IDs used solely to distinguish positively
/// identified unsupported cameras from generic unknown imaging devices.
fn known_camera_vendor_name(vid: u16) -> Option<&'static str> {
    match vid {
        NIKON_VENDOR_ID => Some("Nikon Corporation"),
        0x04A9 => Some("Canon Inc."),
        0x054C => Some("Sony Corporation"),
        0x04CB => Some("FUJIFILM Corporation"),
        0x07B4 => Some("Olympus / OM Digital"),
        0x04DA => Some("Panasonic Corporation"),
        0x0A17 => Some("Pentax / Ricoh"),
        0x1A98 => Some("Leica Camera AG"),
        _ => None,
    }
}

/// Build a stable device identity using serial number when available, or USB bus/address
/// fallback when a device does not expose a serial number.
pub fn build_usb_device_id(
    bus_number: u8,
    device_address: u8,
    vid: u16,
    pid: u16,
    serial_number: Option<&str>,
) -> String {
    if let Some(serial) = serial_number.map(str::trim).filter(|s| !s.is_empty()) {
        format!("usb:{:04X}:{:04X}:sn:{}", vid, pid, serial)
    } else {
        format!(
            "usb:{:03}:{:03}:{:04X}:{:04X}",
            bus_number, device_address, vid, pid
        )
    }
}

/// Identify and classify a USB device from its VID/PID, Still Image class presence,
/// and optional USB descriptor strings.
///
/// Classification rules:
/// - Nikon D5000 (`0x04B0:0x0423`) -> `Supported`
/// - Other positively identified camera vendor (with Still Image class or Nikon VID) -> `Unsupported`
/// - Other USB Still Image class (`0x06`) device -> `Unknown`
/// - All other USB devices (keyboards, hubs, mice, storage, etc.) -> `None` (ignored)
///
/// Never invents model details when not confirmed. USB-specific identifiers remain
/// isolated inside `TransportDiagnostics`.
#[allow(clippy::too_many_arguments)]
pub fn classify_usb_device(
    bus_number: u8,
    device_address: u8,
    vid: u16,
    pid: u16,
    has_still_image_interface: bool,
    usb_manufacturer: Option<String>,
    usb_product: Option<String>,
    usb_serial: Option<String>,
) -> Option<CameraDevice> {
    let known_vendor = known_camera_vendor_name(vid);
    let is_nikon = vid == NIKON_VENDOR_ID;
    let matched_profile = lookup_camera_profile(vid, pid);

    // Non-camera USB device filter: ignore unless it is Nikon VID or exposes Still Image class 0x06.
    if !is_nikon && !has_still_image_interface {
        return None;
    }

    let cleaned_serial = usb_serial
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let manufacturer = usb_manufacturer.or_else(|| known_vendor.map(ToString::to_string));

    let (compatibility, compatibility_reason, model, display_name, identification_status) =
        if let Some(profile) = matched_profile {
            let model_name = usb_product.or_else(|| Some(profile.model_name.to_string()));
            let display = model_name
                .clone()
                .unwrap_or_else(|| profile.model_name.to_string());
            let reason = if profile.hardware_verified {
                format!("Supported target camera ({}).", profile.model_name)
            } else {
                format!(
                    "Supported PTP/WPD profile ({}). Capabilities are verified from live camera session.",
                    profile.model_name
                )
            };
            (
                CameraCompatibility::Supported,
                Some(reason),
                model_name,
                display,
                format!("Identified as {} (USB)", profile.model_name),
            )
        } else if let Some(vendor_label) = known_vendor {
            let display = usb_product
                .clone()
                .unwrap_or_else(|| format!("Unsupported {} Camera", vendor_label));
            let reason = format!(
                "{} (0x{:04X}:0x{:04X}) does not have a verified compatibility profile in this version of TetherDesk.",
                display, vid, pid
            );
            (
                CameraCompatibility::Unsupported,
                Some(reason),
                usb_product,
                display,
                format!("Identified as unsupported camera ({})", vendor_label),
            )
        } else {
            let display = usb_product
                .clone()
                .unwrap_or_else(|| format!("Unknown Imaging Device (0x{:04X}:0x{:04X})", vid, pid));
            let reason = "USB Still Image device detected, but TetherDesk could not positively identify the camera model.".to_string();
            (
                CameraCompatibility::Unknown,
                Some(reason),
                usb_product,
                display,
                "Unidentified USB imaging device".to_string(),
            )
        };

    let mut metadata = BTreeMap::new();
    metadata.insert("busNumber".to_string(), bus_number.to_string());
    metadata.insert("deviceAddress".to_string(), device_address.to_string());
    metadata.insert("vendorId".to_string(), format!("0x{:04X}", vid));
    metadata.insert("productId".to_string(), format!("0x{:04X}", pid));
    metadata.insert(
        "hasStillImageInterface".to_string(),
        has_still_image_interface.to_string(),
    );
    metadata.insert(
        "hasSerialNumber".to_string(),
        cleaned_serial.is_some().to_string(),
    );
    metadata.insert("identified".to_string(), matched_profile.is_some().to_string());
    metadata.insert(
        "isTargetModel".to_string(),
        matched_profile.is_some().to_string(),
    );
    if let Some(profile) = matched_profile {
        metadata.insert("profileId".to_string(), profile.profile_id.to_string());
        metadata.insert(
            "verificationTier".to_string(),
            if profile.hardware_verified {
                "hardware-verified"
            } else {
                "ptp-profile"
            }
            .to_string(),
        );
    }

    let id = build_usb_device_id(
        bus_number,
        device_address,
        vid,
        pid,
        cleaned_serial.as_deref(),
    );

    Some(CameraDevice {
        id,
        display_name,
        manufacturer,
        model,
        serial_number: cleaned_serial,
        connection_interface: "USB".to_string(),
        identification_status,
        compatibility,
        compatibility_reason,
        transport_diagnostics: Some(TransportDiagnostics {
            transport_kind: "usb".to_string(),
            endpoint_summary: Some(format!(
                "Bus {}, Addr {} (0x{:04X}:0x{:04X})",
                bus_number, device_address, vid, pid
            )),
            metadata,
        }),
    })
}

/// Backwards-compatible wrapper for Nikon/USB identification tests.
pub fn identify_usb_device(
    bus_number: u8,
    device_address: u8,
    vid: u16,
    pid: u16,
    usb_manufacturer: Option<String>,
    usb_product: Option<String>,
) -> Option<CameraDevice> {
    classify_usb_device(
        bus_number,
        device_address,
        vid,
        pid,
        false,
        usb_manufacturer,
        usb_product,
        None,
    )
}

/// Extract USB bus and address from Engine-populated transport diagnostics.
pub fn extract_usb_bus_address(device: &CameraDevice) -> Option<(u8, u8)> {
    let diag = device.transport_diagnostics.as_ref()?;
    let bus = diag.metadata.get("busNumber")?.parse::<u8>().ok()?;
    let addr = diag.metadata.get("deviceAddress")?.parse::<u8>().ok()?;
    Some((bus, addr))
}

fn device_has_still_image_interface<T: rusb::UsbContext>(device: &rusb::Device<T>) -> bool {
    let Ok(config) = device.active_config_descriptor() else {
        return false;
    };
    for interface in config.interfaces() {
        for iface_desc in interface.descriptors() {
            if iface_desc.class_code() == USB_CLASS_STILL_IMAGE {
                return true;
            }
        }
    }
    false
}

/// Enumerate USB devices via rusb and return all relevant detected camera / imaging devices
/// with explicit compatibility classifications. Non-camera USB devices are excluded.
pub fn enumerate_usb_cameras() -> Result<Vec<CameraDevice>, CameraError> {
    let devices = rusb::devices().map_err(|err| {
        CameraError::backend(
            "USB_ENUMERATION_FAILED",
            "Unable to scan USB ports",
            "TetherDesk could not access the system USB controller to look for cameras.",
            true,
            "Check that your USB cable is firmly connected and try refreshing the device list.",
            Some(format!("rusb::devices() error: {}", err)),
        )
    })?;

    let mut found = Vec::new();
    for device in devices.iter() {
        let Ok(desc) = device.device_descriptor() else {
            continue;
        };

        let vid = desc.vendor_id();
        let pid = desc.product_id();
        let has_still_image = device_has_still_image_interface(&device);

        // Skip non-camera USB devices before opening any handle.
        if vid != NIKON_VENDOR_ID && !has_still_image {
            continue;
        }

        // Safely attempt to read USB string descriptors without resetting hardware.
        let (usb_manufacturer, usb_product, usb_serial) = match device.open() {
            Ok(handle) => {
                let timeout = Duration::from_millis(250);
                let languages = handle.read_languages(timeout).ok();
                let lang = languages.and_then(|l| l.first().copied());
                match lang {
                    Some(language) => {
                        let mfg = handle
                            .read_manufacturer_string(language, &desc, timeout)
                            .ok()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                        let prod = handle
                            .read_product_string(language, &desc, timeout)
                            .ok()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                        let serial = handle
                            .read_serial_number_string(language, &desc, timeout)
                            .ok()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                        (mfg, prod, serial)
                    }
                    None => (None, None, None),
                }
            }
            Err(_) => (None, None, None),
        };

        if let Some(classified) = classify_usb_device(
            device.bus_number(),
            device.address(),
            vid,
            pid,
            has_still_image,
            usb_manufacturer,
            usb_product,
            usb_serial,
        ) {
            found.push(classified);
        }
    }

    Ok(found)
}

/// Inspect whether the USB device exposes a Still Image Capture (PTP, class 0x06) interface.
pub fn check_ptp_interface_available(bus_number: u8, device_address: u8) -> Result<bool, String> {
    let devices = rusb::devices().map_err(|e| format!("USB enumeration error: {}", e))?;
    for device in devices.iter() {
        if device.bus_number() == bus_number && device.address() == device_address {
            let config = device
                .active_config_descriptor()
                .map_err(|e| format!("Could not read USB configuration descriptor: {}", e))?;

            for interface in config.interfaces() {
                for iface_desc in interface.descriptors() {
                    // USB Still Image Capture class = 0x06, subclass 0x01, protocol 0x01 (PTP)
                    if iface_desc.class_code() == 0x06 {
                        return Ok(true);
                    }
                }
            }
            return Ok(false);
        }
    }
    Err("USB device is no longer present on the bus.".to_string())
}

// ---------------------------------------------------------------------------
// Windows-Native Event-Driven USB Hot-Plug Monitor (WM_DEVICECHANGE)
// ---------------------------------------------------------------------------

/// Low-level USB bus arrival/removal notification emitted by the OS monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbHotplugEvent {
    Arrived,
    Removed,
}

#[cfg(windows)]
mod win_hotplug {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, null_mut};
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_DEVICEINTERFACE,
        DEV_BROADCAST_DEVICEINTERFACE_W, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW,
        DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, HDEVNOTIFY,
        HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
        RegisterDeviceNotificationW, SetWindowLongPtrW, TranslateMessage,
        UnregisterDeviceNotification, WM_CLOSE, WM_DESTROY, WM_DEVICECHANGE, WNDCLASSW,
    };
    use windows_sys::core::GUID;

    use super::UsbHotplugEvent;

    /// Standard Windows USB device interface class GUID:
    /// `{A5DCBF10-6530-11D2-901F-00C04FB951ED}`
    const GUID_DEVINTERFACE_USB_DEVICE: GUID = GUID {
        data1: 0xA5DCBF10,
        data2: 0x6530,
        data3: 0x11D2,
        data4: [0x90, 0x1F, 0x00, 0xC0, 0x4F, 0xB9, 0x51, 0xED],
    };

    struct WindowContext {
        callback: Box<dyn Fn(UsbHotplugEvent) + Send + 'static>,
        dev_notify: HDEVNOTIFY,
    }

    pub struct UsbHotplugMonitor {
        hwnd_raw: usize,
        thread: Option<JoinHandle<()>>,
    }

    impl UsbHotplugMonitor {
        /// Start a Windows-native event-driven USB hot-plug monitor on a dedicated
        /// lightweight message-only window (`HWND_MESSAGE`) thread.
        pub fn start<F>(on_event: F) -> Result<Self, String>
        where
            F: Fn(UsbHotplugEvent) + Send + 'static,
        {
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<usize, String>>(1);

            let thread = thread::Builder::new()
                .name("tetherdesk-usb-hotplug".to_string())
                .spawn(move || {
                    run_message_loop(Box::new(on_event), ready_tx);
                })
                .map_err(|e| format!("Failed to spawn USB hot-plug monitor thread: {}", e))?;

            match ready_rx.recv() {
                Ok(Ok(hwnd_raw)) => Ok(Self {
                    hwnd_raw,
                    thread: Some(thread),
                }),
                Ok(Err(err)) => {
                    let _ = thread.join();
                    Err(err)
                }
                Err(_) => {
                    let _ = thread.join();
                    Err(
                        "USB hot-plug monitor terminated before initialization completed."
                            .to_string(),
                    )
                }
            }
        }

        pub fn stop(&mut self) {
            if self.hwnd_raw != 0 {
                let hwnd = self.hwnd_raw as HWND;
                self.hwnd_raw = 0;
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    impl Drop for UsbHotplugMonitor {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn run_message_loop(
        callback: Box<dyn Fn(UsbHotplugEvent) + Send + 'static>,
        ready_tx: mpsc::SyncSender<Result<usize, String>>,
    ) {
        unsafe {
            let hinstance = GetModuleHandleW(null());
            let class_name: Vec<u16> = "TetherDeskUsbHotplugWindow\0".encode_utf16().collect();

            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
            };

            // RegisterClassW returns 0 if already registered in this process, which is fine.
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                hinstance,
                null(),
            );

            if hwnd.is_null() {
                let _ = ready_tx.send(Err(
                    "Failed to create Win32 message-only window for USB monitoring.".to_string(),
                ));
                return;
            }

            let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
                dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
                dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
                dbcc_reserved: 0,
                dbcc_classguid: GUID_DEVINTERFACE_USB_DEVICE,
                dbcc_name: [0],
            };

            let dev_notify = RegisterDeviceNotificationW(
                hwnd,
                &filter as *const _ as *const c_void,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            );

            if dev_notify.is_null() {
                let _ = DestroyWindow(hwnd);
                let _ = ready_tx.send(Err(
                    "RegisterDeviceNotificationW failed for USB device interface.".to_string(),
                ));
                return;
            }

            let ctx = Box::new(WindowContext {
                callback,
                dev_notify,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);

            let _ = ready_tx.send(Ok(hwnd as usize));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe {
            match msg {
                WM_DEVICECHANGE => {
                    let event = match wparam as u32 {
                        DBT_DEVICEARRIVAL => Some(UsbHotplugEvent::Arrived),
                        DBT_DEVICEREMOVECOMPLETE => Some(UsbHotplugEvent::Removed),
                        _ => None,
                    };

                    if let Some(ev) = event {
                        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowContext;
                        if !ptr.is_null() {
                            let ctx = &*ptr;
                            (ctx.callback)(ev);
                        }
                    }
                    1
                }
                WM_CLOSE => {
                    let _ = DestroyWindow(hwnd);
                    0
                }
                WM_DESTROY => {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowContext;
                    if !ptr.is_null() {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        let ctx = Box::from_raw(ptr);
                        if !ctx.dev_notify.is_null() {
                            let _ = UnregisterDeviceNotification(ctx.dev_notify);
                        }
                    }
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }
}

#[cfg(not(windows))]
mod win_hotplug {
    use super::UsbHotplugEvent;

    pub struct UsbHotplugMonitor;

    impl UsbHotplugMonitor {
        pub fn start<F>(_on_event: F) -> Result<Self, String>
        where
            F: Fn(UsbHotplugEvent) + Send + 'static,
        {
            Ok(Self)
        }

        pub fn stop(&mut self) {}
    }
}

pub use win_hotplug::UsbHotplugMonitor;

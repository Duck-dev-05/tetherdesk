//! Runtime Windows OS version, build, architecture, and media/camera subsystem
//! compatibility inspector for TetherDesk.
//!
//! Enforces and reports the supported Windows matrix in code:
//! - **Recommended:** Windows 11 (64-bit / ARM64, Build `22000`+)
//! - **Fully Supported:** Windows 10 64-bit `21H2` / `22H2` (Build `19044`+)
//! - **Supported (Legacy Win10):** Windows 10 64-bit `1809`–`21H1` / LTSC (Build `17763`–`19043`)
//! - **Unsupported:** Windows builds older than `17763` (Windows 7, 8, 8.1, early Win10) or 32-bit OS
//! - **Windows N / KN Check:** Detects missing `PortableDeviceApi.dll` (WPD) or `mfplat.dll`/`mf.dll`
//!   (Windows Media Foundation) when the Windows **Media Feature Pack** is not installed.

use serde::{Deserialize, Serialize};

/// Minimum supported Windows 10 build (`1809` / Redstone 5 / LTSC 2019).
pub const MIN_SUPPORTED_WINDOWS_BUILD: u32 = 17763;
/// Minimum Windows 10 build supporting `MFCreateVirtualCamera` (`21H2`).
pub const MIN_VIRTUAL_CAMERA_WINDOWS_BUILD: u32 = 19044;
/// First Windows 11 production build (`21H2`).
pub const MIN_WINDOWS_11_BUILD: u32 = 22000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowsSupportTier {
    /// Windows 11 (21H2–24H2+) — WebView2, WPD, Media Foundation, and Virtual Camera API built in.
    Recommended,
    /// Windows 10 (21H2 / 22H2, Build 19044+) — all subsystems supported.
    Supported,
    /// Windows 10 (1809–21H1 / LTSC 2019, Build 17763–19043) — core + WPD + HDMI Clean Feed supported;
    /// native `MFCreateVirtualCamera` unavailable prior to 21H2.
    LegacySupported,
    /// Older than Windows 10 v1809 (Build < 17763) or 32-bit OS.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemCompatibilityReport {
    pub os_name: String,
    pub release_label: String,
    pub major_version: u32,
    pub minor_version: u32,
    pub build_number: u32,
    pub architecture: String,
    pub is_64_bit_os: bool,
    pub is_arm64_emulated: bool,
    pub support_tier: WindowsSupportTier,
    pub is_supported: bool,
    pub wpd_available: bool,
    pub media_foundation_available: bool,
    pub native_virtual_camera_api_available: bool,
    pub missing_media_feature_pack: bool,
    pub minimum_requirement: String,
    pub summary: String,
    pub warnings: Vec<String>,
}

/// Inspect the running OS and return a complete compatibility and subsystem readiness report.
pub fn inspect_system_compatibility() -> SystemCompatibilityReport {
    #[cfg(windows)]
    {
        let (major, minor, build) = query_windows_rtl_version();
        let (arch_label, is_64_bit, is_arm64_emulated) = query_windows_architecture();
        let wpd_available = is_wpd_dll_available();
        let mf_available = is_media_foundation_dll_available();
        let native_vcam = crate::video::is_native_mf_virtual_camera_supported();

        evaluate_windows_compatibility(
            major,
            minor,
            build,
            &arch_label,
            is_64_bit,
            is_arm64_emulated,
            wpd_available,
            mf_available,
            native_vcam,
        )
    }

    #[cfg(not(windows))]
    {
        let arch = std::env::consts::ARCH.to_string();
        SystemCompatibilityReport {
            os_name: std::env::consts::OS.to_string(),
            release_label: format!("{} ({})", std::env::consts::OS, arch),
            major_version: 0,
            minor_version: 0,
            build_number: 0,
            architecture: arch,
            is_64_bit_os: cfg!(target_pointer_width = "64"),
            is_arm64_emulated: false,
            support_tier: WindowsSupportTier::Supported,
            is_supported: true,
            wpd_available: false,
            media_foundation_available: false,
            native_virtual_camera_api_available: false,
            missing_media_feature_pack: false,
            minimum_requirement:
                "64-bit Windows 10 (Version 1809, Build 17763+) or Windows 11 (x64 / ARM64)"
                    .to_string(),
            summary: "Non-Windows development runtime.".to_string(),
            warnings: Vec::new(),
        }
    }
}

/// Pure classifier for Windows build numbers, architectures, and media/camera DLL availability.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_windows_compatibility(
    major: u32,
    minor: u32,
    build: u32,
    architecture: &str,
    is_64_bit_os: bool,
    is_arm64_emulated: bool,
    wpd_available: bool,
    media_foundation_available: bool,
    native_virtual_camera_api_available: bool,
) -> SystemCompatibilityReport {
    let minimum_requirement =
        "64-bit Windows 10 (Version 1809, Build 17763+) or Windows 11 (x64 / ARM64)".to_string();

    let (os_name, release_label, mut support_tier) = classify_windows_build(major, minor, build);
    if !is_64_bit_os {
        support_tier = WindowsSupportTier::Unsupported;
    }

    let is_supported = support_tier != WindowsSupportTier::Unsupported;
    let missing_media_feature_pack = is_supported && (!wpd_available || !media_foundation_available);

    let mut warnings = Vec::new();

    if !is_64_bit_os {
        warnings.push(
            "32-bit Windows is not supported. TetherDesk requires a 64-bit Windows 10 (v1809+) or Windows 11 installation."
                .to_string(),
        );
    } else if !is_supported {
        warnings.push(format!(
            "Detected {} (Build {}). TetherDesk requires {} or newer.",
            release_label, build, minimum_requirement
        ));
    }

    if missing_media_feature_pack {
        let mut missing_parts = Vec::new();
        if !wpd_available {
            missing_parts.push("Windows Portable Devices (PortableDeviceApi.dll)");
        }
        if !media_foundation_available {
            missing_parts.push("Windows Media Foundation (mfplat.dll / mf.dll)");
        }
        warnings.push(format!(
            "Missing {} — common on Windows 10/11 'N' or 'KN' editions. Install the free 'Media Feature Pack' under Windows Settings → Apps / System → Optional features and restart Windows to enable USB DSLR tethering and HDMI video capture.",
            missing_parts.join(" and ")
        ));
    } else if support_tier == WindowsSupportTier::LegacySupported
        && !native_virtual_camera_api_available
    {
        warnings.push(
            "Windows 10 builds prior to 21H2 (Build 19044) do not include the native MFCreateVirtualCamera API. DSLR USB tethering, Media culling, HDMI preview, OBS Virtual Camera, and 16:9 Pop-Out Clean Feed all work normally."
                .to_string(),
        );
    }

    let summary = if !is_supported {
        format!(
            "{} (Build {}) is below the minimum supported Windows version.",
            release_label, build
        )
    } else if missing_media_feature_pack {
        format!(
            "{} (Build {} · {}) — Windows Media Feature Pack required for WPD/HDMI media subsystems.",
            release_label, build, architecture
        )
    } else {
        format!(
            "{} (Build {} · {}) — Fully compatible.",
            release_label, build, architecture
        )
    };

    SystemCompatibilityReport {
        os_name,
        release_label,
        major_version: major,
        minor_version: minor,
        build_number: build,
        architecture: architecture.to_string(),
        is_64_bit_os,
        is_arm64_emulated,
        support_tier,
        is_supported,
        wpd_available,
        media_foundation_available,
        native_virtual_camera_api_available,
        missing_media_feature_pack,
        minimum_requirement,
        summary,
        warnings,
    }
}

fn classify_windows_build(major: u32, minor: u32, build: u32) -> (String, String, WindowsSupportTier) {
    if build >= 26100 {
        (
            "Windows 11".to_string(),
            "Windows 11 (24H2 or newer)".to_string(),
            WindowsSupportTier::Recommended,
        )
    } else if build >= 22631 {
        (
            "Windows 11".to_string(),
            "Windows 11 (23H2)".to_string(),
            WindowsSupportTier::Recommended,
        )
    } else if build >= 22621 {
        (
            "Windows 11".to_string(),
            "Windows 11 (22H2)".to_string(),
            WindowsSupportTier::Recommended,
        )
    } else if build >= MIN_WINDOWS_11_BUILD {
        (
            "Windows 11".to_string(),
            "Windows 11 (21H2)".to_string(),
            WindowsSupportTier::Recommended,
        )
    } else if build >= 19045 {
        (
            "Windows 10".to_string(),
            "Windows 10 (22H2)".to_string(),
            WindowsSupportTier::Supported,
        )
    } else if build >= MIN_VIRTUAL_CAMERA_WINDOWS_BUILD {
        (
            "Windows 10".to_string(),
            "Windows 10 (21H2)".to_string(),
            WindowsSupportTier::Supported,
        )
    } else if build >= 19041 {
        (
            "Windows 10".to_string(),
            "Windows 10 (2004–21H1)".to_string(),
            WindowsSupportTier::LegacySupported,
        )
    } else if build >= 18362 {
        (
            "Windows 10".to_string(),
            "Windows 10 (1903 / 1909)".to_string(),
            WindowsSupportTier::LegacySupported,
        )
    } else if build >= MIN_SUPPORTED_WINDOWS_BUILD {
        (
            "Windows 10".to_string(),
            "Windows 10 (1809 / LTSC 2019)".to_string(),
            WindowsSupportTier::LegacySupported,
        )
    } else if major == 10 {
        (
            "Windows 10".to_string(),
            format!("Windows 10 (Pre-1809, Build {})", build),
            WindowsSupportTier::Unsupported,
        )
    } else if major == 6 && minor == 3 {
        (
            "Windows 8.1".to_string(),
            "Windows 8.1".to_string(),
            WindowsSupportTier::Unsupported,
        )
    } else if major == 6 && minor == 2 {
        (
            "Windows 8".to_string(),
            "Windows 8".to_string(),
            WindowsSupportTier::Unsupported,
        )
    } else if major == 6 && minor == 1 {
        (
            "Windows 7".to_string(),
            "Windows 7".to_string(),
            WindowsSupportTier::Unsupported,
        )
    } else {
        (
            "Windows".to_string(),
            format!("Windows {}.{} (Build {})", major, minor, build),
            WindowsSupportTier::Unsupported,
        )
    }
}

/// Probe whether `PortableDeviceApi.dll` (Windows Portable Devices MTP/PTP driver stack)
/// is installed on this Windows edition (absent on Windows N/KN without Media Feature Pack).
#[cfg(windows)]
pub fn is_wpd_dll_available() -> bool {
    probe_system_dll("PortableDeviceApi.dll")
}

#[cfg(not(windows))]
pub fn is_wpd_dll_available() -> bool {
    false
}

/// Probe whether `mfplat.dll` and `mf.dll` (Windows Media Foundation video stack)
/// are installed on this Windows edition (absent on Windows N/KN without Media Feature Pack).
#[cfg(windows)]
pub fn is_media_foundation_dll_available() -> bool {
    probe_system_dll("mfplat.dll") && probe_system_dll("mf.dll")
}

#[cfg(not(windows))]
pub fn is_media_foundation_dll_available() -> bool {
    false
}

#[cfg(windows)]
fn probe_system_dll(dll_name: &str) -> bool {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let wide: Vec<u16> = dll_name.encode_utf16().chain(std::iter::once(0)).collect();
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        return false;
    }
    unsafe {
        FreeLibrary(module);
    }
    true
}

/// Query un-spoofed Windows kernel version `(major, minor, build)` via `ntdll.dll!RtlGetVersion`.
#[cfg(windows)]
fn query_windows_rtl_version() -> (u32, u32, u32) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    #[repr(C)]
    struct RtlOsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }

    type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;

    let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
    if module.is_null() {
        return (10, 0, MIN_SUPPORTED_WINDOWS_BUILD);
    }

    let proc = unsafe { GetProcAddress(module, c"RtlGetVersion".as_ptr().cast()) };
    let Some(raw_fn) = proc else {
        return (10, 0, MIN_SUPPORTED_WINDOWS_BUILD);
    };

    let rtl_get_version: RtlGetVersionFn = unsafe { std::mem::transmute(raw_fn) };
    let mut info = RtlOsVersionInfoW {
        dw_os_version_info_size: std::mem::size_of::<RtlOsVersionInfoW>() as u32,
        dw_major_version: 0,
        dw_minor_version: 0,
        dw_build_number: 0,
        dw_platform_id: 0,
        sz_csd_version: [0u16; 128],
    };

    let status = unsafe { rtl_get_version(&mut info) };
    if status == 0 && info.dw_build_number > 0 {
        (
            info.dw_major_version,
            info.dw_minor_version,
            info.dw_build_number,
        )
    } else {
        (10, 0, MIN_SUPPORTED_WINDOWS_BUILD)
    }
}

/// Detect native CPU architecture and Windows 11 ARM64 Prism WOW64 x64 emulation.
#[cfg(windows)]
fn query_windows_architecture() -> (String, bool, bool) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
    const IMAGE_FILE_MACHINE_ARM64: u16 = 0xAA64;

    type IsWow64Process2Fn = unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut u16,
        *mut u16,
    ) -> i32;

    let kernel32: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
    let module = unsafe { GetModuleHandleW(kernel32.as_ptr()) };
    if !module.is_null() {
        if let Some(raw_fn) = unsafe { GetProcAddress(module, c"IsWow64Process2".as_ptr().cast()) } {
            let is_wow64_2: IsWow64Process2Fn = unsafe { std::mem::transmute(raw_fn) };
            let mut process_machine: u16 = 0;
            let mut native_machine: u16 = 0;
            let ok = unsafe {
                is_wow64_2(
                    GetCurrentProcess(),
                    &mut process_machine,
                    &mut native_machine,
                )
            };
            if ok != 0 && native_machine != 0 {
                let is_64 = matches!(
                    native_machine,
                    IMAGE_FILE_MACHINE_AMD64 | IMAGE_FILE_MACHINE_ARM64
                );
                if native_machine == IMAGE_FILE_MACHINE_ARM64 {
                    if cfg!(target_arch = "x86_64") {
                        return (
                            "ARM64 (Prism x64 Emulation)".to_string(),
                            true,
                            true,
                        );
                    }
                    return ("ARM64 (Native)".to_string(), true, false);
                }
                if native_machine == IMAGE_FILE_MACHINE_AMD64 {
                    return ("x64 (Native)".to_string(), true, false);
                }
                return (format!("0x{:04X}", native_machine), is_64, false);
            }
        }
    }

    let is_64 = cfg!(target_pointer_width = "64");
    let label = match std::env::consts::ARCH {
        "x86_64" => "x64 (Native)".to_string(),
        "aarch64" => "ARM64 (Native)".to_string(),
        other => other.to_string(),
    };
    (label, is_64, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_windows_11_and_windows_10_tiers_accurately() {
        let win11 = evaluate_windows_compatibility(
            10,
            0,
            26100,
            "x64 (Native)",
            true,
            false,
            true,
            true,
            true,
        );
        assert!(win11.is_supported);
        assert_eq!(win11.support_tier, WindowsSupportTier::Recommended);
        assert_eq!(win11.release_label, "Windows 11 (24H2 or newer)");
        assert!(win11.warnings.is_empty());

        let win10_22h2 = evaluate_windows_compatibility(
            10,
            0,
            19045,
            "x64 (Native)",
            true,
            false,
            true,
            true,
            true,
        );
        assert!(win10_22h2.is_supported);
        assert_eq!(win10_22h2.support_tier, WindowsSupportTier::Supported);
        assert_eq!(win10_22h2.release_label, "Windows 10 (22H2)");
        assert!(win10_22h2.warnings.is_empty());

        let win10_1809 = evaluate_windows_compatibility(
            10,
            0,
            17763,
            "x64 (Native)",
            true,
            false,
            true,
            true,
            false,
        );
        assert!(win10_1809.is_supported);
        assert_eq!(win10_1809.support_tier, WindowsSupportTier::LegacySupported);
        assert_eq!(win10_1809.warnings.len(), 1);
    }

    #[test]
    fn flags_unsupported_old_windows_and_missing_media_feature_pack_on_n_editions() {
        let win81 = evaluate_windows_compatibility(
            6,
            3,
            9600,
            "x64 (Native)",
            true,
            false,
            true,
            true,
            false,
        );
        assert!(!win81.is_supported);
        assert_eq!(win81.support_tier, WindowsSupportTier::Unsupported);

        let win11_n_missing_pack = evaluate_windows_compatibility(
            10,
            0,
            22631,
            "x64 (Native)",
            true,
            false,
            false,
            false,
            false,
        );
        assert!(win11_n_missing_pack.is_supported);
        assert!(win11_n_missing_pack.missing_media_feature_pack);
        assert!(
            win11_n_missing_pack
                .warnings
                .iter()
                .any(|w| w.contains("Media Feature Pack"))
        );
    }
}
